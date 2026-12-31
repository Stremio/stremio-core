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
    videos_watched_event_paths, Loadable, PlayerEventAction, ResourceAction, ResourceLoadable,
    ResourcesAction,
};
use crate::models::ctx::{Ctx, CtxError};
use crate::runtime::msg::{Action, ActionLoad, ActionPlayer, Event, Internal, Msg};
use crate::runtime::{Effect, EffectFuture, Effects, Env, EnvError, EnvFutureExt, UpdateWithCtx};
use crate::types::addon::{AggrRequest, Descriptor, ExtraExt, ResourcePath, ResourceRequest};
use crate::types::api::{
    fetch_api, APIRequest, APIResult, GetVideoInfoRequest, GetVideoInfoResponse,
    PutVideoInfoRequest, SeekLog, SeekLogRequest, SkipGapsRequest, SkipGapsResponse,
    SuccessResponse,
};
use crate::types::downloads::DownloadsIndex;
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

mod subtitle_alignment;
mod supporter_subtitles;
#[cfg(test)]
pub(crate) use supporter_subtitles::streaming_server_subtitles_vtt_url;
pub use supporter_subtitles::{
    SupporterSubtitles, SupporterSubtitlesAutoSync, SupporterSubtitlesAutoSyncContext,
    SupporterSubtitlesAutoSyncSummary,
};

/// The duration that must have passed in order for a library item to be updated.
pub static PUSH_TO_LIBRARY_EVERY: Lazy<Duration> = Lazy::new(|| Duration::seconds(180));

/// How often the progress is saved to the storage between library updates,
/// so closing the app doesn't lose it.
pub static SAVE_PROGRESS_EVERY: Lazy<Duration> = Lazy::new(|| Duration::seconds(15));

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
    #[serde(skip_serializing)]
    pub stream_state_saved_before_meta: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub intro_outro: Option<IntroOutro>,
    #[serde(skip_serializing)]
    pub watched: Option<WatchedBitField>,
    #[serde(skip_serializing)]
    pub meta_item_from_snapshot: bool,
    #[serde(skip_serializing)]
    pub analytics_context: Option<AnalyticsContext>,
    #[serde(skip_serializing)]
    pub load_time: Option<DateTime<Utc>>,
    #[serde(skip_serializing)]
    #[derivative(Default(value = "Utc.timestamp_opt(0, 0).unwrap()"))]
    pub push_library_item_time: DateTime<Utc>,
    #[serde(skip_serializing)]
    pub save_progress_time: DateTime<Utc>,
    #[serde(skip_serializing)]
    pub loaded: bool,
    /// Whether the player has reported unpaused playback for this load.
    #[serde(skip_serializing)]
    pub playback_started: bool,
    #[serde(skip_serializing)]
    pub playback_progressed: bool,
    #[serde(skip_serializing)]
    pub playback_failed: bool,
    #[serde(skip_serializing)]
    pub ended: bool,
    /// Set by NextVideo, which moves the library item to the next video
    /// while the previous one is still selected
    #[serde(skip_serializing)]
    pub switching_to_next_video: bool,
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

impl<E: Env + 'static> UpdateWithCtx<E> for Player {
    fn update(&mut self, msg: &Msg, ctx: &Ctx) -> Effects {
        let effects = match msg {
            Msg::Action(Action::Load(ActionLoad::Player(selected))) => {
                let seek_history_effects = seek_update::<E>(
                    self.selected.as_ref(),
                    self.video_params.as_ref(),
                    self.series_info.as_ref(),
                    self.library_item.as_ref(),
                    &mut self.seek_history,
                    None,
                    &ctx.profile,
                );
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
                        self.playback_progressed,
                        self.playback_failed,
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
                if meta_item_effects.has_changed {
                    self.meta_item_from_snapshot = false;
                }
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
                let next_video_effects = next_video_update::<E>(self, ctx);
                // Make sure to update the steams and in term the StreamsBucket
                // once the player loads the newly selected item
                let update_streams_effects = match (&self.selected, &self.meta_item) {
                    (Some(selected), Some(meta_item))
                        if !DownloadsIndex::is_local_stream(&selected.stream) =>
                    {
                        Effects::msg(Msg::Internal(Internal::StreamLoaded {
                            stream: selected.stream.to_owned(),
                            stream_request: selected.stream_request.to_owned(),
                            meta_item: meta_item.to_owned(),
                            state_saved_before_meta: false,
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
                        &self.selected,
                        self.stream.as_ref().is_some_and(Loadable::is_ready),
                    )
                };

                let watched_effects = watched_update(
                    &mut self.watched,
                    &self.meta_item,
                    &self.library_item,
                    self.meta_item_from_snapshot,
                );

                let skip_gaps_effects = eq_update(&mut self.skip_gaps, None);
                let auto_sync_effects = self.clear_auto_sync();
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
                self.stream_state_saved_before_meta = false;
                self.playback_started = false;
                self.playback_progressed = false;
                self.playback_failed = false;
                self.ended = false;
                self.switching_to_next_video = false;
                self.paused = None;
                self.marked_video_as_watched = false;
                if !same_video {
                    self.marked_season_as_watched = None;
                }
                trakt_event_effects
                    .join(stop_event_effects)
                    .join(seek_history_effects)
                    .join(item_state_update_effects)
                    .join(selected_effects)
                    .join(meta_item_effects)
                    .join(stream_state_effects)
                    .join(video_params_effects)
                    .join(stream_effects)
                    .join(subtitles_effects)
                    .join(next_video_effects)
                    .join(update_streams_effects)
                    .join(series_info_effects)
                    .join(library_item_effects)
                    .join(library_item_state_effects)
                    .join(watched_effects)
                    .join(skip_gaps_effects)
                    .join(auto_sync_effects)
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
                    self.playback_progressed,
                    self.playback_failed,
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
                let auto_sync_effects = self.clear_auto_sync();
                self.analytics_context = None;
                self.load_time = None;
                self.loaded = false;
                self.playback_started = false;
                self.playback_progressed = false;
                self.ended = false;
                self.switching_to_next_video = false;
                self.playback_failed = false;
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
                    .join(auto_sync_effects)
                    .join(ended_effects)
            }
            Msg::Action(Action::Player(ActionPlayer::VideoParamsChanged { video_params })) => {
                let keep_auto_sync = self.auto_sync_matched_video(video_params.as_ref());
                let video_params_effects =
                    eq_update(&mut self.video_params, video_params.to_owned());
                let rerun_auto_sync = video_params_effects.has_changed && !keep_auto_sync;

                let auto_sync_defer_effects = if rerun_auto_sync {
                    self.defer_auto_sync()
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
                let auto_sync_resume_effects = if rerun_auto_sync {
                    self.resume_auto_sync::<E>(&ctx.profile)
                } else {
                    Effects::none().unchanged()
                };

                video_params_effects
                    .join(subtitles_effects)
                    .join(skip_gaps_effects)
                    .join(auto_sync_defer_effects)
                    .join(auto_sync_resume_effects)
            }
            Msg::Action(Action::Player(ActionPlayer::SupporterSubtitlesAutoSync(args))) => {
                self.auto_sync::<E>(&ctx.profile, args.as_ref())
            }
            Msg::Action(Action::Player(ActionPlayer::StreamStateChanged { state })) => {
                match (&self.selected, &self.meta_item) {
                    (
                        Some(Selected {
                            stream,
                            stream_request: Some(stream_request),
                            ..
                        }),
                        Some(meta_item),
                    ) => {
                        self.stream_state_saved_before_meta |= self.stream_state.is_none()
                            && meta_item.content.as_ref().is_some_and(Loadable::is_loading);
                        Effects::msg(Msg::Internal(Internal::StreamStateChanged {
                            state: state.to_owned(),
                            stream: stream.to_owned(),
                            stream_request: stream_request.to_owned(),
                            meta_item: meta_item.to_owned(),
                        }))
                        .unchanged()
                    }
                    _ => Effects::none().unchanged(),
                }
            }
            Msg::Action(Action::Player(
                ActionPlayer::Seek { .. }
                | ActionPlayer::TimeChanged { .. }
                | ActionPlayer::PausedChanged { .. }
                | ActionPlayer::Ended,
            )) if matches!(self.stream, Some(Loadable::Err(_))) => Effects::none().unchanged(),
            // the library item is already moved to the next video,
            // while these are still for the previous one
            Msg::Action(Action::Player(
                ActionPlayer::Seek { .. } | ActionPlayer::TimeChanged { .. },
            )) if self.switching_to_next_video => Effects::none().unchanged(),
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

                    let push_to_library_effects = push_to_library::<E>(
                        &mut self.push_library_item_time,
                        &mut self.save_progress_time,
                        library_item,
                    );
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
                    let video_id = if library_item.is_live() {
                        library_item.id.as_str()
                    } else {
                        video_id.as_str()
                    };
                    // if we've selected a new video (like the next episode)
                    library_item.state.last_watched = Some(E::now());
                    if library_item.state.video_id.as_deref() != Some(video_id) {
                        library_item.state.video_id = Some(video_id.to_owned());
                        library_item.state.overall_time_watched = library_item
                            .state
                            .overall_time_watched
                            .saturating_add(library_item.state.time_watched);
                        library_item.state.time_watched = 0;
                        library_item.state.flagged_watched = 0;
                    // the first position after `advance_to_video` can still be
                    // of the previous video, so it doesn't count as time watched
                    } else if library_item.state.time_offset != 1 {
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
                    let had_progressed = self.playback_progressed;
                    if time > &library_item.state.time_offset {
                        self.playback_progressed |= *duration > 0 && self.paused != Some(true);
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
                        analytics_context
                            .device_type
                            .get_or_insert_with(String::new)
                            .clone_from(device);
                        analytics_context
                            .device_name
                            .get_or_insert_with(String::new)
                            .clone_from(device);
                        analytics_context.player_duration = Some(duration.to_owned());
                    };

                    // don't wait for the next update to save that this video was started
                    if self.playback_progressed && !had_progressed {
                        self.push_library_item_time = DateTime::default();
                    }
                    let push_to_library_effects = push_to_library::<E>(
                        &mut self.push_library_item_time,
                        &mut self.save_progress_time,
                        library_item,
                    );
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
                    self.playback_failed = false;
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
                        .map(|library_item| library_item.state.time_offset)
                        .filter(|_| !self.ended),
                    &ctx.profile,
                );

                // Move the library item to the next video as we switch to it
                let library_item_effects = self
                    .library_item
                    .as_mut()
                    .map(|library_item| {
                        // instantly update the library item, the app can be closed
                        // before the next video is loaded.
                        match &self.next_video {
                            Some(next_video) => {
                                self.switching_to_next_video = true;
                                library_item.advance_to_video(&next_video.id);
                            }
                            None => library_item.state.time_offset = 0,
                        }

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
            Msg::Action(Action::Player(ActionPlayer::PlaybackFailed))
                if self.selected.is_some() =>
            {
                self.playback_failed = true;
                Effects::none().unchanged()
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
                    &self.selected,
                    self.stream.as_ref().is_some_and(Loadable::is_ready)
                        && !self.switching_to_next_video,
                );

                let watched_effects = watched_update(
                    &mut self.watched,
                    &self.meta_item,
                    &self.library_item,
                    self.meta_item_from_snapshot,
                );

                library_item_effects
                    .join(library_item_state_effects)
                    .join(watched_effects)
            }
            Msg::Internal(Internal::DownloadsChanged(finished_changed)) => {
                let meta_item_effects = meta_item_fallback(
                    &mut self.meta_item,
                    &mut self.meta_item_from_snapshot,
                    &ctx.downloads,
                );
                if meta_item_effects.has_changed {
                    let next_video_effects = next_video_update::<E>(self, ctx);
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
                        &self.selected,
                        self.stream.as_ref().is_some_and(Loadable::is_ready)
                            && !self.switching_to_next_video,
                    );
                    let watched_effects = watched_update(
                        &mut self.watched,
                        &self.meta_item,
                        &self.library_item,
                        self.meta_item_from_snapshot,
                    );
                    meta_item_effects
                        .join(next_video_effects)
                        .join(series_info_effects)
                        .join(library_item_effects)
                        .join(library_item_state_effects)
                        .join(watched_effects)
                } else if *finished_changed {
                    meta_item_effects.join(next_video_update::<E>(self, ctx))
                } else {
                    meta_item_effects
                }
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
                }
                .join(meta_item_fallback(
                    &mut self.meta_item,
                    &mut self.meta_item_from_snapshot,
                    &ctx.downloads,
                ));

                let update_streams_effects = match (&self.selected, &self.meta_item) {
                    (Some(selected), Some(meta_item))
                        if request.path.resource == META_RESOURCE_NAME
                            && !DownloadsIndex::is_local_stream(&selected.stream) =>
                    {
                        Effects::msg(Msg::Internal(Internal::StreamLoaded {
                            stream: selected.stream.to_owned(),
                            stream_request: selected.stream_request.to_owned(),
                            meta_item: meta_item.to_owned(),
                            state_saved_before_meta: self.stream_state_saved_before_meta,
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

                let auto_sync_effects = if request.path.resource == SUBTITLES_RESOURCE_NAME {
                    self.resume_auto_sync::<E>(&ctx.profile)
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

                let next_video_effects =
                    if meta_item_effects.has_changed || next_streams_effects.has_changed {
                        next_streams_effects.join(next_video_update::<E>(self, ctx))
                    } else {
                        next_streams_effects
                    };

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
                    &self.selected,
                    self.stream.as_ref().is_some_and(Loadable::is_ready)
                        && !self.switching_to_next_video,
                );

                let watched_effects = watched_update(
                    &mut self.watched,
                    &self.meta_item,
                    &self.library_item,
                    self.meta_item_from_snapshot,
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
                    .join(auto_sync_effects)
                    .join(next_video_effects)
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
            )) => self.auto_sync_result::<E>(&ctx.profile, *request_id, context, result),
            Msg::Internal(Internal::SupporterSubtitlesTokenResult(
                request_id,
                context,
                auth_key,
                result,
            )) => self.auto_sync_token_result::<E>(
                &ctx.profile,
                *request_id,
                context,
                auth_key,
                result,
            ),
            Msg::Internal(Internal::SupporterSubtitlesLocalFetchResult(request_id, result)) => {
                self.auto_sync_local_fetch_result::<E>(&ctx.profile, *request_id, result)
            }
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
                let subtitles_effects = subtitles_update::<E>(
                    &mut self.subtitles,
                    &self.selected,
                    &self.video_params,
                    self.stream.as_ref(),
                    &ctx.profile.addons,
                );
                let auto_sync_effects = if subtitles_effects.has_changed {
                    self.clear_auto_sync()
                } else {
                    Effects::none().unchanged()
                };
                subtitles_effects.join(auto_sync_effects)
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
/// In between, the progress is only saved locally every [`SAVE_PROGRESS_EVERY`].
fn push_to_library<E: Env + 'static>(
    push_library_item_time: &mut DateTime<Utc>,
    save_progress_time: &mut DateTime<Utc>,
    library_item: &mut LibraryItem,
) -> Effects {
    let now = E::now();
    if now - *push_library_item_time >= *PUSH_TO_LIBRARY_EVERY {
        *push_library_item_time = now;
        *save_progress_time = now;

        Effects::msg(Msg::Internal(Internal::UpdateLibraryItem(
            library_item.to_owned(),
        )))
        .unchanged()
    } else if now - *save_progress_time >= *SAVE_PROGRESS_EVERY {
        *save_progress_time = now;

        Effects::msg(Msg::Internal(Internal::SaveLibraryItemProgress(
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
    playback_progressed: bool,
    playback_failed: bool,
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
                || (playback_progressed
                    && !playback_failed
                    && library_item.state.duration > 0
                    && library_item.state.time_offset as f64
                        > library_item.state.duration as f64 * CREDITS_THRESHOLD_COEF) =>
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

fn next_video_update<E: Env + 'static>(player: &mut Player, ctx: &Ctx) -> Effects {
    let upcoming = match (&player.selected, &player.meta_item) {
        (
            Some(Selected {
                stream_request: Some(request),
                meta_request,
                stream,
                ..
            }),
            Some(ResourceLoadable {
                content: Some(Loadable::Ready(meta_item)),
                ..
            }),
        ) => meta_item
            .next_video(&request.path.id, &E::now())
            .map(|video| (video, request, meta_request.as_ref(), stream)),
        _ => None,
    };
    let Some((video, request, meta_request, current_stream)) = upcoming else {
        return eq_update(&mut player.next_streams, None)
            .join(eq_update(&mut player.next_stream, None))
            .join(eq_update(&mut player.next_video, None));
    };

    let mut request = request.clone();
    request.path.id.clone_from(&video.id);
    let next_streams = player.next_streams.get_or_insert_with(|| ResourceLoadable {
        request: request.clone(),
        content: None,
    });
    let next_streams_effects = resource_update_with_vector_content::<E, _>(
        next_streams,
        ResourceAction::ResourceRequested { request: &request },
    );
    let downloaded_stream = meta_request
        .and_then(|meta_request| {
            ctx.downloads.streams_item(
                &ctx.profile.settings.streaming_server_url,
                &ctx.profile.uid(),
                &meta_request.path.id,
                &video.id,
            )
        })
        .map(|streams_item| streams_item.stream);
    let next_stream = downloaded_stream.or_else(|| match &next_streams.content {
        Some(Loadable::Ready(streams)) => streams
            .iter()
            .find(|stream| stream.is_binge_match(current_stream))
            .cloned(),
        _ => None,
    });
    let mut video = video.clone();
    if let Some(stream) = &next_stream {
        video.streams = vec![stream.clone()];
    }

    next_streams_effects
        .join(eq_update(&mut player.next_stream, next_stream))
        .join(eq_update(&mut player.next_video, Some(video)))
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
    meta_item_from_snapshot: bool,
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
        .filter(|(meta_item, library_item)| {
            !meta_item_from_snapshot
                || library_item.state.watched.as_ref().is_none_or(|watched| {
                    meta_item
                        .videos
                        .iter()
                        .any(|video| video.id == watched.anchor_video())
                })
        })
        .map(|(meta_item, library_item)| library_item.state.watched_bitfield(&meta_item.videos));
    eq_update(watched, next_watched)
}

fn meta_item_fallback(
    meta_item: &mut Option<ResourceLoadable<MetaItem>>,
    meta_item_from_snapshot: &mut bool,
    downloads: &DownloadsIndex,
) -> Effects {
    let snapshot = meta_item
        .as_ref()
        .filter(|meta_item| matches!(meta_item.content, Some(Loadable::Err(_))))
        .and_then(|meta_item| downloads.meta_item(&meta_item.request.path.id));
    match (meta_item, snapshot) {
        (Some(meta_item), Some(snapshot)) => {
            meta_item.content = Some(Loadable::Ready(snapshot.to_owned()));
            *meta_item_from_snapshot = true;
            Effects::none()
        }
        _ => Effects::none().unchanged(),
    }
}

/// Moves the library item to the selected video when a different one is saved.
fn library_item_state_update(
    library_item: &mut Option<LibraryItem>,
    selected: &Option<Selected>,
    can_update: bool,
) -> Effects {
    if !can_update {
        return Effects::none().unchanged();
    }

    match (library_item, selected) {
        // live items are always saved with their own id, see TimeChanged
        (Some(library_item), Some(_)) if library_item.is_live() => Effects::none().unchanged(),
        (Some(library_item), Some(selected)) => {
            match (&selected.stream_request, &library_item.state.video_id) {
                (Some(stream_request), Some(state_video_id))
                    if stream_request.path.id != *state_video_id =>
                {
                    library_item.advance_to_video(&stream_request.path.id);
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
                        resource: subtitles_path.resource.clone(),
                        r#type: subtitles_path.r#type.clone(),
                        id: subtitles_path.id.clone(),
                        extra: subtitles_path
                            .extra
                            .clone()
                            .extend_one(&VIDEO_HASH_EXTRA_PROP, video_hash)
                            .extend_one(
                                &VIDEO_SIZE_EXTRA_PROP,
                                video_size.map(|size| size.to_string()),
                            )
                            .extend_one(&VIDEO_FILENAME_EXTRA_PROP, video_filename),
                    }),
                    addons,
                ),
            )
        }
        _ => eq_update(subtitles, vec![]),
    }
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
                .filter(|premium_expire| premium_expire > &E::now());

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
    let active_premium_auth_key = profile.auth.as_ref().and_then(|auth| {
        auth.user
            .premium_expire
            .filter(|premium_expire| premium_expire > &E::now())
            .map(|_| &auth.key)
    });

    let skip_gaps_request_effects = match (
        active_premium_auth_key,
        selected,
        video_params,
        series_info,
        library_item,
    ) {
        (
            Some(auth_key),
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
                    let os_hash = video_params.hash.as_deref().unwrap_or_default();
                    let stream_name_hash = file_name_hash(video_params).unwrap_or_default();

                    let is_same_request = matches!(
                        skip_gaps,
                        Some((SkipGapsRequest {
                            auth_key: request_auth_key,
                            os_hash: request_os_hash,
                            item_id: request_item_id,
                            series_info: request_series_info,
                            stream_name_hash: request_stream_name_hash,
                            duration: request_duration,
                        }, _)) if request_auth_key == auth_key
                            && request_os_hash == os_hash
                            && *request_item_id == library_item.id
                            && request_series_info == series_info
                            && *request_stream_name_hash == stream_name_hash
                            && *request_duration == duration
                    );
                    if is_same_request {
                        return Effects::none().unchanged();
                    }

                    let skip_gaps_request = SkipGapsRequest {
                        auth_key: auth_key.clone(),
                        os_hash: os_hash.to_owned(),
                        item_id: library_item.id.clone(),
                        series_info: series_info.clone(),
                        stream_name_hash,
                        duration,
                    };
                    let skip_gaps_request_effects = get_skip_gaps::<E>(skip_gaps_request.clone());
                    let skip_gaps_effects =
                        eq_update(skip_gaps, Some((skip_gaps_request, Loadable::Loading)));

                    Effects::one(skip_gaps_request_effects)
                        .unchanged()
                        .join(skip_gaps_effects)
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
