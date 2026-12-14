use enclose::enclose;
use futures::FutureExt;

use crate::{
    constants::STREAMS_STORAGE_KEY,
    models::{
        common::{Loadable, ResourceLoadable},
        ctx::{CtxError, CtxStatus},
    },
    runtime::{
        msg::{CtxAuthResponse, Event, Internal, Msg},
        Effect, EffectFuture, Effects, Env, EnvFutureExt,
    },
    types::{
        addon::ResourceRequest,
        profile::UserId,
        resource::Stream,
        streams::{StreamItemState, StreamsBucket, StreamsItem, StreamsItemKey},
    },
};

pub fn update_streams<E: Env + 'static>(
    streams: &mut StreamsBucket,
    status: &CtxStatus,
    msg: &Msg,
) -> Effects {
    match msg {
        Msg::Internal(Internal::Logout(_)) => reset_streams(streams, None),
        Msg::Internal(Internal::ProfileSwitched { auth, .. }) => {
            if streams.uid.as_ref() == Some(&auth.user.id) {
                Effects::none().unchanged()
            } else {
                reset_streams(streams, Some(auth.user.id.to_owned()))
            }
        }
        Msg::Internal(Internal::StreamLoaded {
            stream,
            stream_request: Some(stream_request),
            meta_item:
                ResourceLoadable {
                    request: meta_request,
                    content: Some(meta_content),
                },
            state_saved_before_meta,
        }) if !meta_content.is_loading() => {
            let meta_id = &meta_request.path.id;
            let video_id = &stream_request.path.id;

            let key = StreamsItemKey {
                meta_id: meta_id.to_owned(),
                video_id: video_id.to_owned(),
            };
            let saved_state = state_saved_before_meta
                .then(|| streams.items.remove(&key))
                .flatten()
                .and_then(|item| item.adjusted_state(stream));
            let last_stream_item = match meta_content {
                Loadable::Ready(meta_item) => streams.last_stream_item(video_id, meta_item),
                _ => streams.items.get(&key),
            };
            let last_stream_state = last_stream_item.and_then(|item| item.adjusted_state(stream));

            streams.items.insert(
                key,
                streams_item::<E>(
                    stream,
                    stream_request,
                    meta_request,
                    merge_state(saved_state, last_stream_state),
                ),
            );
            Effects::msg(Msg::Internal(Internal::StreamsChanged(false)))
        }
        Msg::Internal(Internal::StreamStateChanged {
            state,
            stream,
            stream_request,
            meta_item:
                ResourceLoadable {
                    request: meta_request,
                    content,
                },
        }) => {
            let meta_id = &meta_request.path.id;
            let video_id = &stream_request.path.id;

            let key = StreamsItemKey {
                meta_id: meta_id.to_owned(),
                video_id: video_id.to_owned(),
            };
            match streams.items.get_mut(&key) {
                Some(item) if item.stream.is_source_match(stream) => {
                    item.state = Some(state.to_owned());
                }
                item if content.as_ref().is_some_and(Loadable::is_loading) => {
                    let state = merge_state(
                        Some(state.to_owned()),
                        item.and_then(|item| item.adjusted_state(stream)),
                    );
                    streams.items.insert(
                        key,
                        streams_item::<E>(stream, stream_request, meta_request, state),
                    );
                }
                _ => return Effects::none().unchanged(),
            }
            Effects::msg(Msg::Internal(Internal::StreamsChanged(false)))
        }
        Msg::Internal(Internal::StreamsChanged(persisted)) if !persisted => {
            Effects::one(push_streams_to_storage::<E>(streams)).unchanged()
        }
        Msg::Internal(Internal::CtxAuthResult(auth_request, result)) => match (status, result) {
            (CtxStatus::Loading(loading_auth_request), Ok(CtxAuthResponse { auth, .. }))
                if loading_auth_request == auth_request =>
            {
                reset_streams(streams, Some(auth.user.id.to_owned()))
            }
            _ => Effects::none().unchanged(),
        },
        _ => Effects::none().unchanged(),
    }
}

fn streams_item<E: Env>(
    stream: &Stream,
    stream_request: &ResourceRequest,
    meta_request: &ResourceRequest,
    state: Option<StreamItemState>,
) -> StreamsItem {
    StreamsItem {
        stream: stream.to_owned(),
        r#type: meta_request.path.r#type.to_owned(),
        meta_id: meta_request.path.id.to_owned(),
        video_id: stream_request.path.id.to_owned(),
        meta_transport_url: meta_request.base.to_owned(),
        stream_transport_url: stream_request.base.to_owned(),
        state,
        mtime: E::now(),
    }
}

fn merge_state(
    state: Option<StreamItemState>,
    inherited: Option<StreamItemState>,
) -> Option<StreamItemState> {
    match (state, inherited) {
        (Some(state), Some(inherited)) => Some(StreamItemState {
            subtitle_track: state.subtitle_track.or(inherited.subtitle_track),
            subtitles_enabled: state.subtitles_enabled.or(inherited.subtitles_enabled),
            subtitle_delay: state.subtitle_delay.or(inherited.subtitle_delay),
            subtitle_size: state.subtitle_size.or(inherited.subtitle_size),
            subtitle_offset: state.subtitle_offset.or(inherited.subtitle_offset),
            audio_track: state.audio_track.or(inherited.audio_track),
            audio_delay: state.audio_delay.or(inherited.audio_delay),
            playback_speed: state.playback_speed.or(inherited.playback_speed),
            player_type: state.player_type.or(inherited.player_type),
            video_scale: state.video_scale.or(inherited.video_scale),
        }),
        (state, inherited) => state.or(inherited),
    }
}

fn reset_streams(streams: &mut StreamsBucket, uid: Option<UserId>) -> Effects {
    let next_streams = StreamsBucket::new(uid);
    if *streams != next_streams {
        *streams = next_streams;
        Effects::msg(Msg::Internal(Internal::StreamsChanged(false)))
    } else {
        Effects::none().unchanged()
    }
}

fn push_streams_to_storage<E: Env + 'static>(streams: &StreamsBucket) -> Effect {
    EffectFuture::Sequential(
        E::set_storage(STREAMS_STORAGE_KEY, Some(&streams))
            .map(enclose!((streams.uid => uid) move |result| match result {
                Ok(_) => Msg::Event(Event::StreamsPushedToStorage { uid }),
                Err(error) => Msg::Event(Event::Error {
                    error: CtxError::from(error),
                    source: Box::new(Event::StreamsPushedToStorage { uid }),
                })
            }))
            .boxed_env(),
    )
    .into()
}
