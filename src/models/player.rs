use std::collections::{HashMap, HashSet};
use std::marker::PhantomData;

use base64::Engine;
use futures::{future, FutureExt, TryFutureExt};
use url::Url;

use crate::constants::{
    BASE64, CREDITS_THRESHOLD_COEF, META_RESOURCE_NAME, PLAYER_IGNORE_SEEK_AFTER,
    STREAM_RESOURCE_NAME, SUBTITLES_RESOURCE_NAME, VIDEO_FILENAME_EXTRA_PROP,
    VIDEO_HASH_EXTRA_PROP, VIDEO_SIZE_EXTRA_PROP, WATCHED_THRESHOLD_COEF,
};
use crate::models::common::{
    addon_events_effects, eq_update, player_event_path, resource_update,
    resource_update_with_vector_content, resources_update_with_vector_content,
    videos_watched_event_paths, Loadable, PlayerEventAction, ResourceAction, ResourceError,
    ResourceLoadable, ResourcesAction,
};
use crate::models::ctx::{Ctx, CtxError, OtherError};
use crate::runtime::msg::{Action, ActionLoad, ActionPlayer, Event, Internal, Msg};
use crate::runtime::{Effect, EffectFuture, Effects, Env, EnvError, EnvFutureExt, UpdateWithCtx};
use crate::types::addon::{
    AggrRequest, Descriptor, ExtraExt, ExtraValue, ResourcePath, ResourceRequest, ResourceResponse,
};
use crate::types::api::{
    fetch_api, APIRequest, APIResult, GetVideoInfoRequest, GetVideoInfoResponse,
    PutVideoInfoRequest, SeekLog, SeekLogRequest, SkipGapsRequest, SkipGapsResponse,
    SuccessResponse, SupporterTokenResponse,
};
use crate::types::library::{LibraryBucket, LibraryItem};
use crate::types::player::{IntroData, IntroOutro, VideoInfo, VideoParams};
use crate::types::profile::{AuthKey, Profile};
use crate::types::rating::{Rating, RatingSendRequest, RatingSendResponse};
use crate::types::resource::{
    MetaItem, SeriesInfo, Stream, StreamSource, StreamUrls, Subtitles, Video,
};
use crate::types::streams::{
    ConvertedStreamSource, StreamItemState, StreamsBucket, StreamsItemKey,
};

use stremio_watched_bitfield::WatchedBitField;

use chrono::{DateTime, Duration, TimeZone, Utc};
use derivative::Derivative;
use serde::{Deserialize, Serialize};

use once_cell::sync::Lazy;

/// The duration that must have passed in order for a library item to be updated.
pub static PUSH_TO_LIBRARY_EVERY: Lazy<Duration> = Lazy::new(|| Duration::seconds(180));

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AnalyticsContext {
    #[serde(rename = "libItemID")]
    pub id: Option<String>,
    #[serde(rename = "libItemType")]
    pub r#type: Option<String>,
    #[serde(rename = "libItemName")]
    pub name: Option<String>,
    #[serde(rename = "libItemVideoID")]
    pub video_id: Option<String>,
    #[serde(rename = "libItemTimeOffset")]
    pub time: Option<u64>,
    #[serde(rename = "libItemTimeDuration")]
    pub duration: Option<u64>,
    pub device_type: Option<String>,
    pub device_name: Option<String>,
    pub player_duration: Option<u64>,
    pub player_video_width: u64,
    pub player_video_height: u64,
    pub has_trakt: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Selected {
    pub stream: Stream,
    pub stream_request: Option<ResourceRequest>,
    /// A request to fetch the selected [`MetaItem`].
    pub meta_request: Option<ResourceRequest>,
    pub subtitles_path: Option<ResourcePath>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SupporterSubtitlesAutoSyncContext {
    pub base: Url,
    pub path: ResourcePath,
    pub video_fps_milli: Option<u32>,
    pub video_duration_ms: Option<u64>,
    pub subtitles_language: Option<String>,
    pub embedded_subtitle_signature: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SupporterSubtitlesAutoSyncSummary {
    pub matched_count: u32,
    pub offset_count: u32,
}

#[derive(Clone, PartialEq, Debug)]
pub struct SupporterSubtitlesAutoSync {
    pub request_id: u64,
    pub context: SupporterSubtitlesAutoSyncContext,
    pub result: Loadable<SupporterSubtitlesAutoSyncSummary, CtxError>,
}

#[derive(Clone, PartialEq, Debug)]
struct SupporterSubtitlesAutoSyncPending {
    subtitles_language: Option<String>,
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct SupporterSubtitles {
    pub auto_sync: Option<SupporterSubtitlesAutoSync>,
    pending_auto_sync: Option<SupporterSubtitlesAutoSyncPending>,
    next_request_id: u64,
    auto_sync_request: Option<ResourceRequest>,
    token: Option<(AuthKey, SupporterTokenResponse, DateTime<Utc>)>,
    token_refetched: bool,
}

impl SupporterSubtitles {
    fn next_request_id(&mut self) -> u64 {
        self.next_request_id = self.next_request_id.wrapping_add(1).max(1);
        self.next_request_id
    }

    fn clear(&mut self) -> bool {
        let changed = self.auto_sync.is_some();
        self.auto_sync = None;
        self.pending_auto_sync = None;
        changed
    }
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct LiveChannel {
    pub current_program: Option<Video>,
    pub next_program: Option<Video>,
}

#[derive(Clone, Derivative, Serialize, Debug)]
#[derivative(Default)]
#[serde(rename_all = "camelCase")]
pub struct Player {
    pub selected: Option<Selected>,
    pub video_params: Option<VideoParams>,
    pub video_info: Option<Loadable<VideoInfo, EnvError>>,
    pub meta_item: Option<ResourceLoadable<MetaItem>>,
    pub subtitles: Vec<ResourceLoadable<Vec<Subtitles>>>,
    pub next_video: Option<Video>,
    /// Broadcast metadata; programme boundaries never select another stream.
    pub live: Option<LiveChannel>,
    #[serde(skip)]
    pub live_schedule_requested_at: Option<(ResourceRequest, DateTime<Utc>)>,
    pub next_streams: Option<ResourceLoadable<Vec<Stream>>>,
    pub next_stream: Option<Stream>,
    pub stream: Option<Loadable<(StreamUrls, Stream<ConvertedStreamSource>), EnvError>>,
    pub series_info: Option<SeriesInfo>,
    pub library_item: Option<LibraryItem>,
    pub stream_state: Option<StreamItemState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub intro_outro: Option<IntroOutro>,
    #[serde(skip_serializing)]
    pub watched: Option<WatchedBitField>,
    #[serde(skip_serializing)]
    pub analytics_context: Option<AnalyticsContext>,
    #[serde(skip_serializing)]
    pub load_time: Option<DateTime<Utc>>,
    #[serde(skip_serializing)]
    #[derivative(Default(value = "Utc.timestamp_opt(0, 0).unwrap()"))]
    pub push_library_item_time: DateTime<Utc>,
    #[serde(skip_serializing)]
    pub loaded: bool,
    /// Whether the player has reported unpaused playback for this load.
    #[serde(skip_serializing)]
    pub playback_started: bool,
    #[serde(skip_serializing)]
    pub ended: bool,
    /// Whether the selected video has been manually marked as watched
    #[serde(skip_serializing)]
    pub marked_video_as_watched: bool,
    /// The selected video's season to reconcile when its playback ends.
    #[serde(skip_serializing)]
    pub marked_season_as_watched: Option<u32>,
    #[serde(skip_serializing)]
    pub paused: Option<bool>,
    #[serde(skip_serializing)]
    pub seek_history: Vec<SeekLog>,
    #[serde(skip_serializing)]
    pub skip_gaps: Option<(SkipGapsRequest, Loadable<SkipGapsResponse, CtxError>)>,
    #[serde(skip_serializing)]
    pub supporter_subtitles: SupporterSubtitles,
    /// Enable or disable Seek log collection.
    ///
    /// Default: `false` (Do not collect)
    #[serde(default, skip_serializing)]
    pub collect_seek_logs: bool,
}

impl Player {
    pub fn auto_sync_ready(&self, profile: &Profile) -> bool {
        supporter_subtitles_auto_sync_request(
            profile,
            self.selected.as_ref(),
            self.video_params.as_ref(),
            None,
            None,
            &self.subtitles,
        )
        .is_some()
    }
}

impl<E: Env + 'static> UpdateWithCtx<E> for Player {
    fn update(&mut self, msg: &Msg, ctx: &Ctx) -> Effects {
        let effects = match msg {
            Msg::Action(Action::Load(ActionLoad::Player(selected))) => {
                let same_video = self.selected.as_ref().is_some_and(|previous| {
                    previous
                        .meta_request
                        .as_ref()
                        .map(|request| (&request.path.r#type, &request.path.id))
                        == selected
                            .meta_request
                            .as_ref()
                            .map(|request| (&request.path.r#type, &request.path.id))
                        && previous
                            .stream_request
                            .as_ref()
                            .map(|request| &request.path.id)
                            == selected
                                .stream_request
                                .as_ref()
                                .map(|request| &request.path.id)
                });
                let reconcile_season = self.marked_season_as_watched.is_some() && !same_video;
                let stop_event_effects = player_event_effects::<E>(
                    &ctx.profile.addons,
                    self.selected.as_ref(),
                    self.analytics_context.as_ref(),
                    (self.playback_started && !self.ended).then_some(PlayerEventAction::Stop),
                );
                // make sure we send the correct Trakt event if the model hasn't been unloaded
                let trakt_event_effects = if self.selected.is_some() {
                    Effects::msg(Msg::Event(Event::TraktPaused {
                        context: self.analytics_context.as_ref().cloned().unwrap_or_default(),
                    }))
                    .unchanged()
                } else {
                    Effects::none().unchanged()
                };
                let item_state_update_effects = if self
                    .selected
                    .as_ref()
                    .and_then(|selected| selected.meta_request.as_ref())
                    .map(|meta_request| &meta_request.path.id)
                    != selected
                        .meta_request
                        .as_ref()
                        .map(|meta_request| &meta_request.path.id)
                    || reconcile_season
                {
                    let effects = item_state_update::<E>(
                        &mut self.library_item,
                        self.next_video.as_ref(),
                        self.marked_video_as_watched,
                        self.marked_season_as_watched,
                        &self.meta_item,
                    );
                    match &self.library_item {
                        Some(library_item) if reconcile_season => effects.join(Effects::msg(
                            Msg::Internal(Internal::UpdateLibraryItem(library_item.to_owned())),
                        )),
                        _ => effects,
                    }
                } else {
                    Effects::none().unchanged()
                };
                // Each player load starts a new observable playback lifecycle, even when the
                // selected source is structurally identical to the previous one.
                let selected_effects =
                    eq_update(&mut self.selected, Some(*selected.to_owned())).join(Effects::none());
                let meta_item_effects = match &selected.meta_request {
                    Some(meta_request) => match &mut self.meta_item {
                        Some(meta_item) => resource_update::<E, _>(
                            meta_item,
                            ResourceAction::ResourceRequested {
                                request: meta_request,
                            },
                        ),
                        _ => {
                            let mut meta_item = ResourceLoadable {
                                request: meta_request.to_owned(),
                                content: None,
                            };
                            let meta_item_effects = resource_update::<E, _>(
                                &mut meta_item,
                                ResourceAction::ResourceRequested {
                                    request: meta_request,
                                },
                            );
                            self.meta_item = Some(meta_item);
                            meta_item_effects
                        }
                    },
                    _ => eq_update(&mut self.meta_item, None),
                };
                let stream_state_effects =
                    stream_state_update(&mut self.stream_state, &self.selected, &ctx.streams);
                let video_params_effects = eq_update(&mut self.video_params, None);

                let stream_effects = stream_update(
                    &mut self.stream,
                    self.selected.as_ref(),
                    &ctx.profile.settings.streaming_server_url,
                );

                let subtitles_effects = subtitles_update::<E>(
                    &mut self.subtitles,
                    &self.selected,
                    &self.video_params,
                    self.stream.as_ref(),
                    &ctx.profile.addons,
                );
                let next_video_effects = next_video_update::<E>(
                    &mut self.next_video,
                    &self.next_stream,
                    &self.selected,
                    &self.meta_item,
                );
                let next_streams_effects = next_streams_update::<E>(
                    &mut self.next_streams,
                    &self.next_video,
                    &self.selected,
                );
                let next_stream_effects =
                    next_stream_update(&mut self.next_stream, &self.next_streams, &self.selected);
                // Make sure to update the steams and in term the StreamsBucket
                // once the player loads the newly selected item
                let update_streams_effects = match (&self.selected, &self.meta_item) {
                    (Some(selected), Some(meta_item)) => {
                        Effects::msg(Msg::Internal(Internal::StreamLoaded {
                            stream: selected.stream.to_owned(),
                            stream_request: selected.stream_request.to_owned(),
                            meta_item: meta_item.to_owned(),
                        }))
                        .unchanged()
                    }
                    _ => Effects::none().unchanged(),
                };
                let series_info_effects =
                    series_info_update(&mut self.series_info, &self.selected, &self.meta_item);
                let library_item_effects = library_item_update::<E>(
                    &mut self.library_item,
                    &self.selected,
                    &self.meta_item,
                    &ctx.library,
                );

                let library_item_state_effects = if reconcile_season {
                    // Wait for the reconciled item instead of publishing the old ctx snapshot.
                    Effects::none().unchanged()
                } else {
                    library_item_state_update(
                        &mut self.library_item,
                        self.next_video.as_ref(),
                        &self.selected,
                    )
                };

                let watched_effects =
                    watched_update(&mut self.watched, &self.meta_item, &self.library_item);

                let skip_gaps_effects = eq_update(&mut self.skip_gaps, None);
                let supporter_subtitles_effects =
                    supporter_subtitles_clear(&mut self.supporter_subtitles, &mut self.subtitles);
                let intro_outro_update_effects = intro_outro_update::<E>(
                    &mut self.intro_outro,
                    &ctx.profile,
                    self.selected.as_ref(),
                    self.video_params.as_ref(),
                    self.series_info.as_ref(),
                    self.library_item.as_ref(),
                    self.analytics_context.as_ref(),
                    &mut self.skip_gaps,
                );

                // dismiss LibraryItem notification if we have a LibraryItem to begin with
                let notification_effects = match &self.library_item {
                    Some(library_item) => Effects::msg(Msg::Internal(
                        Internal::DismissNotificationItem(library_item.id.to_owned()),
                    ))
                    .unchanged(),
                    _ => Effects::none().unchanged(),
                };
                let (id, r#type, name, video_id, time, duration) = self
                    .library_item
                    .as_ref()
                    .map(|library_item| {
                        (
                            Some(library_item.id.to_owned()),
                            Some(library_item.r#type.to_owned()),
                            Some(library_item.name.to_owned()),
                            library_item.state.video_id.to_owned(),
                            Some(library_item.state.time_offset),
                            Some(library_item.state.duration),
                        )
                    })
                    .unwrap_or_default();
                self.analytics_context = Some(AnalyticsContext {
                    id,
                    r#type,
                    name,
                    video_id,
                    time,
                    duration,
                    has_trakt: ctx.profile.has_trakt::<E>(),
                    ..Default::default()
                });
                self.load_time = Some(E::now());
                self.loaded = false;
                self.playback_started = false;
                self.ended = false;
                self.paused = None;
                self.marked_video_as_watched = false;
                if !same_video {
                    self.marked_season_as_watched = None;
                }
                trakt_event_effects
                    .join(stop_event_effects)
                    .join(item_state_update_effects)
                    .join(selected_effects)
                    .join(meta_item_effects)
                    .join(stream_state_effects)
                    .join(video_params_effects)
                    .join(stream_effects)
                    .join(subtitles_effects)
                    .join(next_video_effects)
                    .join(next_streams_effects)
                    .join(next_stream_effects)
                    .join(update_streams_effects)
                    .join(series_info_effects)
                    .join(library_item_effects)
                    .join(library_item_state_effects)
                    .join(watched_effects)
                    .join(skip_gaps_effects)
                    .join(supporter_subtitles_effects)
                    .join(intro_outro_update_effects)
                    .join(notification_effects)
            }
            Msg::Action(Action::Unload) => {
                let trakt_event_effects = if self.selected.is_some() {
                    Effects::msg(Msg::Event(Event::TraktPaused {
                        context: self.analytics_context.as_ref().cloned().unwrap_or_default(),
                    }))
                    .unchanged()
                } else {
                    Effects::none().unchanged()
                };

                let stop_event_effects = player_event_effects::<E>(
                    &ctx.profile.addons,
                    self.selected.as_ref(),
                    self.analytics_context.as_ref(),
                    (self.playback_started && !self.ended).then_some(PlayerEventAction::Stop),
                );
                let ended_effects = if !self.ended && self.selected.is_some() {
                    Effects::msg(Msg::Event(Event::PlayerStopped {
                        context: self.analytics_context.as_ref().cloned().unwrap_or_default(),
                    }))
                    .unchanged()
                } else {
                    Effects::none().unchanged()
                };
                let seek_history_effects = seek_update::<E>(
                    self.selected.as_ref(),
                    self.video_params.as_ref(),
                    self.series_info.as_ref(),
                    self.library_item.as_ref(),
                    &mut self.seek_history,
                    // we do not have information whether the user is currently
                    // skipping the outro by Unloading the player.
                    None,
                    &ctx.profile,
                );

                let item_state_update_effects = item_state_update::<E>(
                    &mut self.library_item,
                    self.next_video.as_ref(),
                    self.marked_video_as_watched,
                    self.marked_season_as_watched,
                    &self.meta_item,
                );
                let push_to_library_effects = match &self.library_item {
                    Some(library_item) => Effects::msg(Msg::Internal(Internal::UpdateLibraryItem(
                        library_item.to_owned(),
                    )))
                    .unchanged(),
                    _ => Effects::none().unchanged(),
                };
                let selected_effects = eq_update(&mut self.selected, None);
                let video_params_effects = eq_update(&mut self.video_params, None);
                let video_info_effects = eq_update(&mut self.video_info, None);
                let meta_item_effects = eq_update(&mut self.meta_item, None);
                let stream_state_effects = eq_update(&mut self.stream_state, None);
                let stream_effects = eq_update(&mut self.stream, None);
                let subtitles_effects = eq_update(&mut self.subtitles, vec![]);
                let next_video_effects = eq_update(&mut self.next_video, None);
                let next_streams_effects = eq_update(&mut self.next_streams, None);
                let next_stream_effects = eq_update(&mut self.next_stream, None);
                let series_info_effects = eq_update(&mut self.series_info, None);
                let library_item_effects = eq_update(&mut self.library_item, None);
                let watched_effects = eq_update(&mut self.watched, None);
                let skip_gaps_effects = eq_update(&mut self.skip_gaps, None);
                let supporter_subtitles_effects =
                    supporter_subtitles_clear(&mut self.supporter_subtitles, &mut self.subtitles);
                self.analytics_context = None;
                self.load_time = None;
                self.loaded = false;
                self.playback_started = false;
                self.ended = false;
                self.paused = None;
                self.marked_video_as_watched = false;
                self.marked_season_as_watched = None;

                trakt_event_effects
                    .join(stop_event_effects)
                    .join(seek_history_effects)
                    .join(item_state_update_effects)
                    .join(push_to_library_effects)
                    .join(selected_effects)
                    .join(video_params_effects)
                    .join(video_info_effects)
                    .join(stream_effects)
                    .join(meta_item_effects)
                    .join(stream_state_effects)
                    .join(subtitles_effects)
                    .join(next_video_effects)
                    .join(next_streams_effects)
                    .join(next_stream_effects)
                    .join(series_info_effects)
                    .join(library_item_effects)
                    .join(watched_effects)
                    .join(skip_gaps_effects)
                    .join(supporter_subtitles_effects)
                    .join(ended_effects)
            }
            Msg::Action(Action::Player(ActionPlayer::VideoParamsChanged { video_params })) => {
                let video_params_changed = self.video_params != *video_params;
                let video_params_effects =
                    eq_update(&mut self.video_params, video_params.to_owned());

                let supporter_subtitles_effects = if video_params_changed {
                    supporter_subtitles_auto_sync_defer(
                        &mut self.supporter_subtitles,
                        &mut self.subtitles,
                    )
                } else {
                    Effects::none().unchanged()
                };
                let subtitles_effects = subtitles_update::<E>(
                    &mut self.subtitles,
                    &self.selected,
                    &self.video_params,
                    self.stream.as_ref(),
                    &ctx.profile.addons,
                );
                let skip_gaps_effects = skip_gaps_update::<E>(
                    &ctx.profile,
                    self.selected.as_ref(),
                    self.video_params.as_ref(),
                    self.series_info.as_ref(),
                    self.library_item.as_ref(),
                    self.analytics_context.as_ref(),
                    &mut self.skip_gaps,
                );
                let supporter_subtitles_resume_effects = if video_params_changed {
                    let video_duration_ms = self
                        .library_item
                        .as_ref()
                        .map(|library_item| library_item.state.duration)
                        .filter(|duration_ms| *duration_ms > 0);
                    supporter_subtitles_auto_sync_resume::<E>(
                        &ctx.profile,
                        self.selected.as_ref(),
                        self.video_params.as_ref(),
                        video_duration_ms,
                        &self.subtitles,
                        &mut self.supporter_subtitles,
                    )
                } else {
                    Effects::none().unchanged()
                };

                video_params_effects
                    .join(subtitles_effects)
                    .join(skip_gaps_effects)
                    .join(supporter_subtitles_effects)
                    .join(supporter_subtitles_resume_effects)
            }
            Msg::Action(Action::Player(ActionPlayer::SupporterSubtitlesAutoSync(args))) => {
                let video_duration_ms = self
                    .library_item
                    .as_ref()
                    .map(|library_item| library_item.state.duration)
                    .filter(|duration_ms| *duration_ms > 0);
                let subtitles_language = supporter_subtitles_auto_sync_language(args.as_ref());
                supporter_subtitles_auto_sync::<E>(
                    &ctx.profile,
                    self.selected.as_ref(),
                    self.video_params.as_ref(),
                    video_duration_ms,
                    subtitles_language,
                    &self.subtitles,
                    &mut self.supporter_subtitles,
                )
            }
            Msg::Action(Action::Player(ActionPlayer::StreamStateChanged { state })) => {
                Effects::msg(Msg::Internal(Internal::StreamStateChanged {
                    state: state.to_owned(),
                    stream_request: self
                        .selected
                        .as_ref()
                        .and_then(|selected| selected.stream_request.to_owned()),
                    meta_request: self
                        .selected
                        .as_ref()
                        .and_then(|selected| selected.meta_request.to_owned()),
                }))
                .unchanged()
            }
            Msg::Action(Action::Player(ActionPlayer::Seek {
                time,
                duration,
                device,
            })) => match (&self.selected, &mut self.library_item) {
                (
                    // make sure we have a Selected
                    Some(_selected),
                    Some(library_item),
                ) => {
                    // We might want to consider whether we want to update the LibraryItem for next video
                    // like we do for TimeChanged

                    // update the last_watched
                    library_item.state.last_watched = Some(E::now());

                    if self.collect_seek_logs {
                        // collect seek history
                        if library_item.r#type == "series" && time < &PLAYER_IGNORE_SEEK_AFTER {
                            self.seek_history.push(SeekLog {
                                from: library_item.state.time_offset,
                                to: *time,
                            });
                        }
                    }
                    // };
                    time.clone_into(&mut library_item.state.time_offset);
                    duration.clone_into(&mut library_item.state.duration);
                    // No need to check and flag the library item as watched,
                    // seeking does not update the time_watched!

                    // Nor there's a need to update removed and temp, this can only happen
                    // after we mark a LibraryItem as watched! Leave this to TimeChanged

                    // Update the analytics, we still want to keep the correct time and duration updated
                    if let Some(analytics_context) = &mut self.analytics_context {
                        library_item
                            .state
                            .video_id
                            .clone_into(&mut analytics_context.video_id);
                        analytics_context.time = Some(library_item.state.time_offset);
                        analytics_context.duration = Some(library_item.state.duration);
                        analytics_context.device_type = Some(device.to_owned());
                        analytics_context.device_name = Some(device.to_owned());
                        analytics_context.player_duration = Some(duration.to_owned());
                    };

                    // on seeking we want to make sure we send the correct Trakt events
                    let trakt_event_effects = match (self.loaded, self.paused) {
                        (true, Some(true)) => Effects::msg(Msg::Event(Event::TraktPaused {
                            context: self.analytics_context.as_ref().cloned().unwrap_or_default(),
                        }))
                        .unchanged(),
                        (true, Some(false)) => Effects::msg(Msg::Event(Event::TraktPlaying {
                            context: self.analytics_context.as_ref().cloned().unwrap_or_default(),
                        }))
                        .unchanged(),
                        _ => Effects::none(),
                    };
                    let player_event = match (self.playback_started, self.paused) {
                        (true, Some(true)) => Some(PlayerEventAction::Pause),
                        (true, Some(false)) => Some(PlayerEventAction::Start),
                        _ => None,
                    };
                    let player_event_effects = player_event_effects::<E>(
                        &ctx.profile.addons,
                        self.selected.as_ref(),
                        self.analytics_context.as_ref(),
                        player_event,
                    );

                    let push_to_library_effects =
                        push_to_library::<E>(&mut self.push_library_item_time, library_item);
                    let intro_outro_effects = intro_outro_update::<E>(
                        &mut self.intro_outro,
                        &ctx.profile,
                        self.selected.as_ref(),
                        self.video_params.as_ref(),
                        self.series_info.as_ref(),
                        Some(library_item),
                        self.analytics_context.as_ref(),
                        &mut self.skip_gaps,
                    );

                    trakt_event_effects
                        .join(player_event_effects)
                        .join(push_to_library_effects)
                        .join(intro_outro_effects)
                }
                _ => Effects::none().unchanged(),
            },
            Msg::Action(Action::Player(ActionPlayer::TimeChanged {
                time,
                duration,
                device,
            })) => match (&self.selected, &mut self.library_item) {
                (
                    Some(Selected {
                        stream_request:
                            Some(ResourceRequest {
                                path: ResourcePath { id: video_id, .. },
                                ..
                            }),
                        ..
                    }),
                    Some(library_item),
                ) => {
                    let channel_id = library_item.id.clone();
                    let video_id = if library_item.is_live() {
                        &channel_id
                    } else {
                        video_id
                    };
                    // if we've selected a new video (like the next episode)
                    library_item.state.last_watched = Some(E::now());
                    if library_item.state.video_id != Some(video_id.to_owned()) {
                        library_item.state.video_id = Some(video_id.to_owned());
                        library_item.state.overall_time_watched = library_item
                            .state
                            .overall_time_watched
                            .saturating_add(library_item.state.time_watched);
                        library_item.state.time_watched = 0;
                        library_item.state.flagged_watched = 0;
                    } else {
                        let time_watched = time.saturating_sub(library_item.state.time_offset);
                        library_item.state.time_watched =
                            library_item.state.time_watched.saturating_add(time_watched);
                        library_item.state.overall_time_watched = library_item
                            .state
                            .overall_time_watched
                            .saturating_add(time_watched);
                    };

                    // if we seek forward, time will be < time_offset
                    // this is the only thing we can guard against!
                    //
                    // for both backward and forward seeking we expect the apps to
                    // send the right actions and update the times accordingly
                    // when the state changes (from seeking to playing and vice versa)
                    if time > &library_item.state.time_offset {
                        time.clone_into(&mut library_item.state.time_offset);
                        duration.clone_into(&mut library_item.state.duration);
                    }

                    // Watched threshold for marking an episode/movie as watched;
                    // live streams report no duration - without the guard any
                    // time watched would instantly cross the threshold
                    let should_send_watched = if !library_item.is_live()
                        && library_item.state.flagged_watched == 0
                        && library_item.state.duration > 0
                        && library_item.state.time_watched as f64
                            > library_item.state.duration as f64 * WATCHED_THRESHOLD_COEF
                    {
                        library_item.state.flagged_watched = 1;
                        library_item.state.times_watched =
                            library_item.state.times_watched.saturating_add(1);
                        if let Some(watched_bit_field) = &self.watched {
                            let mut watched_bit_field = watched_bit_field.to_owned();
                            watched_bit_field.set_video(video_id, true);
                            library_item.state.watched = Some(watched_bit_field.into());
                        }

                        true
                    } else {
                        false
                    };

                    // send Watched for MetaDetail id
                    // single episode should mark the item as watched.
                    let send_watched_effects = match (
                        should_send_watched,
                        ctx.profile.auth_key(),
                        self.selected.as_ref(),
                    ) {
                        (
                            true,
                            Some(auth_key),
                            Some(Selected {
                                meta_request:
                                    Some(ResourceRequest {
                                        path: meta_path, ..
                                    }),
                                ..
                            }),
                        ) => Effects::one(send_watched::<E>(auth_key.to_owned(), meta_path))
                            .unchanged(),
                        _ => Effects::none().unchanged(),
                    };

                    if library_item.temp && library_item.state.times_watched == 0 {
                        library_item.removed = true;
                    }

                    if library_item.removed {
                        library_item.temp = true;
                    }

                    if let Some(analytics_context) = &mut self.analytics_context {
                        library_item
                            .state
                            .video_id
                            .clone_into(&mut analytics_context.video_id);
                        analytics_context.time = Some(library_item.state.time_offset);
                        analytics_context.duration = Some(library_item.state.duration);
                        analytics_context.device_type = Some(device.to_owned());
                        analytics_context.device_name = Some(device.to_owned());
                        analytics_context.player_duration = Some(duration.to_owned());
                    };

                    let push_to_library_effects =
                        push_to_library::<E>(&mut self.push_library_item_time, library_item);
                    let intro_outro_effects = intro_outro_update::<E>(
                        &mut self.intro_outro,
                        &ctx.profile,
                        self.selected.as_ref(),
                        self.video_params.as_ref(),
                        self.series_info.as_ref(),
                        Some(library_item),
                        self.analytics_context.as_ref(),
                        &mut self.skip_gaps,
                    );

                    send_watched_effects
                        .join(push_to_library_effects)
                        .join(intro_outro_effects)
                }
                _ => Effects::none().unchanged(),
            },
            Msg::Action(Action::Player(ActionPlayer::PausedChanged { paused }))
                if self.selected.is_some() =>
            {
                self.paused = Some(*paused);
                let player_event = if !*paused {
                    self.playback_started = true;
                    Some(PlayerEventAction::Start)
                } else if self.playback_started {
                    Some(PlayerEventAction::Pause)
                } else {
                    None
                };
                let player_event_effects = player_event_effects::<E>(
                    &ctx.profile.addons,
                    self.selected.as_ref(),
                    self.analytics_context.as_ref(),
                    player_event,
                );
                let trakt_event_effects = if !self.loaded {
                    self.loaded = true;
                    Effects::msg(Msg::Event(Event::PlayerPlaying {
                        load_time: self
                            .load_time
                            .map(|load_time| {
                                E::now().timestamp_millis() - load_time.timestamp_millis()
                            })
                            .unwrap_or(-1),
                        context: self.analytics_context.as_ref().cloned().unwrap_or_default(),
                    }))
                    .unchanged()
                } else if *paused {
                    Effects::msg(Msg::Event(Event::TraktPaused {
                        context: self.analytics_context.as_ref().cloned().unwrap_or_default(),
                    }))
                    .unchanged()
                } else {
                    Effects::msg(Msg::Event(Event::TraktPlaying {
                        context: self.analytics_context.as_ref().cloned().unwrap_or_default(),
                    }))
                    .unchanged()
                };
                let update_library_item_effects = match &self.library_item {
                    Some(library_item) => Effects::msg(Msg::Internal(Internal::UpdateLibraryItem(
                        library_item.to_owned(),
                    )))
                    .unchanged(),
                    _ => Effects::none().unchanged(),
                };
                trakt_event_effects
                    .join(player_event_effects)
                    .join(update_library_item_effects)
            }
            Msg::Action(Action::Player(ActionPlayer::NextVideo)) => {
                let seek_history_effects = seek_update::<E>(
                    self.selected.as_ref(),
                    self.video_params.as_ref(),
                    self.series_info.as_ref(),
                    self.library_item.as_ref(),
                    &mut self.seek_history,
                    // use the current LibraryItem time offset as the outro time.
                    self.library_item
                        .as_ref()
                        .map(|library_item| library_item.state.time_offset),
                    &ctx.profile,
                );

                // Set time_offset to 0 or 1 as we switch to next video
                let library_item_effects = self
                    .library_item
                    .as_mut()
                    .map(|library_item| {
                        // instantly update the library item's time_offset.
                        library_item.state.time_offset =
                            if self.next_video.is_some() { 1 } else { 0 };

                        Effects::msg(Msg::Internal(Internal::UpdateLibraryItem(
                            library_item.to_owned(),
                        )))
                        .unchanged()
                    })
                    .unwrap_or(Effects::none().unchanged());

                // Load will actually take care of loading the next video
                seek_history_effects
                    .join(
                        Effects::msg(Msg::Event(Event::PlayerNextVideo {
                            context: self.analytics_context.as_ref().cloned().unwrap_or_default(),
                            is_binge_enabled: ctx.profile.settings.binge_watching,
                            is_playing_next_video: self.next_video.is_some(),
                        }))
                        .unchanged(),
                    )
                    .join(library_item_effects)
            }
            Msg::Action(Action::Player(ActionPlayer::PutVideoInfo { params, info })) => {
                let effects = match ctx.profile.auth_key() {
                    Some(auth_key) => match params.as_ref().or(self.video_params.as_ref()) {
                        Some(params) => {
                            Effects::one(push_video_info_to_api::<E>(auth_key, params, info))
                        }
                        None => Effects::none(),
                    },
                    None => Effects::none(),
                };

                effects.unchanged()
            }
            Msg::Action(Action::Player(ActionPlayer::GetVideoInfo { params })) => {
                let effects = match ctx.profile.auth_key() {
                    Some(auth_key) => match params.as_ref().or(self.video_params.as_ref()) {
                        Some(params) => {
                            Effects::one(get_video_info_from_api::<E>(auth_key, params))
                        }
                        None => Effects::none(),
                    },
                    None => Effects::none(),
                };

                effects.unchanged()
            }
            Msg::Action(Action::Player(ActionPlayer::Ended)) if self.selected.is_some() => {
                let stop_event_effects = player_event_effects::<E>(
                    &ctx.profile.addons,
                    self.selected.as_ref(),
                    self.analytics_context.as_ref(),
                    (self.playback_started && !self.ended).then_some(PlayerEventAction::Stop),
                );
                self.ended = true;
                Effects::msg(Msg::Event(Event::PlayerEnded {
                    context: self.analytics_context.as_ref().cloned().unwrap_or_default(),
                    is_binge_enabled: ctx.profile.settings.binge_watching,
                    is_playing_next_video: self.next_video.is_some(),
                }))
                .unchanged()
                .join(stop_event_effects)
            }
            Msg::Action(Action::Player(ActionPlayer::MarkVideoAsWatched(video, is_watched))) => {
                match (&self.library_item, &self.watched) {
                    (Some(library_item), Some(watched)) => {
                        // advancing video_id to the next video is deferred to item_state_update,
                        // otherwise TimeChanged would reset it back to the playing video
                        let selected_video_id = self
                            .selected
                            .as_ref()
                            .and_then(|selected| selected.stream_request.as_ref())
                            .map(|stream_request| &stream_request.path.id);
                        if selected_video_id == Some(&video.id) {
                            self.marked_video_as_watched = *is_watched;
                            if !is_watched {
                                self.marked_season_as_watched = None;
                            }
                        }
                        let mut library_item = library_item.to_owned();
                        library_item.mark_video_as_watched::<E>(watched, video, *is_watched);
                        let addon_events = addon_events_effects::<E>(
                            &ctx.profile.addons,
                            videos_watched_event_paths(
                                &library_item,
                                watched,
                                &[video],
                                *is_watched,
                            ),
                        );
                        Effects::msg(Msg::Internal(Internal::UpdateLibraryItem(library_item)))
                            .unchanged()
                            .join(addon_events)
                    }
                    _ => Effects::none().unchanged(),
                }
            }
            Msg::Action(Action::Player(ActionPlayer::MarkSeasonAsWatched(season, is_watched))) => {
                match (&self.library_item, &self.watched) {
                    (Some(library_item), Some(watched)) => {
                        let meta_item = self
                            .meta_item
                            .as_ref()
                            .and_then(|meta_item| meta_item.content.as_ref())
                            .and_then(|meta_item| meta_item.ready());

                        match meta_item {
                            Some(meta_item) => {
                                let videos = meta_item.videos_by_season(*season);
                                let selected_video_id = self
                                    .selected
                                    .as_ref()
                                    .and_then(|selected| selected.stream_request.as_ref())
                                    .map(|request| &request.path.id);
                                if videos
                                    .iter()
                                    .any(|video| Some(&video.id) == selected_video_id)
                                {
                                    self.marked_season_as_watched = is_watched.then_some(*season);
                                    if !is_watched {
                                        self.marked_video_as_watched = false;
                                    }
                                }
                                let addon_events = addon_events_effects::<E>(
                                    &ctx.profile.addons,
                                    videos_watched_event_paths(
                                        library_item,
                                        watched,
                                        &videos,
                                        *is_watched,
                                    ),
                                );
                                let mut library_item = library_item.to_owned();
                                library_item.mark_videos_as_watched::<E>(
                                    watched,
                                    videos,
                                    *is_watched,
                                );

                                Effects::msg(Msg::Internal(Internal::UpdateLibraryItem(
                                    library_item,
                                )))
                                .unchanged()
                                .join(addon_events)
                            }
                            None => Effects::none().unchanged(),
                        }
                    }
                    _ => Effects::none().unchanged(),
                }
            }
            Msg::Internal(Internal::LibraryChanged(_)) => {
                let library_item_effects = library_item_update::<E>(
                    &mut self.library_item,
                    &self.selected,
                    &self.meta_item,
                    &ctx.library,
                );

                let library_item_state_effects = library_item_state_update(
                    &mut self.library_item,
                    self.next_video.as_ref(),
                    &self.selected,
                );

                let watched_effects =
                    watched_update(&mut self.watched, &self.meta_item, &self.library_item);

                library_item_effects
                    .join(library_item_state_effects)
                    .join(watched_effects)
            }
            Msg::Internal(Internal::StreamsChanged(_)) => {
                stream_state_update(&mut self.stream_state, &self.selected, &ctx.streams)
            }
            Msg::Internal(Internal::ResourceRequestResult(request, result))
                if self.selected.is_some() =>
            {
                let meta_item_effects = match &mut self.meta_item {
                    Some(meta_item) if request.path.resource == META_RESOURCE_NAME => {
                        resource_update::<E, _>(
                            meta_item,
                            ResourceAction::ResourceRequestResult { request, result },
                        )
                    }
                    _ => Effects::none().unchanged(),
                };

                let update_streams_effects = match (&self.selected, &self.meta_item) {
                    (Some(selected), Some(meta_item))
                        if request.path.resource == META_RESOURCE_NAME =>
                    {
                        Effects::msg(Msg::Internal(Internal::StreamLoaded {
                            stream: selected.stream.to_owned(),
                            stream_request: selected.stream_request.to_owned(),
                            meta_item: meta_item.to_owned(),
                        }))
                        .unchanged()
                    }
                    _ => Effects::none().unchanged(),
                };

                let subtitles_effects = if request.path.resource == SUBTITLES_RESOURCE_NAME {
                    resources_update_with_vector_content::<E, _>(
                        &mut self.subtitles,
                        ResourcesAction::ResourceRequestResult { request, result },
                    )
                } else {
                    Effects::none().unchanged()
                };

                let supporter_subtitles_effects =
                    if request.path.resource == SUBTITLES_RESOURCE_NAME {
                        let video_duration_ms = self
                            .library_item
                            .as_ref()
                            .map(|library_item| library_item.state.duration)
                            .filter(|duration_ms| *duration_ms > 0);
                        supporter_subtitles_auto_sync_resume::<E>(
                            &ctx.profile,
                            self.selected.as_ref(),
                            self.video_params.as_ref(),
                            video_duration_ms,
                            &self.subtitles,
                            &mut self.supporter_subtitles,
                        )
                    } else {
                        Effects::none().unchanged()
                    };

                let next_streams_effects = match self.next_streams.as_mut() {
                    Some(next_streams) if request.path.resource == STREAM_RESOURCE_NAME => {
                        resource_update_with_vector_content::<E, _>(
                            next_streams,
                            ResourceAction::ResourceRequestResult { request, result },
                        )
                    }
                    _ => Effects::none().unchanged(),
                };

                let next_stream_effects =
                    next_stream_update(&mut self.next_stream, &self.next_streams, &self.selected);

                let next_video_effects = next_video_update::<E>(
                    &mut self.next_video,
                    &self.next_stream,
                    &self.selected,
                    &self.meta_item,
                );

                let next_streams_effects = next_streams_effects.join(next_streams_update::<E>(
                    &mut self.next_streams,
                    &self.next_video,
                    &self.selected,
                ));

                let series_info_effects =
                    series_info_update(&mut self.series_info, &self.selected, &self.meta_item);
                let library_item_effects = library_item_update::<E>(
                    &mut self.library_item,
                    &self.selected,
                    &self.meta_item,
                    &ctx.library,
                );

                let library_item_state_effects = library_item_state_update(
                    &mut self.library_item,
                    self.next_video.as_ref(),
                    &self.selected,
                );

                let watched_effects =
                    watched_update(&mut self.watched, &self.meta_item, &self.library_item);

                let skip_gaps_effects = skip_gaps_update::<E>(
                    &ctx.profile,
                    self.selected.as_ref(),
                    self.video_params.as_ref(),
                    self.series_info.as_ref(),
                    self.library_item.as_ref(),
                    self.analytics_context.as_ref(),
                    &mut self.skip_gaps,
                );

                let (id, r#type, name, video_id, time, duration) = self
                    .library_item
                    .as_ref()
                    .map(|library_item| {
                        (
                            Some(library_item.id.to_owned()),
                            Some(library_item.r#type.to_owned()),
                            Some(library_item.name.to_owned()),
                            library_item.state.video_id.to_owned(),
                            Some(library_item.state.time_offset),
                            Some(library_item.state.duration),
                        )
                    })
                    .unwrap_or_default();
                if let Some(analytics_context) = &mut self.analytics_context {
                    analytics_context.id = id;
                    analytics_context.r#type = r#type;
                    analytics_context.name = name;
                    analytics_context.video_id = video_id;
                    analytics_context.time = time;
                    analytics_context.duration = duration;
                };
                meta_item_effects
                    .join(update_streams_effects)
                    .join(subtitles_effects)
                    .join(supporter_subtitles_effects)
                    .join(next_video_effects)
                    .join(next_streams_effects)
                    .join(next_stream_effects)
                    .join(series_info_effects)
                    .join(library_item_effects)
                    .join(library_item_state_effects)
                    .join(watched_effects)
                    .join(skip_gaps_effects)
            }
            Msg::Internal(Internal::SkipGapsResult(skip_gaps_request, result))
                if matches!(
                    self.skip_gaps.as_ref(),
                    Some((request, Loadable::Loading)) if request == skip_gaps_request
                ) =>
            {
                let skip_gaps_next = match result.to_owned() {
                    Ok(response) => Loadable::Ready(response),
                    Err(err) => Loadable::Err(err),
                };

                let skip_gaps_effects = eq_update(
                    &mut self.skip_gaps,
                    Some((skip_gaps_request.to_owned(), skip_gaps_next)),
                );

                let intro_outro_effects = intro_outro_update::<E>(
                    &mut self.intro_outro,
                    &ctx.profile,
                    self.selected.as_ref(),
                    self.video_params.as_ref(),
                    self.series_info.as_ref(),
                    self.library_item.as_ref(),
                    self.analytics_context.as_ref(),
                    &mut self.skip_gaps,
                );

                skip_gaps_effects.join(intro_outro_effects)
            }
            Msg::Internal(Internal::SupporterSubtitlesAutoSyncResult(
                request_id,
                context,
                result,
            )) => supporter_subtitles_auto_sync_result::<E>(
                &ctx.profile,
                &mut self.supporter_subtitles,
                &mut self.subtitles,
                *request_id,
                context,
                result,
            ),
            Msg::Internal(Internal::SupporterSubtitlesTokenResult(
                request_id,
                context,
                auth_key,
                result,
            )) => supporter_subtitles_token_result::<E>(
                &ctx.profile,
                &mut self.supporter_subtitles,
                *request_id,
                context,
                auth_key,
                result,
            ),
            Msg::Internal(Internal::GetVideoInfoResult(_request, result)) => {
                let video_info_next = match result.to_owned() {
                    Ok(response) => Loadable::Ready(response),
                    Err(err) => Loadable::Err(err),
                };

                eq_update(&mut self.video_info, Some(video_info_next))
            }
            Msg::Internal(Internal::ProfileChanged) => {
                if let Some(analytics_context) = &mut self.analytics_context {
                    analytics_context.has_trakt = ctx.profile.has_trakt::<E>();
                };
                supporter_subtitles_clear(&mut self.supporter_subtitles, &mut self.subtitles).join(
                    subtitles_update::<E>(
                        &mut self.subtitles,
                        &self.selected,
                        &self.video_params,
                        self.stream.as_ref(),
                        &ctx.profile.addons,
                    ),
                )
            }
            _ => Effects::none().unchanged(),
        };
        if matches!(
            msg,
            Msg::Action(Action::Load(ActionLoad::Player(_)))
                | Msg::Action(Action::Unload)
                | Msg::Action(Action::Player(
                    ActionPlayer::TimeChanged { .. } | ActionPlayer::RefreshLive
                ))
                | Msg::Internal(Internal::ResourceRequestResult(_, _))
        ) {
            effects.join(live_update::<E>(self))
        } else {
            effects
        }
    }
}

fn live_update<E: Env + 'static>(player: &mut Player) -> Effects {
    let now = E::now();
    let meta = player
        .meta_item
        .as_ref()
        .and_then(|resource| resource.content.as_ref()?.ready());
    let next_live = if player.selected.is_none() {
        None
    } else if let Some(meta) = meta {
        meta.is_live().then(|| {
            let (current, next) = meta.programs_at(now);
            LiveChannel {
                current_program: current.cloned(),
                next_program: next.cloned(),
            }
        })
    } else {
        player
            .library_item
            .as_ref()
            .filter(|item| item.is_live())
            .map(|_| {
                let mut live = player.live.clone().unwrap_or_default();
                live.current_program = live.current_program.filter(|program| {
                    program
                        .epg_info
                        .as_ref()
                        .is_some_and(|info| info.is_live(now))
                });
                live.next_program = live.next_program.filter(|program| {
                    program
                        .epg_info
                        .as_ref()
                        .is_some_and(|info| info.start_time > now)
                });
                live
            })
    };
    let effects = eq_update(&mut player.live, next_live);
    if player.live.is_none() {
        player.live_schedule_requested_at = None;
        return effects;
    }
    let Some(resource) = player.meta_item.as_mut() else {
        return effects;
    };
    let requested_at = player
        .live_schedule_requested_at
        .get_or_insert_with(|| (resource.request.clone(), now));
    if requested_at.0 != resource.request {
        *requested_at = (resource.request.clone(), now);
    }
    let elapsed = now - requested_at.1;
    let refresh_after = match resource.content.as_ref() {
        Some(Loadable::Ready(meta)) => {
            let coverage_expired = meta
                .videos
                .iter()
                .filter_map(|video| video.epg_info.as_ref())
                .filter(|info| info.start_time < info.end_time)
                .map(|info| info.end_time)
                .max()
                .is_some_and(|end| end <= now);
            if coverage_expired {
                Duration::minutes(1)
            } else {
                Duration::minutes(15)
            }
        }
        Some(Loadable::Err(_)) => Duration::minutes(1),
        _ => return effects,
    };
    if elapsed >= refresh_after {
        requested_at.1 = now;
        resource.content = None;
        let request = resource.request.clone();
        effects.join(resource_update::<E, MetaItem>(
            resource,
            ResourceAction::ResourceRequested { request: &request },
        ))
    } else {
        effects
    }
}

/// We will push an [`Internal::UpdateLibraryItem`] message only if
/// at least [`PUSH_TO_LIBRARY_EVERY`] time has passed since the last update.
fn push_to_library<E: Env + 'static>(
    push_library_item_time: &mut DateTime<Utc>,
    library_item: &mut LibraryItem,
) -> Effects {
    if E::now() - *push_library_item_time >= *PUSH_TO_LIBRARY_EVERY {
        *push_library_item_time = E::now();

        Effects::msg(Msg::Internal(Internal::UpdateLibraryItem(
            library_item.to_owned(),
        )))
        .unchanged()
    } else {
        Effects::none().unchanged()
    }
}

fn item_state_update<E: Env>(
    library_item: &mut Option<LibraryItem>,
    next_video: Option<&Video>,
    marked_video_as_watched: bool,
    marked_season_as_watched: Option<u32>,
    meta_item: &Option<ResourceLoadable<MetaItem>>,
) -> Effects {
    let meta_item = meta_item
        .as_ref()
        .and_then(|meta_item| meta_item.content.as_ref())
        .and_then(|content| content.ready());
    match (library_item, marked_season_as_watched, meta_item) {
        (Some(library_item), _, _) if library_item.is_live() => {
            library_item.state.time_offset = 0;
            library_item.state.video_id = Some(library_item.id.clone());
        }
        (Some(library_item), Some(season), Some(meta_item)) => {
            let watched = library_item.state.watched_bitfield(&meta_item.videos);
            library_item.reconcile_series_resume_after_watched_change(
                season,
                &watched,
                meta_item,
                &E::now(),
            );
        }
        (Some(library_item), _, _)
            if marked_video_as_watched
                || library_item.state.time_offset as f64
                    > library_item.state.duration as f64 * CREDITS_THRESHOLD_COEF =>
        {
            library_item.state.time_offset = 0;
            if let Some(next_video) = next_video {
                library_item.advance_to_video(&next_video.id);
            };
        }
        _ => {}
    };
    Effects::none().unchanged()
}

fn stream_state_update(
    state: &mut Option<StreamItemState>,
    selected: &Option<Selected>,
    streams: &StreamsBucket,
) -> Effects {
    let next_state = match selected {
        Some(Selected {
            stream,
            stream_request: Some(stream_request),
            meta_request: Some(meta_request),
            ..
        }) => {
            let key = StreamsItemKey {
                meta_id: meta_request.path.id.to_owned(),
                video_id: stream_request.path.id.to_owned(),
            };
            streams
                .items
                .get(&key)
                .and_then(|stream_item| stream_item.adjusted_state(stream))
        }
        _ => None,
    };
    eq_update(state, next_state)
}

fn next_video_update<E: Env>(
    video: &mut Option<Video>,
    stream: &Option<Stream>,
    selected: &Option<Selected>,
    meta_item: &Option<ResourceLoadable<MetaItem>>,
) -> Effects {
    let next_video = match (selected, meta_item) {
        (
            Some(Selected {
                stream_request:
                    Some(ResourceRequest {
                        path: ResourcePath { id: video_id, .. },
                        ..
                    }),
                ..
            }),
            Some(ResourceLoadable {
                content: Some(Loadable::Ready(meta_item)),
                ..
            }),
        ) => meta_item.next_video(video_id, &E::now()).map(|next_video| {
            let mut next_video = next_video.clone();
            if let Some(stream) = stream {
                next_video.streams = vec![stream.clone()];
            }
            next_video
        }),
        _ => None,
    };
    eq_update(video, next_video)
}

fn next_streams_update<E>(
    next_streams: &mut Option<ResourceLoadable<Vec<Stream>>>,
    next_video: &Option<Video>,
    selected: &Option<Selected>,
) -> Effects
where
    E: Env + 'static,
{
    let mut stream_request = match selected
        .as_ref()
        .and_then(|selected| selected.stream_request.as_ref())
    {
        Some(stream_request) => stream_request.clone(),
        None => return Effects::none().unchanged(),
    };

    match next_video {
        Some(next_video) => {
            stream_request.path.id.clone_from(&next_video.id);

            match next_streams.as_mut() {
                Some(next_streams) => resource_update_with_vector_content::<E, _>(
                    next_streams,
                    ResourceAction::ResourceRequested {
                        request: &stream_request,
                    },
                ),
                None => {
                    let mut new_next_streams = ResourceLoadable {
                        request: stream_request.to_owned(),
                        content: None,
                    };
                    let next_streams_effects = resource_update_with_vector_content::<E, _>(
                        &mut new_next_streams,
                        ResourceAction::ResourceRequested {
                            request: &stream_request,
                        },
                    );

                    *next_streams = Some(new_next_streams);
                    next_streams_effects
                }
            }
        }
        None => Effects::none().unchanged(),
    }
}

fn next_stream_update(
    stream: &mut Option<Stream>,
    next_streams: &Option<ResourceLoadable<Vec<Stream>>>,
    selected: &Option<Selected>,
) -> Effects {
    let next_stream = match (selected, next_streams) {
        (
            Some(Selected { stream, .. }),
            Some(ResourceLoadable {
                content: Some(Loadable::Ready(streams)),
                ..
            }),
        ) => streams
            .iter()
            .find(|next_stream| next_stream.is_binge_match(stream))
            .cloned(),
        _ => None,
    };

    eq_update(stream, next_stream)
}

fn series_info_update(
    series_info: &mut Option<SeriesInfo>,
    selected: &Option<Selected>,
    meta_item: &Option<ResourceLoadable<MetaItem>>,
) -> Effects {
    let next_series_info = match (selected, meta_item) {
        (
            Some(Selected {
                stream_request:
                    Some(ResourceRequest {
                        path: ResourcePath { id: video_id, .. },
                        ..
                    }),
                ..
            }),
            Some(ResourceLoadable {
                content: Some(Loadable::Ready(meta_item)),
                ..
            }),
        ) => meta_item
            .videos
            .iter()
            .find(|video| video.id == *video_id)
            .and_then(|video| video.series_info.as_ref())
            .cloned(),
        _ => None,
    };
    eq_update(series_info, next_series_info)
}

fn library_item_update<E: Env + 'static>(
    library_item: &mut Option<LibraryItem>,
    selected: &Option<Selected>,
    meta_item: &Option<ResourceLoadable<MetaItem>>,
    library: &LibraryBucket,
) -> Effects {
    let next_library_item = match selected {
        Some(Selected {
            meta_request: Some(meta_request),
            ..
        }) => {
            let library_item = library.items.get(&meta_request.path.id);
            let meta_item = meta_item.as_ref().and_then(|meta_item| match meta_item {
                ResourceLoadable {
                    content: Some(Loadable::Ready(meta_item)),
                    ..
                } => Some(meta_item),
                _ => None,
            });

            match (library_item, meta_item) {
                (Some(library_item), Some(meta_item)) => {
                    Some(LibraryItem::from((&meta_item.preview, library_item)))
                }
                (None, Some(meta_item)) => {
                    Some(LibraryItem::from((&meta_item.preview, PhantomData::<E>)))
                }
                (Some(library_item), None) => Some(library_item.to_owned()),
                _ => None,
            }
        }
        _ => None,
    };
    eq_update(library_item, next_library_item)
}

fn watched_update(
    watched: &mut Option<WatchedBitField>,
    meta_item: &Option<ResourceLoadable<MetaItem>>,
    library_item: &Option<LibraryItem>,
) -> Effects {
    let next_watched = meta_item
        .as_ref()
        .and_then(|meta_item| match &meta_item.content {
            Some(Loadable::Ready(meta_item)) => Some(meta_item),
            _ => None,
        })
        .and_then(|meta_item| {
            library_item
                .as_ref()
                .map(|library_item| (meta_item, library_item))
        })
        .map(|(meta_item, library_item)| library_item.state.watched_bitfield(&meta_item.videos));
    eq_update(watched, next_watched)
}

fn library_item_state_update(
    library_item: &mut Option<LibraryItem>,
    next_video: Option<&Video>,
    selected: &Option<Selected>,
) -> Effects {
    match (library_item, selected) {
        (Some(library_item), Some(selected)) => {
            match (&selected.stream_request, &library_item.state.video_id) {
                (Some(stream_request), Some(state_video_id))
                    if stream_request.path.id != *state_video_id =>
                {
                    library_item.state.time_offset = if next_video.is_some() { 1 } else { 0 };
                    Effects::msg(Msg::Internal(Internal::UpdateLibraryItem(
                        library_item.to_owned(),
                    )))
                }
                _ => Effects::none().unchanged(),
            }
        }
        _ => Effects::none().unchanged(),
    }
}

fn stream_update(
    stream: &mut Option<Loadable<(StreamUrls, Stream<ConvertedStreamSource>), EnvError>>,
    selected: Option<&Selected>,
    streaming_server_url: &Url,
) -> Effects {
    match selected {
        Some(selected) => {
            let next_stream = match selected.stream.convert(Some(&streaming_server_url)) {
                Ok(converted_stream) => {
                    let stream_urls =
                        StreamUrls::new(converted_stream.clone(), Some(&streaming_server_url));

                    Loadable::Ready((stream_urls, converted_stream))
                }
                Err(err) => Loadable::Err(err),
            };

            eq_update(stream, Some(next_stream))
        }
        None => eq_update(stream, None),
    }
}

fn subtitles_update<E: Env + 'static>(
    subtitles: &mut Vec<ResourceLoadable<Vec<Subtitles>>>,
    selected: &Option<Selected>,
    video_params: &Option<VideoParams>,
    stream: Option<&Loadable<(StreamUrls, Stream<ConvertedStreamSource>), EnvError>>,
    addons: &[Descriptor],
) -> Effects {
    match (selected, stream) {
        (
            Some(Selected {
                subtitles_path: Some(subtitles_path),
                ..
            }),
            Some(Loadable::Ready((_stream_urls, converted_stream))),
        ) => {
            let video_hash = converted_stream
                .behavior_hints
                .video_hash
                .clone()
                .or_else(|| {
                    video_params
                        .as_ref()
                        .and_then(|video_params| video_params.hash.to_owned())
                });
            let video_size = converted_stream.behavior_hints.video_size.or_else(|| {
                video_params
                    .as_ref()
                    .and_then(|video_params| video_params.size)
            });
            let video_filename =
                converted_stream
                    .behavior_hints
                    .filename
                    .to_owned()
                    .or_else(|| {
                        video_params
                            .as_ref()
                            .and_then(|video_params| video_params.filename.clone())
                    });

            if video_hash.is_none()
                && video_size.is_none()
                && video_filename.is_none()
                && video_params.is_none()
            {
                return Effects::none().unchanged();
            }

            resources_update_with_vector_content::<E, _>(
                subtitles,
                ResourcesAction::request(
                    &AggrRequest::AllOfResource(ResourcePath {
                        extra: subtitles_path
                            .extra
                            .to_owned()
                            .extend_one(&VIDEO_HASH_EXTRA_PROP, video_hash)
                            .extend_one(
                                &VIDEO_SIZE_EXTRA_PROP,
                                video_size.map(|size| size.to_string()),
                            )
                            .extend_one(&VIDEO_FILENAME_EXTRA_PROP, video_filename),
                        ..subtitles_path.to_owned()
                    }),
                    addons,
                ),
            )
        }
        _ => eq_update(subtitles, vec![]),
    }
}

const OPEN_SUBTITLES_ADDON_ID: &str = "org.stremio.opensubtitlesv3";
const SUPPORTER_SUBTITLES_POPULATE_GROUPS_SECONDS: &str = "5";
const SUPPORTER_SUBTITLES_MAX_OFFSET_MS: i64 = 30_000;
const SUPPORTER_SUBTITLES_OFFSET_STEP_MS: i64 = 250;
const SUPPORTER_SUBTITLES_MAX_APPENDED_PER_LANGUAGE: usize = 3;
const SUPPORTER_TOKEN_AUDIENCE: &str = "subsync";
const SUPPORTER_TOKEN_RENEW_BEFORE_SECONDS: i64 = 60;

fn supporter_subtitles_clear(
    supporter_subtitles: &mut SupporterSubtitles,
    subtitles: &mut [ResourceLoadable<Vec<Subtitles>>],
) -> Effects {
    let mut changed = supporter_subtitles.clear();
    changed |= supporter_subtitles_clear_evidence(subtitles);

    if changed {
        Effects::none()
    } else {
        Effects::none().unchanged()
    }
}

fn supporter_subtitles_clear_evidence(subtitles: &mut [ResourceLoadable<Vec<Subtitles>>]) -> bool {
    let mut changed = false;
    for resource in subtitles {
        if let Some(Loadable::Ready(subtitles)) = &mut resource.content {
            for subtitle in subtitles {
                changed |= subtitle.sub_group.take().is_some();
                changed |= subtitle.sub_group_offset.take().is_some();
            }
        }
    }

    changed
}

fn supporter_subtitles_auto_sync_defer(
    supporter_subtitles: &mut SupporterSubtitles,
    subtitles: &mut [ResourceLoadable<Vec<Subtitles>>],
) -> Effects {
    let pending =
        supporter_subtitles
            .auto_sync
            .as_ref()
            .map(|auto_sync| SupporterSubtitlesAutoSyncPending {
                subtitles_language: auto_sync.context.subtitles_language.clone(),
            });
    let mut changed = supporter_subtitles_clear_evidence(subtitles);

    if let Some(pending) = pending {
        let request_id = supporter_subtitles.next_request_id();
        let auto_sync = supporter_subtitles
            .auto_sync
            .as_mut()
            .expect("validated supporter subtitle auto-sync request");
        changed |= !auto_sync.result.is_loading();
        auto_sync.request_id = request_id;
        auto_sync.result = Loadable::Loading;
        supporter_subtitles.pending_auto_sync = Some(pending);
    }

    if changed {
        Effects::none()
    } else {
        Effects::none().unchanged()
    }
}

fn supporter_subtitles_auth_key<E: Env + 'static>(profile: &Profile) -> Result<AuthKey, CtxError> {
    match profile.auth.as_ref() {
        Some(auth) if profile.has_premium::<E>() => Ok(auth.key.clone()),
        Some(_) => Err(CtxError::from(OtherError::PremiumAccessRequired)),
        None => Err(CtxError::from(OtherError::UserNotLoggedIn)),
    }
}

fn supporter_subtitles_replace_extra(
    extra: &mut Vec<ExtraValue>,
    name: &str,
    value: Option<String>,
) {
    extra.retain(|extra_value| extra_value.name != name);
    if let Some(value) = value {
        extra.push(ExtraValue {
            name: name.to_owned(),
            value,
        });
    }
}

fn supporter_subtitles_embedded_signature(video_params: Option<&VideoParams>) -> Option<String> {
    const MAX_SIGNATURE_LENGTH: usize = 6 * 1024;

    // Only the streaming server encodes signatures and only the addon decodes
    // them; this filter guards transport shape and size, not format versions.
    video_params
        .and_then(|video_params| video_params.embedded_subtitle_signature.as_deref())
        .filter(|signature| {
            signature.len() <= MAX_SIGNATURE_LENGTH
                && signature.strip_prefix('v').is_some_and(|versioned| {
                    versioned.split_once('.').is_some_and(|(version, body)| {
                        !version.is_empty()
                            && version.bytes().all(|byte| byte.is_ascii_digit())
                            && !body.is_empty()
                            && body.bytes().all(|byte| {
                                byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')
                            })
                    })
                })
        })
        .map(str::to_owned)
}

fn supporter_subtitles_resource<'a>(
    profile: &Profile,
    selected: Option<&Selected>,
    subtitles: &'a [ResourceLoadable<Vec<Subtitles>>],
) -> Option<&'a ResourceLoadable<Vec<Subtitles>>> {
    let subtitles_path = selected?.subtitles_path.as_ref()?;
    let addon = profile
        .addons
        .iter()
        .find(|addon| addon.flags.official && addon.manifest.id == OPEN_SUBTITLES_ADDON_ID)?;

    subtitles.iter().find(|resource| {
        resource.request.base == addon.transport_url
            && resource.request.path.eq_no_extra(subtitles_path)
    })
}

fn supporter_subtitles_auto_sync_request(
    profile: &Profile,
    selected: Option<&Selected>,
    video_params: Option<&VideoParams>,
    video_duration_ms: Option<u64>,
    subtitles_language: Option<String>,
    subtitles: &[ResourceLoadable<Vec<Subtitles>>],
) -> Option<(SupporterSubtitlesAutoSyncContext, ResourceRequest)> {
    let video_params = video_params?;
    let resource = supporter_subtitles_resource(profile, selected, subtitles)?;
    if !matches!(resource.content.as_ref(), Some(Loadable::Ready(_))) {
        return None;
    }

    let video_fps_milli = video_params.fps_milli.filter(|fps_milli| *fps_milli > 0);
    let embedded_subtitle_signature = supporter_subtitles_embedded_signature(Some(video_params));
    let context = SupporterSubtitlesAutoSyncContext {
        base: resource.request.base.clone(),
        path: ResourcePath {
            extra: vec![],
            ..resource.request.path.clone()
        },
        video_fps_milli,
        video_duration_ms,
        subtitles_language: subtitles_language.clone(),
        embedded_subtitle_signature: embedded_subtitle_signature.clone(),
    };
    let mut request = resource.request.clone();

    supporter_subtitles_replace_extra(&mut request.path.extra, "autoSync", Some("true".to_owned()));
    supporter_subtitles_replace_extra(
        &mut request.path.extra,
        "populateGroupsUpToSeconds",
        Some(SUPPORTER_SUBTITLES_POPULATE_GROUPS_SECONDS.to_owned()),
    );
    supporter_subtitles_replace_extra(
        &mut request.path.extra,
        "videoFpsMilli",
        video_fps_milli.map(|value| value.to_string()),
    );
    supporter_subtitles_replace_extra(
        &mut request.path.extra,
        "videoDurationMs",
        video_duration_ms.map(|value| value.to_string()),
    );
    supporter_subtitles_replace_extra(&mut request.path.extra, "subtitlesLanguage", None);
    supporter_subtitles_replace_extra(
        &mut request.path.extra,
        "embeddedSubtitleSignature",
        embedded_subtitle_signature,
    );
    supporter_subtitles_replace_extra(&mut request.path.extra, "authKey", None);

    Some((context, request))
}

fn supporter_subtitles_auto_sync<E: Env + 'static>(
    profile: &Profile,
    selected: Option<&Selected>,
    video_params: Option<&VideoParams>,
    video_duration_ms: Option<u64>,
    subtitles_language: Option<String>,
    subtitles: &[ResourceLoadable<Vec<Subtitles>>],
    supporter_subtitles: &mut SupporterSubtitles,
) -> Effects {
    if supporter_subtitles_resource(profile, selected, subtitles).is_some_and(|resource| {
        match resource.content.as_ref() {
            None | Some(Loadable::Loading) => true,
            Some(Loadable::Ready(_)) => video_params.is_none(),
            Some(Loadable::Err(_)) => false,
        }
    }) {
        supporter_subtitles.pending_auto_sync =
            Some(SupporterSubtitlesAutoSyncPending { subtitles_language });
        return Effects::none().unchanged();
    }

    let (context, request) = match supporter_subtitles_auto_sync_request(
        profile,
        selected,
        video_params,
        video_duration_ms,
        subtitles_language,
        subtitles,
    ) {
        Some(value) => value,
        None => return Effects::none().unchanged(),
    };

    if matches!(
        supporter_subtitles.auto_sync.as_ref(),
        Some(auto_sync) if auto_sync.context == context && auto_sync.result.is_loading()
    ) {
        return Effects::none().unchanged();
    }

    supporter_subtitles_auto_sync_start::<E>(profile, context, request, supporter_subtitles)
}

fn supporter_subtitles_auto_sync_start<E: Env + 'static>(
    profile: &Profile,
    context: SupporterSubtitlesAutoSyncContext,
    request: ResourceRequest,
    supporter_subtitles: &mut SupporterSubtitles,
) -> Effects {
    supporter_subtitles.pending_auto_sync = None;
    let request_id = supporter_subtitles.next_request_id();

    match supporter_subtitles_auth_key::<E>(profile) {
        Ok(auth_key) => {
            supporter_subtitles.auto_sync = Some(SupporterSubtitlesAutoSync {
                request_id,
                context: context.clone(),
                result: Loadable::Loading,
            });
            supporter_subtitles.auto_sync_request = Some(request);
            supporter_subtitles.token_refetched = false;

            let fresh_token = supporter_subtitles
                .token
                .as_ref()
                .filter(|(token_auth_key, token, received_at)| {
                    *token_auth_key == auth_key
                        && (0..token
                            .expires_in
                            .saturating_sub(SUPPORTER_TOKEN_RENEW_BEFORE_SECONDS))
                            .contains(&(E::now() - *received_at).num_seconds())
                })
                .map(|(_, token, _)| token.token.clone());
            match fresh_token {
                Some(token) => supporter_subtitles_auto_sync_post::<E>(
                    supporter_subtitles,
                    request_id,
                    context,
                    token,
                ),
                None => Effects::one(get_supporter_token::<E>(auth_key, request_id, context)),
            }
        }
        Err(error) => {
            supporter_subtitles.auto_sync = Some(SupporterSubtitlesAutoSync {
                request_id,
                context,
                result: Loadable::Err(error),
            });
            Effects::none()
        }
    }
}

fn supporter_subtitles_auto_sync_post<E: Env + 'static>(
    supporter_subtitles: &SupporterSubtitles,
    request_id: u64,
    context: SupporterSubtitlesAutoSyncContext,
    token: String,
) -> Effects {
    let mut request = supporter_subtitles
        .auto_sync_request
        .clone()
        .expect("validated supporter subtitle auto-sync request");
    supporter_subtitles_replace_extra(&mut request.path.extra, "supporterToken", Some(token));

    Effects::one(get_supporter_subtitles_auto_sync::<E>(
        request_id, context, request,
    ))
}

fn supporter_subtitles_token_result<E: Env + 'static>(
    profile: &Profile,
    supporter_subtitles: &mut SupporterSubtitles,
    request_id: u64,
    context: &SupporterSubtitlesAutoSyncContext,
    auth_key: &AuthKey,
    result: &Result<SupporterTokenResponse, CtxError>,
) -> Effects {
    if profile.auth_key() != Some(auth_key) {
        return Effects::none().unchanged();
    }
    if let Ok(response) = result {
        supporter_subtitles.token = Some((auth_key.clone(), response.clone(), E::now()));
    }
    if !matches!(
        supporter_subtitles.auto_sync.as_ref(),
        Some(auto_sync)
            if auto_sync.request_id == request_id
                && auto_sync.context == *context
                && auto_sync.result.is_loading()
    ) {
        return Effects::none().unchanged();
    }

    match result {
        Ok(response) => supporter_subtitles_auto_sync_post::<E>(
            supporter_subtitles,
            request_id,
            context.clone(),
            response.token.clone(),
        )
        .unchanged(),
        Err(error) => {
            let auto_sync = supporter_subtitles
                .auto_sync
                .as_mut()
                .expect("validated supporter subtitle auto-sync request");
            auto_sync.result = Loadable::Err(error.clone());
            Effects::none()
        }
    }
}

fn supporter_subtitles_auto_sync_resume<E: Env + 'static>(
    profile: &Profile,
    selected: Option<&Selected>,
    video_params: Option<&VideoParams>,
    video_duration_ms: Option<u64>,
    subtitles: &[ResourceLoadable<Vec<Subtitles>>],
    supporter_subtitles: &mut SupporterSubtitles,
) -> Effects {
    let pending = match supporter_subtitles.pending_auto_sync.as_ref() {
        Some(pending) => pending.clone(),
        None => return Effects::none().unchanged(),
    };

    let resource_error = supporter_subtitles
        .auto_sync
        .as_ref()
        .and_then(|auto_sync| {
            subtitles.iter().find(|resource| {
                resource.request.base == auto_sync.context.base
                    && resource.request.path.eq_no_extra(&auto_sync.context.path)
            })
        })
        .and_then(|resource| resource.content.as_ref())
        .and_then(Loadable::err)
        .cloned();

    if let Some(error) = resource_error {
        supporter_subtitles.pending_auto_sync = None;
        let auto_sync = supporter_subtitles
            .auto_sync
            .as_mut()
            .expect("pending supporter subtitle auto-sync request");
        auto_sync.result = Loadable::Err(match error {
            ResourceError::Env(error) => CtxError::from(error),
            error => CtxError::from(EnvError::AddonTransport(error.to_string())),
        });
        return Effects::none();
    }

    let (context, request) = match supporter_subtitles_auto_sync_request(
        profile,
        selected,
        video_params,
        video_duration_ms,
        pending.subtitles_language,
        subtitles,
    ) {
        Some(value) => value,
        None => return Effects::none().unchanged(),
    };

    supporter_subtitles_auto_sync_start::<E>(profile, context, request, supporter_subtitles)
}

fn supporter_subtitles_auto_sync_language(
    args: Option<&crate::runtime::msg::SupporterSubtitlesAutoSyncArgs>,
) -> Option<String> {
    match args {
        Some(args) if args.subtitles_disabled => None,
        Some(args) => args
            .subtitles_language
            .clone()
            .filter(|language| !language.is_empty()),
        None => None,
    }
}

fn supporter_subtitles_auto_sync_result<E: Env + 'static>(
    profile: &Profile,
    supporter_subtitles: &mut SupporterSubtitles,
    subtitles: &mut [ResourceLoadable<Vec<Subtitles>>],
    request_id: u64,
    context: &SupporterSubtitlesAutoSyncContext,
    result: &Result<ResourceResponse, CtxError>,
) -> Effects {
    if !matches!(
        supporter_subtitles.auto_sync.as_ref(),
        Some(auto_sync)
            if auto_sync.request_id == request_id
                && auto_sync.context == *context
                && auto_sync.result.is_loading()
    ) {
        return Effects::none().unchanged();
    }

    if let (Err(CtxError::Env(EnvError::Fetch(message))), false, Ok(auth_key)) = (
        result,
        supporter_subtitles.token_refetched,
        supporter_subtitles_auth_key::<E>(profile),
    ) {
        if matches!(
            message.as_str(),
            "Unexpected HTTP status code 401" | "Unexpected HTTP status code 403"
        ) {
            supporter_subtitles.token = None;
            supporter_subtitles.token_refetched = true;
            return Effects::one(get_supporter_token::<E>(
                auth_key,
                request_id,
                context.clone(),
            ))
            .unchanged();
        }
    }

    let next = match result {
        Err(error) => Loadable::Err(error.clone()),
        Ok(ResourceResponse::Subtitles {
            subtitles: evidence,
        }) => {
            let resource = match subtitles.iter_mut().find(|resource| {
                resource.request.base == context.base
                    && resource.request.path.eq_no_extra(&context.path)
                    && matches!(resource.content.as_ref(), Some(Loadable::Ready(_)))
            }) {
                Some(resource) => resource,
                None => return Effects::none().unchanged(),
            };
            let evidence_by_id = evidence
                .iter()
                .map(|subtitle| {
                    (
                        subtitle.id.as_str(),
                        supporter_subtitles_sanitize_evidence(subtitle),
                    )
                })
                .collect::<HashMap<_, _>>();
            let mut counted_ids = HashSet::new();
            let (matched_count, offset_count) = evidence
                .iter()
                .filter(|subtitle| {
                    counted_ids.insert(subtitle.id.as_str())
                        && supporter_subtitles_language_matches(context, subtitle)
                })
                .filter_map(|subtitle| {
                    let (sub_group, sub_group_offset) =
                        supporter_subtitles_sanitize_evidence(subtitle);
                    supporter_subtitles_evidence_is_usable(sub_group, sub_group_offset)
                        .then_some(sub_group_offset)
                })
                .fold((0, 0), |(matched_count, offset_count), offset| {
                    (
                        matched_count + 1,
                        offset_count + u32::from(offset.is_some_and(|offset| offset != 0)),
                    )
                });

            if let Some(Loadable::Ready(subtitles)) = &mut resource.content {
                let mut displayed_ids = subtitles
                    .iter()
                    .map(|subtitle| subtitle.id.clone())
                    .collect::<HashSet<_>>();

                for subtitle in subtitles.iter_mut() {
                    subtitle.sub_group = None;
                    subtitle.sub_group_offset = None;

                    if let Some((sub_group, sub_group_offset)) =
                        evidence_by_id.get(subtitle.id.as_str())
                    {
                        subtitle.sub_group = *sub_group;
                        subtitle.sub_group_offset = *sub_group_offset;
                    }
                }

                let mut appended_per_language = HashMap::<String, usize>::new();
                for candidate in evidence {
                    if displayed_ids.contains(&candidate.id) {
                        continue;
                    }

                    let (sub_group, sub_group_offset) =
                        supporter_subtitles_sanitize_evidence(candidate);
                    if !supporter_subtitles_evidence_is_usable(sub_group, sub_group_offset) {
                        continue;
                    }

                    let appended = appended_per_language
                        .entry(candidate.lang.clone())
                        .or_default();
                    if *appended >= SUPPORTER_SUBTITLES_MAX_APPENDED_PER_LANGUAGE {
                        continue;
                    }

                    let mut candidate = candidate.clone();
                    candidate.sub_group = sub_group;
                    candidate.sub_group_offset = sub_group_offset;
                    displayed_ids.insert(candidate.id.clone());
                    subtitles.push(candidate);
                    *appended += 1;
                }
            }

            Loadable::Ready(SupporterSubtitlesAutoSyncSummary {
                matched_count,
                offset_count,
            })
        }
        Ok(_) => Loadable::Err(CtxError::from(EnvError::AddonTransport(
            "expected subtitles response".to_owned(),
        ))),
    };

    let auto_sync = supporter_subtitles
        .auto_sync
        .as_mut()
        .expect("validated supporter subtitle auto-sync request");
    auto_sync.result = next;
    Effects::none()
}

fn supporter_subtitles_sanitize_evidence(subtitle: &Subtitles) -> (Option<u32>, Option<i64>) {
    let sub_group = subtitle.sub_group;
    let sub_group_offset = sub_group.and_then(|_| {
        subtitle.sub_group_offset.filter(|offset| {
            (-SUPPORTER_SUBTITLES_MAX_OFFSET_MS..=SUPPORTER_SUBTITLES_MAX_OFFSET_MS)
                .contains(offset)
                && offset % SUPPORTER_SUBTITLES_OFFSET_STEP_MS == 0
        })
    });

    (sub_group, sub_group_offset)
}

fn supporter_subtitles_evidence_is_usable(
    sub_group: Option<u32>,
    sub_group_offset: Option<i64>,
) -> bool {
    sub_group == Some(0) || sub_group_offset.is_some()
}

fn supporter_subtitles_language_matches(
    context: &SupporterSubtitlesAutoSyncContext,
    subtitle: &Subtitles,
) -> bool {
    context
        .subtitles_language
        .as_ref()
        .map_or(true, |language| {
            subtitle.lang.eq_ignore_ascii_case(language)
        })
}

fn seek_update<E: Env + 'static>(
    selected: Option<&Selected>,
    video_params: Option<&VideoParams>,
    series_info: Option<&SeriesInfo>,
    library_item: Option<&LibraryItem>,
    seek_history: &mut Vec<SeekLog>,
    outro: Option<u64>,
    profile: &Profile,
) -> Effects {
    let has_seeks_or_outro = !seek_history.is_empty() || matches!(outro, Some(outro) if outro > 0);

    let should_collect_seek_logs = profile
        .auth
        .as_ref()
        .map(|auth| {
            let premium = auth
                .user
                .premium_expire
                .filter(|premium_expire| premium_expire > &Utc::now());

            // only if user is not premium
            premium.is_none()
        })
        // and not guest
        .unwrap_or_default();

    let seek_request_effects = match (
        has_seeks_or_outro,
        selected,
        video_params,
        series_info,
        library_item,
        should_collect_seek_logs,
    ) {
        (true, Some(selected), Some(video_params), Some(series_info), Some(library_item), true) => {
            // live streams will not have opensubtitle hash so just relying on URL and Torrent is enough.
            let stream_source_supported = matches!(
                &selected.stream.source,
                StreamSource::Url { .. } | StreamSource::Torrent { .. }
            );
            match (
                stream_source_supported,
                video_params.hash.clone(),
                file_name_hash(video_params),
            ) {
                (true, Some(os_hash), Some(stream_name_hash)) => {
                    let seek_log_req = SeekLogRequest {
                        os_hash,
                        item_id: library_item.id.to_owned(),
                        series_info: series_info.to_owned(),
                        stream_name_hash,
                        duration: library_item.state.duration,
                        seek_history: seek_history.to_owned(),
                        skip_outro: outro.map(|time| vec![time]).unwrap_or_default(),
                    };

                    Effects::one(push_seek_to_api::<E>(seek_log_req)).unchanged()
                }
                _ => Effects::none().unchanged(),
            }
        }
        _ => Effects::none().unchanged(),
    };

    seek_request_effects.join(eq_update(seek_history, vec![]))
}

/// base64 encoded SHA-256 of the video file name
fn file_name_hash(video_params: &VideoParams) -> Option<String> {
    video_params.filename.as_ref().map(|file_name| {
        use sha2::Digest;
        let mut sha256 = sha2::Sha256::new();
        sha256.update(file_name);
        let sha256_encoded = sha256.finalize();

        BASE64.encode(sha256_encoded)
    })
}

fn push_seek_to_api<E: Env + 'static>(seek_log_req: SeekLogRequest) -> Effect {
    let api_request = APIRequest::SeekLog(seek_log_req.clone());

    EffectFuture::Concurrent(
        fetch_api::<E, _, _, SuccessResponse>(&api_request)
            .map_err(CtxError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => future::ok(result),
                APIResult::Err(error) => future::err(CtxError::from(error)),
            })
            .map(move |result| Msg::Internal(Internal::SeekLogsResult(seek_log_req, result)))
            .boxed_env(),
    )
    .into()
}

fn intro_outro_update<E: Env + 'static>(
    intro_outro: &mut Option<IntroOutro>,
    profile: &Profile,
    selected: Option<&Selected>,
    video_params: Option<&VideoParams>,
    series_info: Option<&SeriesInfo>,
    library_item: Option<&LibraryItem>,
    analytics_context: Option<&AnalyticsContext>,
    skip_gaps: &mut Option<(SkipGapsRequest, Loadable<SkipGapsResponse, CtxError>)>,
) -> Effects {
    let skip_gaps_effects = skip_gaps_update::<E>(
        profile,
        selected,
        video_params,
        series_info,
        library_item,
        analytics_context,
        skip_gaps,
    );

    let intro_outro_effects = match (skip_gaps, library_item) {
        (Some((request, Loadable::Ready(response))), Some(_)) if request.duration > 0 => {
            let gaps = response.gaps.get(&request.duration);
            let outro_time = gaps.and_then(|gaps| gaps.outro);
            let intro_time = gaps
                .and_then(|gaps| gaps.seek_history.first())
                .map(|seek_event| IntroData {
                    from: seek_event.from,
                    to: seek_event.to,
                    duration: None,
                });

            eq_update(
                intro_outro,
                Some(IntroOutro {
                    intro: intro_time,
                    outro: outro_time,
                }),
            )
        }
        _ => eq_update(intro_outro, None),
    };

    skip_gaps_effects.join(intro_outro_effects)
}

fn skip_gaps_update<E: Env + 'static>(
    profile: &Profile,
    selected: Option<&Selected>,
    video_params: Option<&VideoParams>,
    series_info: Option<&SeriesInfo>,
    library_item: Option<&LibraryItem>,
    analytics_context: Option<&AnalyticsContext>,
    skip_gaps: &mut Option<(SkipGapsRequest, Loadable<SkipGapsResponse, CtxError>)>,
) -> Effects {
    let active_premium = profile.auth.as_ref().and_then(|auth| {
        auth.user
            .premium_expire
            .filter(|premium_expire| premium_expire > &E::now())
            .map(|premium_expire| (premium_expire, auth.key.clone()))
    });

    let skip_gaps_request_effects = match (
        active_premium,
        selected,
        video_params,
        series_info,
        library_item,
    ) {
        (
            Some((_expires, auth_key)),
            Some(selected),
            Some(video_params),
            Some(series_info),
            Some(library_item),
        ) => {
            let stream_source_supported = matches!(
                &selected.stream.source,
                StreamSource::Url { .. } | StreamSource::Torrent { .. }
            );
            let duration = skip_gaps
                .as_ref()
                .map(|(request, _)| request.duration)
                .or_else(|| analytics_context.and_then(|context| context.player_duration));
            // even without an opensubtitles hash or a file name the API
            // can still match the skip gaps by item id, season and episode.
            match duration {
                Some(duration) if stream_source_supported && duration > 0 => {
                    let skip_gaps_request = SkipGapsRequest {
                        auth_key,
                        os_hash: video_params.hash.clone().unwrap_or_default(),
                        item_id: library_item.id.to_owned(),
                        series_info: series_info.to_owned(),
                        stream_name_hash: file_name_hash(video_params).unwrap_or_default(),
                        duration,
                    };

                    // no previous request, error, or different request
                    if skip_gaps.is_none()
                        || matches!(skip_gaps, Some((request, Loadable::Err(_))) | Some((request, _)) if request != &skip_gaps_request)
                    {
                        let skip_gaps_request_effects =
                            get_skip_gaps::<E>(skip_gaps_request.clone());

                        let skip_gaps_effects =
                            eq_update(skip_gaps, Some((skip_gaps_request, Loadable::Loading)));

                        Effects::one(skip_gaps_request_effects)
                            .unchanged()
                            .join(skip_gaps_effects)
                    } else {
                        Effects::none().unchanged()
                    }
                }
                _ => Effects::none().unchanged(),
            }
        }
        _ => Effects::none().unchanged(),
    };

    skip_gaps_request_effects
}

fn get_skip_gaps<E: Env + 'static>(skip_gaps_request: SkipGapsRequest) -> Effect {
    let api_request = APIRequest::SkipGaps(skip_gaps_request.clone());

    EffectFuture::Concurrent(
        fetch_api::<E, _, _, SkipGapsResponse>(&api_request)
            .map_err(CtxError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => future::ok(result),
                APIResult::Err(error) => future::err(CtxError::from(error)),
            })
            .map(move |result: Result<SkipGapsResponse, CtxError>| {
                Msg::Internal(Internal::SkipGapsResult(skip_gaps_request, result))
            })
            .boxed_env(),
    )
    .into()
}

fn get_supporter_subtitles_auto_sync<E: Env + 'static>(
    request_id: u64,
    context: SupporterSubtitlesAutoSyncContext,
    request: ResourceRequest,
) -> Effect {
    let endpoint = request
        .base
        .join("subsync")
        .expect("valid subtitle addon transport URL");
    let extra = request
        .path
        .extra
        .iter()
        .map(|value| {
            (
                value.name.clone(),
                serde_json::Value::String(value.value.clone()),
            )
        })
        .collect::<serde_json::Map<_, _>>();
    let body = serde_json::json!({
        "type": request.path.r#type,
        "id": request.path.id,
        "extra": extra,
    });
    let request = http::Request::post(endpoint.as_str())
        .header(http::header::CONTENT_TYPE, "application/json")
        .body(body)
        .expect("valid subtitle auto-sync request");

    EffectFuture::Concurrent(
        E::fetch::<_, ResourceResponse>(request)
            .map_err(CtxError::from)
            .map(move |result| {
                Msg::Internal(Internal::SupporterSubtitlesAutoSyncResult(
                    request_id, context, result,
                ))
            })
            .boxed_env(),
    )
    .into()
}

fn get_supporter_token<E: Env + 'static>(
    auth_key: AuthKey,
    request_id: u64,
    context: SupporterSubtitlesAutoSyncContext,
) -> Effect {
    let request = APIRequest::SupporterToken {
        auth_key: auth_key.clone(),
        audience: SUPPORTER_TOKEN_AUDIENCE.to_owned(),
    };

    EffectFuture::Concurrent(
        fetch_api::<E, _, _, SupporterTokenResponse>(&request)
            .map_err(CtxError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => future::ok(result),
                APIResult::Err(error) => future::err(CtxError::from(error)),
            })
            .map(move |result| {
                Msg::Internal(Internal::SupporterSubtitlesTokenResult(
                    request_id, context, auth_key, result,
                ))
            })
            .boxed_env(),
    )
    .into()
}

fn push_video_info_to_api<E: Env + 'static>(
    auth_key: &AuthKey,
    video_params: &VideoParams,
    video_info: &VideoInfo,
) -> Effect {
    let request = PutVideoInfoRequest {
        auth_key: auth_key.clone(),
        params: video_params.clone(),
        info: video_info.clone(),
    };

    let api_request = APIRequest::PutVideoInfo(request.clone());

    EffectFuture::Concurrent(
        fetch_api::<E, _, _, SuccessResponse>(&api_request)
            .map_err(EnvError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => future::ok(result),
                APIResult::Err(error) => future::err(EnvError::Fetch(error.message)),
            })
            .map(move |result| Msg::Internal(Internal::PutVideoInfoResult(request, result)))
            .boxed_env(),
    )
    .into()
}

fn get_video_info_from_api<E: Env + 'static>(
    auth_key: &AuthKey,
    video_params: &VideoParams,
) -> Effect {
    let request = GetVideoInfoRequest {
        auth_key: auth_key.clone(),
        params: video_params.clone(),
    };

    let api_request = APIRequest::GetVideoInfo(request.clone());

    EffectFuture::Concurrent(
        fetch_api::<E, _, _, GetVideoInfoResponse>(&api_request)
            .map_err(EnvError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => future::ok(result),
                APIResult::Err(error) => future::err(EnvError::Fetch(error.message)),
            })
            .map(move |result| Msg::Internal(Internal::GetVideoInfoResult(request, result)))
            .boxed_env(),
    )
    .into()
}

fn player_event_effects<E: Env + 'static>(
    addons: &[Descriptor],
    selected: Option<&Selected>,
    analytics_context: Option<&AnalyticsContext>,
    action: Option<PlayerEventAction>,
) -> Effects {
    match (
        action,
        selected.and_then(|selected| selected.stream_request.as_ref()),
    ) {
        (Some(action), Some(stream_request)) => addon_events_effects::<E>(
            addons,
            vec![player_event_path(
                &stream_request.path.r#type,
                &stream_request.path.id,
                action,
                analytics_context
                    .and_then(|analytics_context| analytics_context.time)
                    .unwrap_or_default(),
                analytics_context
                    .and_then(|analytics_context| analytics_context.duration)
                    .unwrap_or_default(),
            )],
        ),
        _ => Effects::none().unchanged(),
    }
}

/// Sends watched state for meta item on every Watched state change of the library item
fn send_watched<E: Env + 'static>(auth_key: AuthKey, meta_path: &ResourcePath) -> Effect {
    let meta_id = meta_path.id.to_owned();

    let request = RatingSendRequest {
        auth_key,
        meta_item_id: meta_id.to_owned(),
        meta_item_type: meta_path.r#type.to_owned(),
        rating: Some(Rating::Watched),
    };

    EffectFuture::Concurrent(
        E::fetch::<_, RatingSendResponse>(request.into())
            .map(enclose::enclose!((meta_id) move |result| {
                Msg::Internal(Internal::WatchedSendResult(
                    meta_id, result,
                ))
            }))
            .boxed_env(),
    )
    .into()
}

#[cfg(test)]
mod tests {
    use std::any::Any;

    use chrono::Duration;
    use futures::future;
    use serde_json::json;
    use url::Url;

    use crate::{
        models::{
            common::{Loadable, ResourceError, ResourceLoadable},
            ctx::{Ctx, CtxError, OtherError},
        },
        runtime::{
            msg::{Action, ActionLoad, Internal, Msg},
            Effects, Env, EnvError, EnvFutureExt, TryEnvFuture, UpdateWithCtx,
        },
        types::{
            addon::{
                Descriptor, DescriptorFlags, ExtraValue, Manifest, ResourcePath, ResourceRequest,
                ResourceResponse,
            },
            api::{APIError, SupporterTokenResponse},
            profile::{Auth, AuthKey, Profile, User},
            resource::{Stream, Subtitles},
        },
        unit_tests::{Request, TestEnv, FETCH_HANDLER, REQUESTS},
    };

    use super::{
        supporter_subtitles_auto_sync, supporter_subtitles_auto_sync_defer,
        supporter_subtitles_auto_sync_language, supporter_subtitles_auto_sync_request,
        supporter_subtitles_auto_sync_result, supporter_subtitles_auto_sync_resume,
        supporter_subtitles_clear, supporter_subtitles_replace_extra,
        supporter_subtitles_token_result, Player, Selected, SupporterSubtitles,
        SupporterSubtitlesAutoSync, VideoParams, OPEN_SUBTITLES_ADDON_ID,
    };

    const VIDEO_DURATION_MS: u64 = 7_200_000;

    fn pending_fetch(_: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        future::pending().boxed_env()
    }

    fn addon_base() -> Url {
        Url::parse("https://opensubtitles.example/manifest.json").unwrap()
    }

    fn premium_profile(authenticated: bool) -> Profile {
        Profile {
            auth: authenticated.then(|| Auth {
                key: AuthKey("auth-key".to_owned()),
                user: User {
                    premium_expire: Some(TestEnv::now() + Duration::days(1)),
                    ..Default::default()
                },
            }),
            addons: vec![Descriptor {
                manifest: Manifest {
                    id: OPEN_SUBTITLES_ADDON_ID.to_owned(),
                    ..Default::default()
                },
                transport_url: addon_base(),
                flags: DescriptorFlags {
                    official: true,
                    ..Default::default()
                },
            }],
            ..Default::default()
        }
    }

    fn playback() -> (Selected, VideoParams, Vec<ResourceLoadable<Vec<Subtitles>>>) {
        let path = ResourcePath::without_extra("subtitles", "series", "tt123:1:2");
        let request = ResourceRequest::new(
            addon_base(),
            ResourcePath {
                extra: vec![
                    ExtraValue {
                        name: "videoHash".to_owned(),
                        value: "video-hash".to_owned(),
                    },
                    ExtraValue {
                        name: "videoSize".to_owned(),
                        value: "200".to_owned(),
                    },
                    ExtraValue {
                        name: "videoFilename".to_owned(),
                        value: "video.mkv".to_owned(),
                    },
                ],
                ..path.clone()
            },
        );

        (
            Selected {
                stream: Stream::default(),
                stream_request: None,
                meta_request: None,
                subtitles_path: Some(path),
            },
            VideoParams {
                hash: Some("video-hash".to_owned()),
                size: Some(200),
                filename: Some("video.mkv".to_owned()),
                fps_milli: Some(23_976),
                embedded_subtitle_signature: Some("v2.Abc_-01".to_owned()),
            },
            vec![ResourceLoadable {
                request,
                content: Some(Loadable::Ready(vec![
                    subtitle("1", "https://example.com/1.srt"),
                    subtitle("2", "https://example.com/2.srt"),
                    subtitle("3", "https://example.com/3.srt"),
                    subtitle("4", "https://example.com/4.srt"),
                ])),
            }],
        )
    }

    fn supporter_subtitles_with_token() -> SupporterSubtitles {
        SupporterSubtitles {
            token: Some((
                AuthKey("auth-key".to_owned()),
                SupporterTokenResponse {
                    token: "supporter-token".to_owned(),
                    expires_in: 600,
                },
                TestEnv::now(),
            )),
            ..Default::default()
        }
    }

    fn press(profile: &Profile, supporter_subtitles: &mut SupporterSubtitles) -> Effects {
        let (selected, video_params, subtitles) = playback();
        supporter_subtitles_auto_sync::<TestEnv>(
            profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
            supporter_subtitles,
        )
    }

    fn token_result(
        profile: &Profile,
        supporter_subtitles: &mut SupporterSubtitles,
        result: Result<SupporterTokenResponse, CtxError>,
    ) -> Effects {
        let auto_sync = supporter_subtitles.auto_sync.clone().unwrap();
        supporter_subtitles_token_result::<TestEnv>(
            profile,
            supporter_subtitles,
            auto_sync.request_id,
            &auto_sync.context,
            profile.auth_key().unwrap(),
            &result,
        )
    }

    fn sync_result(
        profile: &Profile,
        supporter_subtitles: &mut SupporterSubtitles,
        result: Result<ResourceResponse, CtxError>,
    ) -> Effects {
        let (_, _, mut subtitles) = playback();
        let auto_sync = supporter_subtitles.auto_sync.clone().unwrap();
        supporter_subtitles_auto_sync_result::<TestEnv>(
            profile,
            supporter_subtitles,
            &mut subtitles,
            auto_sync.request_id,
            &auto_sync.context,
            &result,
        )
    }

    fn token_response(token: &str) -> Result<SupporterTokenResponse, CtxError> {
        Ok(SupporterTokenResponse {
            token: token.to_owned(),
            expires_in: 600,
        })
    }

    fn http_status(status: u16) -> Result<ResourceResponse, CtxError> {
        Err(CtxError::from(EnvError::Fetch(format!(
            "Unexpected HTTP status code {status}"
        ))))
    }

    fn request(index: usize) -> (String, serde_json::Value) {
        let requests = REQUESTS.read().unwrap();
        (
            requests[index].url.clone(),
            serde_json::from_str(&requests[index].body).unwrap(),
        )
    }

    fn subtitle(id: &str, url: &str) -> Subtitles {
        Subtitles {
            id: id.to_owned(),
            lang: "eng".to_owned(),
            url: Url::parse(url).unwrap(),
            label: None,
            sub_group: None,
            sub_group_offset: None,
            fonts: vec![],
        }
    }

    #[test]
    fn supporter_subtitles_action_uses_the_direct_auto_sync_contract() {
        let legacy_action = serde_json::from_value::<Action>(json!({
            "action": "Player",
            "args": {
                "action": "SupporterSubtitlesAutoSync"
            }
        }))
        .expect("action should deserialize");

        assert!(matches!(
            legacy_action,
            Action::Player(crate::runtime::msg::ActionPlayer::SupporterSubtitlesAutoSync(None))
        ));

        let selected_action = serde_json::from_value::<Action>(json!({
            "action": "Player",
            "args": {
                "action": "SupporterSubtitlesAutoSync",
                "args": {
                    "subtitlesLanguage": "bul",
                    "subtitlesDisabled": false
                }
            }
        }))
        .expect("selected language action should deserialize");

        assert!(matches!(
            selected_action,
            Action::Player(
                crate::runtime::msg::ActionPlayer::SupporterSubtitlesAutoSync(Some(args))
            ) if args.subtitles_language.as_deref() == Some("bul") && !args.subtitles_disabled
        ));
    }

    #[test]
    fn supporter_subtitles_auto_sync_uses_only_an_explicit_active_language() {
        let active = crate::runtime::msg::SupporterSubtitlesAutoSyncArgs {
            subtitles_language: Some("bul".to_owned()),
            subtitles_disabled: false,
        };
        let missing_active_language =
            crate::runtime::msg::SupporterSubtitlesAutoSyncArgs::default();
        let disabled = crate::runtime::msg::SupporterSubtitlesAutoSyncArgs {
            subtitles_language: Some("bul".to_owned()),
            subtitles_disabled: true,
        };

        assert_eq!(
            supporter_subtitles_auto_sync_language(Some(&active)).as_deref(),
            Some("bul")
        );
        assert_eq!(
            supporter_subtitles_auto_sync_language(Some(&missing_active_language)),
            None
        );
        assert_eq!(supporter_subtitles_auto_sync_language(None), None);
        assert_eq!(
            supporter_subtitles_auto_sync_language(Some(&disabled)),
            None
        );
    }

    #[test]
    fn supporter_subtitles_auto_sync_is_supporter_gated_and_requests_only_the_official_addon() {
        let _test_env_guard = TestEnv::reset().expect("test env should lock");
        *FETCH_HANDLER.write().unwrap() = Box::new(pending_fetch);
        let (selected, video_params, subtitles) = playback();
        let profile = premium_profile(true);
        let (context, request) = supporter_subtitles_auto_sync_request(
            &profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
        )
        .expect("official subtitle resource should be available");

        assert_eq!(context.base, addon_base());
        assert!(context.path.extra.is_empty());
        assert_eq!(context.video_fps_milli, Some(23_976));
        assert_eq!(context.video_duration_ms, Some(VIDEO_DURATION_MS));
        assert_eq!(context.subtitles_language.as_deref(), Some("eng"));
        assert_eq!(
            context.embedded_subtitle_signature.as_deref(),
            Some("v2.Abc_-01")
        );
        assert_eq!(
            request.path.get_extra_first_value("autoSync"),
            Some(&"true".to_owned())
        );
        assert_eq!(
            request
                .path
                .get_extra_first_value("populateGroupsUpToSeconds"),
            Some(&"5".to_owned())
        );
        assert_eq!(
            request.path.get_extra_first_value("videoFpsMilli"),
            Some(&"23976".to_owned())
        );
        assert_eq!(
            request.path.get_extra_first_value("videoDurationMs"),
            Some(&VIDEO_DURATION_MS.to_string())
        );
        assert!(request
            .path
            .get_extra_first_value("subtitlesLanguage")
            .is_none());
        assert_eq!(
            request
                .path
                .get_extra_first_value("embeddedSubtitleSignature"),
            Some(&"v2.Abc_-01".to_owned())
        );
        assert!(request.path.get_extra_first_value("authKey").is_none());

        let mut supporter_subtitles = supporter_subtitles_with_token();
        let effects = supporter_subtitles_auto_sync::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
            &mut supporter_subtitles,
        );
        assert_eq!(effects.len(), 1);
        assert!(supporter_subtitles
            .auto_sync
            .as_ref()
            .unwrap()
            .result
            .is_loading());

        let requests = REQUESTS.read().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].url, "https://opensubtitles.example/subsync");
        assert_eq!(requests[0].method, "POST");
        assert_eq!(
            requests[0].headers.get("content-type").map(String::as_str),
            Some("application/json")
        );
        let body = serde_json::from_str::<serde_json::Value>(&requests[0].body)
            .expect("auto-sync body should be JSON");
        assert_eq!(body["type"], "series");
        assert_eq!(body["id"], "tt123:1:2");
        assert_eq!(body["extra"]["autoSync"], "true");
        assert_eq!(
            body["extra"]["videoDurationMs"],
            VIDEO_DURATION_MS.to_string()
        );
        assert!(body["extra"].get("subtitlesLanguage").is_none());
        assert_eq!(body["extra"]["embeddedSubtitleSignature"], "v2.Abc_-01");
        assert_eq!(body["extra"]["supporterToken"], "supporter-token");
        assert!(body["extra"].get("authKey").is_none());
        drop(requests);

        let duplicate_effects = supporter_subtitles_auto_sync::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
            &mut supporter_subtitles,
        );
        assert!(duplicate_effects.is_empty());
        assert!(!duplicate_effects.has_changed);
        assert_eq!(REQUESTS.read().unwrap().len(), 1);

        supporter_subtitles.auto_sync.as_mut().unwrap().result =
            Loadable::Ready(super::SupporterSubtitlesAutoSyncSummary {
                matched_count: 0,
                offset_count: 0,
            });
        let no_evidence_retry = supporter_subtitles_auto_sync::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
            &mut supporter_subtitles,
        );
        assert_eq!(no_evidence_retry.len(), 1);
        assert!(supporter_subtitles
            .auto_sync
            .as_ref()
            .unwrap()
            .result
            .is_loading());
        assert_eq!(REQUESTS.read().unwrap().len(), 2);

        supporter_subtitles.auto_sync.as_mut().unwrap().result =
            Loadable::Ready(super::SupporterSubtitlesAutoSyncSummary {
                matched_count: 1,
                offset_count: 0,
            });
        let evidence_rerun = supporter_subtitles_auto_sync::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
            &mut supporter_subtitles,
        );
        assert_eq!(evidence_rerun.len(), 1);
        assert!(supporter_subtitles
            .auto_sync
            .as_ref()
            .unwrap()
            .result
            .is_loading());
        assert_eq!(REQUESTS.read().unwrap().len(), 3);

        let mut signed_out = SupporterSubtitles::default();
        let signed_out_effects = supporter_subtitles_auto_sync::<TestEnv>(
            &premium_profile(false),
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
            &mut signed_out,
        );
        assert!(signed_out_effects.is_empty());
        assert!(signed_out_effects.has_changed);
        assert!(matches!(
            signed_out.auto_sync.as_ref().unwrap().result.err(),
            Some(CtxError::Other(OtherError::UserNotLoggedIn))
        ));
        assert_eq!(REQUESTS.read().unwrap().len(), 3);

        let untrusted_base = Url::parse("https://untrusted.example/manifest.json").unwrap();
        let mut duplicate_profile = profile.clone();
        let mut untrusted_addon = duplicate_profile.addons[0].clone();
        untrusted_addon.transport_url = untrusted_base.clone();
        untrusted_addon.flags.official = false;
        duplicate_profile.addons.insert(0, untrusted_addon);
        let mut duplicate_subtitles = subtitles.clone();
        let mut untrusted_resource = duplicate_subtitles[0].clone();
        untrusted_resource.request.base = untrusted_base;
        duplicate_subtitles.insert(0, untrusted_resource);
        let (duplicate_context, _) = supporter_subtitles_auto_sync_request(
            &duplicate_profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &duplicate_subtitles,
        )
        .expect("untrusted duplicate should not shadow the official addon");
        assert_eq!(duplicate_context.base, addon_base());

        let mut legacy_signature_video_params = video_params.clone();
        legacy_signature_video_params.embedded_subtitle_signature =
            Some("v1.Legacy_-01".to_owned());
        let (legacy_context, legacy_request) = supporter_subtitles_auto_sync_request(
            &profile,
            Some(&selected),
            Some(&legacy_signature_video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
        )
        .expect("legacy embedded timing should remain supported");
        assert_eq!(
            legacy_context.embedded_subtitle_signature.as_deref(),
            Some("v1.Legacy_-01")
        );
        assert_eq!(
            legacy_request
                .path
                .get_extra_first_value("embeddedSubtitleSignature"),
            Some(&"v1.Legacy_-01".to_owned())
        );

        let mut event_signature_video_params = video_params.clone();
        event_signature_video_params.embedded_subtitle_signature = Some("v3.Events_-01".to_owned());
        let (event_context, event_request) = supporter_subtitles_auto_sync_request(
            &profile,
            Some(&selected),
            Some(&event_signature_video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
        )
        .expect("event-track embedded timing should be supported");
        assert_eq!(
            event_context.embedded_subtitle_signature.as_deref(),
            Some("v3.Events_-01")
        );
        assert_eq!(
            event_request
                .path
                .get_extra_first_value("embeddedSubtitleSignature"),
            Some(&"v3.Events_-01".to_owned())
        );

        let mut future_signature_video_params = video_params.clone();
        future_signature_video_params.embedded_subtitle_signature =
            Some("v9.Future_-01".to_owned());
        let (future_context, future_request) = supporter_subtitles_auto_sync_request(
            &profile,
            Some(&selected),
            Some(&future_signature_video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
        )
        .expect("future signature versions should flow through to the addon");
        assert_eq!(
            future_context.embedded_subtitle_signature.as_deref(),
            Some("v9.Future_-01")
        );
        assert_eq!(
            future_request
                .path
                .get_extra_first_value("embeddedSubtitleSignature"),
            Some(&"v9.Future_-01".to_owned())
        );

        let mut invalid_signature_video_params = video_params.clone();
        invalid_signature_video_params.embedded_subtitle_signature = Some("v1.invalid!".to_owned());
        let (invalid_context, invalid_request) = supporter_subtitles_auto_sync_request(
            &profile,
            Some(&selected),
            Some(&invalid_signature_video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
        )
        .expect("invalid embedded timing should not invalidate the subtitle request");
        assert!(invalid_context.embedded_subtitle_signature.is_none());
        assert!(invalid_request
            .path
            .get_extra_first_value("embeddedSubtitleSignature")
            .is_none());

        let mut oversized_signature_video_params = video_params.clone();
        oversized_signature_video_params.embedded_subtitle_signature =
            Some(format!("v2.{}", "A".repeat(6 * 1024 - 2)));
        let (oversized_context, oversized_request) = supporter_subtitles_auto_sync_request(
            &profile,
            Some(&selected),
            Some(&oversized_signature_video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
        )
        .expect("oversized embedded timing should not invalidate the subtitle request");
        assert!(oversized_context.embedded_subtitle_signature.is_none());
        assert!(oversized_request
            .path
            .get_extra_first_value("embeddedSubtitleSignature")
            .is_none());
    }

    #[test]
    fn supporter_subtitles_auto_sync_waits_for_initial_subtitles() {
        let _test_env_guard = TestEnv::reset().expect("test env should lock");
        *FETCH_HANDLER.write().unwrap() = Box::new(pending_fetch);
        let (selected, video_params, mut subtitles) = playback();
        let profile = premium_profile(true);
        let ready_subtitles = subtitles[0]
            .content
            .as_ref()
            .and_then(Loadable::ready)
            .cloned()
            .unwrap();
        subtitles[0].content = Some(Loadable::Loading);
        let mut supporter_subtitles = SupporterSubtitles::default();

        let waiting_effects = supporter_subtitles_auto_sync::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
            &mut supporter_subtitles,
        );

        assert!(waiting_effects.is_empty());
        assert!(!waiting_effects.has_changed);
        assert!(supporter_subtitles.auto_sync.is_none());
        assert_eq!(
            supporter_subtitles
                .pending_auto_sync
                .as_ref()
                .and_then(|pending| pending.subtitles_language.as_deref()),
            Some("eng")
        );
        assert!(REQUESTS.read().unwrap().is_empty());

        subtitles[0].content = Some(Loadable::Ready(ready_subtitles));
        let resumed_effects = supporter_subtitles_auto_sync_resume::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            &subtitles,
            &mut supporter_subtitles,
        );

        assert_eq!(resumed_effects.len(), 1);
        assert!(supporter_subtitles.pending_auto_sync.is_none());
        assert!(supporter_subtitles
            .auto_sync
            .as_ref()
            .is_some_and(|auto_sync| auto_sync.result.is_loading()));
        assert_eq!(REQUESTS.read().unwrap().len(), 1);
    }

    #[test]
    fn supporter_subtitles_auto_sync_waits_for_initial_video_params() {
        let _test_env_guard = TestEnv::reset().expect("test env should lock");
        *FETCH_HANDLER.write().unwrap() = Box::new(pending_fetch);
        let (selected, video_params, subtitles) = playback();
        let profile = premium_profile(true);
        let mut player = Player {
            selected: Some(selected.clone()),
            subtitles: subtitles.clone(),
            ..Default::default()
        };
        let mut supporter_subtitles = SupporterSubtitles::default();

        assert!(!player.auto_sync_ready(&profile));
        let waiting_effects = supporter_subtitles_auto_sync::<TestEnv>(
            &profile,
            Some(&selected),
            None,
            Some(VIDEO_DURATION_MS),
            None,
            &subtitles,
            &mut supporter_subtitles,
        );

        assert!(waiting_effects.is_empty());
        assert!(!waiting_effects.has_changed);
        assert!(supporter_subtitles.auto_sync.is_none());
        assert!(supporter_subtitles.pending_auto_sync.is_some());
        assert!(REQUESTS.read().unwrap().is_empty());

        player.video_params = Some(video_params.clone());
        assert!(player.auto_sync_ready(&profile));
        let resumed_effects = supporter_subtitles_auto_sync_resume::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            &subtitles,
            &mut supporter_subtitles,
        );

        assert_eq!(resumed_effects.len(), 1);
        assert!(supporter_subtitles.pending_auto_sync.is_none());
        assert!(supporter_subtitles
            .auto_sync
            .as_ref()
            .is_some_and(|auto_sync| auto_sync.result.is_loading()));
        assert_eq!(REQUESTS.read().unwrap().len(), 1);
    }

    #[test]
    fn supporter_subtitles_auto_sync_resumes_once_with_the_latest_video_params() {
        let _test_env_guard = TestEnv::reset().expect("test env should lock");
        *FETCH_HANDLER.write().unwrap() = Box::new(pending_fetch);
        let (selected, mut initial_video_params, mut subtitles) = playback();
        let profile = premium_profile(true);
        initial_video_params.hash = None;
        initial_video_params.size = None;
        initial_video_params.fps_milli = None;
        subtitles[0]
            .request
            .path
            .extra
            .retain(|extra| extra.name == "videoFilename");
        let ready_subtitles = subtitles[0]
            .content
            .as_ref()
            .and_then(Loadable::ready)
            .cloned()
            .unwrap();
        let mut supporter_subtitles = supporter_subtitles_with_token();

        let initial_effects = supporter_subtitles_auto_sync::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&initial_video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
            &mut supporter_subtitles,
        );
        assert_eq!(initial_effects.len(), 1);
        assert_eq!(REQUESTS.read().unwrap().len(), 1);
        let stale_request = supporter_subtitles.auto_sync.as_ref().unwrap().clone();

        supporter_subtitles_auto_sync_defer(&mut supporter_subtitles, &mut subtitles);
        supporter_subtitles_replace_extra(
            &mut subtitles[0].request.path.extra,
            "videoHash",
            Some("video-hash".to_owned()),
        );
        supporter_subtitles_replace_extra(
            &mut subtitles[0].request.path.extra,
            "videoSize",
            Some("200".to_owned()),
        );
        subtitles[0].content = Some(Loadable::Loading);
        let (_, latest_video_params, _) = playback();

        let waiting_effects = supporter_subtitles_auto_sync_resume::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&latest_video_params),
            Some(VIDEO_DURATION_MS),
            &subtitles,
            &mut supporter_subtitles,
        );
        assert!(waiting_effects.is_empty());
        assert!(!waiting_effects.has_changed);
        assert_eq!(REQUESTS.read().unwrap().len(), 1);

        supporter_subtitles_auto_sync_defer(&mut supporter_subtitles, &mut subtitles);
        assert_eq!(REQUESTS.read().unwrap().len(), 1);
        let stale_result = Ok(ResourceResponse::Subtitles { subtitles: vec![] });
        let stale_effects = supporter_subtitles_auto_sync_result::<TestEnv>(
            &profile,
            &mut supporter_subtitles,
            &mut subtitles,
            stale_request.request_id,
            &stale_request.context,
            &stale_result,
        );
        assert!(!stale_effects.has_changed);
        assert!(supporter_subtitles
            .auto_sync
            .as_ref()
            .unwrap()
            .result
            .is_loading());

        subtitles[0].content = Some(Loadable::Ready(ready_subtitles));
        let resumed_effects = supporter_subtitles_auto_sync_resume::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&latest_video_params),
            Some(VIDEO_DURATION_MS),
            &subtitles,
            &mut supporter_subtitles,
        );
        assert_eq!(resumed_effects.len(), 1);
        assert!(supporter_subtitles.pending_auto_sync.is_none());
        let requests = REQUESTS.read().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1].method, "POST");
        let body = serde_json::from_str::<serde_json::Value>(&requests[1].body)
            .expect("resumed auto-sync body should be JSON");
        assert_eq!(body["extra"]["videoHash"], "video-hash");
        assert_eq!(body["extra"]["videoSize"], "200");
        assert_eq!(body["extra"]["videoFpsMilli"], "23976");
        assert_eq!(
            body["extra"]["videoDurationMs"],
            VIDEO_DURATION_MS.to_string()
        );
        assert!(body["extra"].get("subtitlesLanguage").is_none());
        assert_eq!(body["extra"]["embeddedSubtitleSignature"], "v2.Abc_-01");
        drop(requests);

        let duplicate_resume = supporter_subtitles_auto_sync_resume::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&latest_video_params),
            Some(VIDEO_DURATION_MS),
            &subtitles,
            &mut supporter_subtitles,
        );
        assert!(duplicate_resume.is_empty());
        assert!(!duplicate_resume.has_changed);
        assert_eq!(REQUESTS.read().unwrap().len(), 2);
    }

    #[test]
    fn supporter_subtitles_auto_sync_restarts_a_completed_result_after_video_params_change() {
        let _test_env_guard = TestEnv::reset().expect("test env should lock");
        *FETCH_HANDLER.write().unwrap() = Box::new(pending_fetch);
        let (selected, video_params, mut subtitles) = playback();
        let profile = premium_profile(true);
        let mut supporter_subtitles = SupporterSubtitles::default();
        supporter_subtitles_auto_sync::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
            &mut supporter_subtitles,
        );
        supporter_subtitles.auto_sync.as_mut().unwrap().result =
            Loadable::Ready(super::SupporterSubtitlesAutoSyncSummary {
                matched_count: 1,
                offset_count: 0,
            });

        let defer_effects =
            supporter_subtitles_auto_sync_defer(&mut supporter_subtitles, &mut subtitles);
        assert!(defer_effects.has_changed);
        assert!(supporter_subtitles
            .auto_sync
            .as_ref()
            .unwrap()
            .result
            .is_loading());

        let resumed_effects = supporter_subtitles_auto_sync_resume::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            &subtitles,
            &mut supporter_subtitles,
        );
        assert_eq!(resumed_effects.len(), 1);
        assert!(supporter_subtitles.pending_auto_sync.is_none());
        assert_eq!(REQUESTS.read().unwrap().len(), 2);
    }

    #[test]
    fn supporter_subtitles_auto_sync_reports_subtitle_refresh_errors() {
        let _test_env_guard = TestEnv::reset().expect("test env should lock");
        *FETCH_HANDLER.write().unwrap() = Box::new(pending_fetch);
        let (selected, video_params, mut subtitles) = playback();
        let profile = premium_profile(true);
        let mut supporter_subtitles = SupporterSubtitles::default();
        supporter_subtitles_auto_sync::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
            &mut supporter_subtitles,
        );
        supporter_subtitles_auto_sync_defer(&mut supporter_subtitles, &mut subtitles);
        subtitles[0].content = Some(Loadable::Err(ResourceError::Env(EnvError::Fetch(
            "subtitles refresh failed".to_owned(),
        ))));

        let effects = supporter_subtitles_auto_sync_resume::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            &subtitles,
            &mut supporter_subtitles,
        );
        assert!(effects.has_changed);
        assert!(supporter_subtitles.pending_auto_sync.is_none());
        assert!(matches!(
            supporter_subtitles
                .auto_sync
                .as_ref()
                .unwrap()
                .result
                .err(),
            Some(CtxError::Env(EnvError::Fetch(message)))
                if message == "subtitles refresh failed"
        ));
        assert_eq!(REQUESTS.read().unwrap().len(), 1);
    }

    #[test]
    fn supporter_subtitles_auto_sync_merges_valid_evidence_and_ignores_stale_results() {
        let (selected, video_params, mut subtitles) = playback();
        let profile = premium_profile(true);
        if let Some(Loadable::Ready(items)) = &mut subtitles[0].content {
            items[1].sub_group = Some(9);
            items[1].sub_group_offset = Some(1_000);
        }
        let (context, _) = supporter_subtitles_auto_sync_request(
            &profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
        )
        .unwrap();
        let mut supporter_subtitles = SupporterSubtitles {
            auto_sync: Some(SupporterSubtitlesAutoSync {
                request_id: 2,
                context: context.clone(),
                result: Loadable::Loading,
            }),
            ..Default::default()
        };
        let result = Ok(ResourceResponse::Subtitles {
            subtitles: vec![
                Subtitles {
                    sub_group: Some(0),
                    sub_group_offset: Some(-30_000),
                    ..subtitle("3", "https://addon.example/replacement-3.srt")
                },
                Subtitles {
                    sub_group: Some(1),
                    sub_group_offset: Some(313),
                    ..subtitle("1", "https://addon.example/replacement-1.srt")
                },
                Subtitles {
                    sub_group: None,
                    sub_group_offset: Some(250),
                    ..subtitle("2", "https://addon.example/replacement-2.srt")
                },
                Subtitles {
                    sub_group: Some(2),
                    sub_group_offset: Some(30_250),
                    ..subtitle("4", "https://addon.example/replacement-4.srt")
                },
                Subtitles {
                    sub_group: Some(0),
                    sub_group_offset: Some(0),
                    ..subtitle("missing", "https://addon.example/missing.srt")
                },
                Subtitles {
                    sub_group: Some(3),
                    sub_group_offset: Some(500),
                    ..subtitle("missing-offset", "https://addon.example/missing-offset.srt")
                },
                Subtitles {
                    sub_group: Some(0),
                    ..subtitle("missing-third", "https://addon.example/missing-third.srt")
                },
                Subtitles {
                    sub_group: Some(0),
                    ..subtitle("missing-capped", "https://addon.example/missing-capped.srt")
                },
                Subtitles {
                    sub_group: Some(4),
                    ..subtitle("missing-loser", "https://addon.example/missing-loser.srt")
                },
                Subtitles {
                    lang: "spa".to_owned(),
                    sub_group: Some(0),
                    ..subtitle("missing-spa", "https://addon.example/missing-spa.srt")
                },
            ],
        });

        let stale_effects = supporter_subtitles_auto_sync_result::<TestEnv>(
            &profile,
            &mut supporter_subtitles,
            &mut subtitles,
            1,
            &context,
            &result,
        );
        assert!(!stale_effects.has_changed);
        assert!(supporter_subtitles
            .auto_sync
            .as_ref()
            .unwrap()
            .result
            .is_loading());

        let effects = supporter_subtitles_auto_sync_result::<TestEnv>(
            &profile,
            &mut supporter_subtitles,
            &mut subtitles,
            2,
            &context,
            &result,
        );
        assert!(effects.has_changed);
        assert_eq!(
            supporter_subtitles
                .auto_sync
                .as_ref()
                .unwrap()
                .result
                .ready(),
            Some(&super::SupporterSubtitlesAutoSyncSummary {
                matched_count: 5,
                offset_count: 2,
            })
        );

        let items = match &subtitles[0].content {
            Some(Loadable::Ready(items)) => items,
            _ => panic!("normal subtitle list should remain ready"),
        };
        assert_eq!(
            items
                .iter()
                .map(|subtitle| subtitle.id.as_str())
                .collect::<Vec<_>>(),
            vec![
                "1",
                "2",
                "3",
                "4",
                "missing",
                "missing-offset",
                "missing-third",
                "missing-spa",
            ]
        );
        assert_eq!(items[0].url.as_str(), "https://example.com/1.srt");
        assert_eq!(items[0].sub_group, Some(1));
        assert_eq!(items[0].sub_group_offset, None);
        assert_eq!(items[1].sub_group, None);
        assert_eq!(items[1].sub_group_offset, None);
        assert_eq!(items[2].sub_group, Some(0));
        assert_eq!(items[2].sub_group_offset, Some(-30_000));
        assert_eq!(items[3].sub_group, Some(2));
        assert_eq!(items[3].sub_group_offset, None);
        assert_eq!(items[4].url.as_str(), "https://addon.example/missing.srt");
        assert_eq!(items[4].sub_group, Some(0));
        assert_eq!(items[4].sub_group_offset, Some(0));
        assert_eq!(items[5].sub_group, Some(3));
        assert_eq!(items[5].sub_group_offset, Some(500));
        assert_eq!(items[6].sub_group, Some(0));
        assert_eq!(items[6].sub_group_offset, None);
        assert_eq!(items[7].lang, "spa");
        assert_eq!(items[7].sub_group, Some(0));
        assert!(!items.iter().any(|subtitle| subtitle.id == "missing-capped"));
        assert!(!items.iter().any(|subtitle| subtitle.id == "missing-loser"));
    }

    #[test]
    fn supporter_subtitles_clear_removes_state_and_merged_evidence() {
        let (selected, video_params, mut subtitles) = playback();
        let (context, _) = supporter_subtitles_auto_sync_request(
            &premium_profile(true),
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
        )
        .unwrap();
        let mut supporter_subtitles = SupporterSubtitles {
            auto_sync: Some(SupporterSubtitlesAutoSync {
                request_id: 1,
                context,
                result: Loadable::Ready(super::SupporterSubtitlesAutoSyncSummary {
                    matched_count: 1,
                    offset_count: 1,
                }),
            }),
            ..Default::default()
        };
        if let Some(Loadable::Ready(items)) = &mut subtitles[0].content {
            items[0].sub_group = Some(0);
            items[0].sub_group_offset = Some(250);
        }

        let effects = supporter_subtitles_clear(&mut supporter_subtitles, &mut subtitles);

        assert!(effects.has_changed);
        assert!(supporter_subtitles.auto_sync.is_none());
        let items = subtitles[0].content.as_ref().unwrap().ready().unwrap();
        assert!(items
            .iter()
            .all(|subtitle| subtitle.sub_group.is_none() && subtitle.sub_group_offset.is_none()));
    }

    #[test]
    fn supporter_subtitles_auto_sync_fetches_and_reuses_a_supporter_token() {
        let _test_env_guard = TestEnv::reset().expect("test env should lock");
        *FETCH_HANDLER.write().unwrap() = Box::new(pending_fetch);
        let profile = premium_profile(true);
        let mut supporter_subtitles = SupporterSubtitles::default();

        assert_eq!(press(&profile, &mut supporter_subtitles).len(), 1);
        assert_eq!(
            request(0),
            (
                "https://api.strem.io/api/supporterToken".to_owned(),
                json!({
                    "type": "SupporterToken",
                    "authKey": "auth-key",
                    "audience": "subsync",
                })
            )
        );

        assert_eq!(
            token_result(
                &profile,
                &mut supporter_subtitles,
                token_response("token-1")
            )
            .len(),
            1
        );
        let (url, body) = request(1);
        assert_eq!(url, "https://opensubtitles.example/subsync");
        assert_eq!(body["extra"]["supporterToken"], "token-1");
        assert!(body["extra"].get("authKey").is_none());

        let empty = Ok(ResourceResponse::Subtitles { subtitles: vec![] });
        sync_result(&profile, &mut supporter_subtitles, empty.clone());
        supporter_subtitles.token.as_mut().unwrap().2 = TestEnv::now() - Duration::seconds(539);
        assert_eq!(press(&profile, &mut supporter_subtitles).len(), 1);
        let (url, body) = request(2);
        assert_eq!(url, "https://opensubtitles.example/subsync");
        assert_eq!(body["extra"]["supporterToken"], "token-1");

        sync_result(&profile, &mut supporter_subtitles, empty);
        supporter_subtitles.token.as_mut().unwrap().2 = TestEnv::now() - Duration::seconds(540);
        assert_eq!(press(&profile, &mut supporter_subtitles).len(), 1);
        assert_eq!(request(3).0, "https://api.strem.io/api/supporterToken");
        assert_eq!(REQUESTS.read().unwrap().len(), 4);
    }

    #[test]
    fn supporter_subtitles_auto_sync_refetches_the_token_once_when_rejected() {
        let _test_env_guard = TestEnv::reset().expect("test env should lock");
        *FETCH_HANDLER.write().unwrap() = Box::new(pending_fetch);
        let profile = premium_profile(true);
        let mut supporter_subtitles = supporter_subtitles_with_token();

        press(&profile, &mut supporter_subtitles);
        assert_eq!(request(0).1["extra"]["supporterToken"], "supporter-token");

        let refetch = sync_result(&profile, &mut supporter_subtitles, http_status(403));
        assert_eq!(refetch.len(), 1);
        assert!(supporter_subtitles.token.is_none());
        assert!(supporter_subtitles
            .auto_sync
            .as_ref()
            .unwrap()
            .result
            .is_loading());
        assert_eq!(request(1).0, "https://api.strem.io/api/supporterToken");

        token_result(
            &profile,
            &mut supporter_subtitles,
            token_response("token-2"),
        );
        let (url, body) = request(2);
        assert_eq!(url, "https://opensubtitles.example/subsync");
        assert_eq!(body["extra"]["supporterToken"], "token-2");

        let rejected = sync_result(&profile, &mut supporter_subtitles, http_status(401));
        assert!(rejected.is_empty());
        assert!(rejected.has_changed);
        assert_eq!(
            supporter_subtitles.auto_sync.as_ref().unwrap().result.err(),
            http_status(401).err().as_ref()
        );
        assert_eq!(REQUESTS.read().unwrap().len(), 3);
    }

    #[test]
    fn supporter_subtitles_auto_sync_reports_a_failed_token_fetch() {
        let _test_env_guard = TestEnv::reset().expect("test env should lock");
        *FETCH_HANDLER.write().unwrap() = Box::new(pending_fetch);
        let profile = premium_profile(true);
        let mut supporter_subtitles = SupporterSubtitles::default();
        let no_payment = CtxError::from(APIError {
            message: "NO_PAYMENT".to_owned(),
            code: 4,
        });

        press(&profile, &mut supporter_subtitles);
        let effects = token_result(&profile, &mut supporter_subtitles, Err(no_payment.clone()));

        assert!(effects.is_empty());
        assert!(effects.has_changed);
        assert_eq!(
            supporter_subtitles.auto_sync.as_ref().unwrap().result.err(),
            Some(&no_payment)
        );
        assert!(supporter_subtitles.token.is_none());
        assert_eq!(REQUESTS.read().unwrap().len(), 1);
    }

    #[test]
    fn supporter_subtitles_token_is_only_sent_under_the_auth_key_it_was_fetched_with() {
        let _test_env_guard = TestEnv::reset().expect("test env should lock");
        *FETCH_HANDLER.write().unwrap() = Box::new(pending_fetch);
        let mut other_profile = premium_profile(true);
        other_profile.auth.as_mut().unwrap().key = AuthKey("other-auth-key".to_owned());
        let mut player = Player {
            supporter_subtitles: supporter_subtitles_with_token(),
            ..Default::default()
        };

        UpdateWithCtx::<TestEnv>::update(
            &mut player,
            &Msg::Internal(Internal::ProfileChanged),
            &Ctx {
                profile: other_profile.clone(),
                ..Default::default()
            },
        );
        press(&other_profile, &mut player.supporter_subtitles);
        let (url, body) = request(0);
        assert_eq!(url, "https://api.strem.io/api/supporterToken");
        assert_eq!(body["authKey"], "other-auth-key");

        let pending = player.supporter_subtitles.auto_sync.clone().unwrap();
        let previous_account_reply = supporter_subtitles_token_result::<TestEnv>(
            &other_profile,
            &mut player.supporter_subtitles,
            pending.request_id,
            &pending.context,
            &AuthKey("auth-key".to_owned()),
            &token_response("previous-account-token"),
        );
        assert!(previous_account_reply.is_empty());
        assert_eq!(
            player.supporter_subtitles.token.as_ref().unwrap().1.token,
            "supporter-token"
        );
        let other_request_reply = supporter_subtitles_token_result::<TestEnv>(
            &other_profile,
            &mut player.supporter_subtitles,
            pending.request_id + 1,
            &pending.context,
            &AuthKey("other-auth-key".to_owned()),
            &token_response("other-request-token"),
        );
        assert!(other_request_reply.is_empty());
        assert_eq!(
            player.supporter_subtitles.token.as_ref().unwrap().1.token,
            "other-request-token"
        );
        assert_eq!(REQUESTS.read().unwrap().len(), 1);

        token_result(
            &other_profile,
            &mut player.supporter_subtitles,
            token_response("other-account-token"),
        );
        let (url, body) = request(1);
        assert_eq!(url, "https://opensubtitles.example/subsync");
        assert_eq!(body["extra"]["supporterToken"], "other-account-token");
        assert_eq!(
            player.supporter_subtitles.token.as_ref().unwrap().0,
            AuthKey("other-auth-key".to_owned())
        );
    }

    #[test]
    fn supporter_subtitles_token_survives_settings_changes_and_the_next_video() {
        let _test_env_guard = TestEnv::reset().expect("test env should lock");
        *FETCH_HANDLER.write().unwrap() = Box::new(pending_fetch);
        let profile = premium_profile(true);
        let ctx = Ctx {
            profile: profile.clone(),
            ..Default::default()
        };
        let mut player = Player {
            supporter_subtitles: supporter_subtitles_with_token(),
            ..Default::default()
        };
        let (selected, _, _) = playback();

        UpdateWithCtx::<TestEnv>::update(
            &mut player,
            &Msg::Internal(Internal::ProfileChanged),
            &ctx,
        );
        UpdateWithCtx::<TestEnv>::update(
            &mut player,
            &Msg::Action(Action::Load(ActionLoad::Player(Box::new(selected)))),
            &ctx,
        );
        let requests_before_press = REQUESTS.read().unwrap().len();
        press(&profile, &mut player.supporter_subtitles);

        let requests = REQUESTS.read().unwrap();
        assert_eq!(requests.len(), requests_before_press + 1);
        assert!(requests
            .iter()
            .all(|request| !request.url.ends_with("/supporterToken")));
        let body =
            serde_json::from_str::<serde_json::Value>(&requests.last().unwrap().body).unwrap();
        assert_eq!(body["extra"]["supporterToken"], "supporter-token");
    }
}
