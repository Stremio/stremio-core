use std::marker::PhantomData;

use futures::future;
use stremio_derive::Model;

use crate::{
    constants::{META_RESOURCE_NAME, STREAM_RESOURCE_NAME},
    models::{
        ctx::Ctx,
        player::{Player, Selected},
    },
    runtime::{
        msg::{Action, ActionLoad, ActionPlayer},
        EnvFutureExt, Runtime, RuntimeAction,
    },
    types::{
        addon::{ResourcePath, ResourceRequest, ResourceResponse},
        library::{LibraryBucket, LibraryItem, LibraryItemState},
        resource::{MetaItem, MetaItemPreview, SeriesInfo, Video},
    },
    unit_tests::{default_fetch_handler, TestEnv, FETCH_HANDLER},
};

const SERIES: &str = "tt123456";
const EP1: &str = "tt123456:1:1";
const EP2: &str = "tt123456:1:2";
const DUR: u64 = 3_600_000;
const RESUME: u64 = 3_400_000;
const PAUSED: ActionPlayer = ActionPlayer::PausedChanged { paused: true };
const PLAYING: ActionPlayer = ActionPlayer::PausedChanged { paused: false };

#[derive(Model, Default, Clone, Debug)]
#[model(TestEnv)]
struct TestModel {
    ctx: Ctx,
    player: Player,
}

fn video(episode: u32) -> Video {
    Video {
        id: format!("{SERIES}:1:{episode}"),
        series_info: Some(SeriesInfo { season: 1, episode }),
        ..Default::default()
    }
}

fn time(time: u64, duration: u64) -> ActionPlayer {
    ActionPlayer::TimeChanged {
        time,
        duration,
        device: "test".to_owned(),
    }
}

fn seek(time: u64, duration: u64) -> ActionPlayer {
    ActionPlayer::Seek {
        time,
        duration,
        device: "test".to_owned(),
    }
}

fn assert_session(
    video_id: &str,
    start: u64,
    actions: &[ActionPlayer],
    expected: (bool, &str, u64),
) -> LibraryItemState {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let meta = MetaItem {
        preview: MetaItemPreview {
            id: SERIES.to_owned(),
            r#type: "series".to_owned(),
            ..Default::default()
        },
        videos: vec![video(1), video(2)],
    };
    let mut item = LibraryItem::from((&meta.preview, PhantomData::<TestEnv>));
    (item.removed, item.temp) = (false, false);
    item.state.video_id = Some(video_id.to_owned());
    (item.state.time_offset, item.state.duration) = (start, DUR);
    *FETCH_HANDLER.write().unwrap() = Box::new(move |req| {
        let res = match req.url.as_str() {
            url if url.ends_with("tt123456.json") => ResourceResponse::Meta { meta: meta.clone() },
            url if url.contains("/stream/") => ResourceResponse::Streams { streams: vec![] },
            _ => return default_fetch_handler(req),
        };
        future::ok(Box::new(res) as _).boxed_env()
    });
    let mut model = TestModel::default();
    model.ctx.library = LibraryBucket::new(None, vec![item]);
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(model, vec![], 1000);
    let send = |action| {
        TestEnv::run(|| {
            runtime.dispatch(RuntimeAction {
                field: None,
                action,
            })
        })
    };
    let req = |resource, id| ResourceRequest {
        base: "https://transport_url/manifest.json".parse().unwrap(),
        path: ResourcePath::without_extra(resource, "series", id),
    };
    send(Action::Load(ActionLoad::Player(Box::new(Selected {
        stream: serde_json::from_str(r#"{"url":"https://source_url"}"#).unwrap(),
        stream_request: Some(req(STREAM_RESOURCE_NAME, video_id)),
        meta_request: Some(req(META_RESOURCE_NAME, SERIES)),
        subtitles_path: None,
    }))));
    for action in actions {
        send(Action::Player(action.clone()));
    }
    let progressed = runtime.model().unwrap().player.playback_progressed;
    send(Action::Unload);
    let model = runtime.model().unwrap();
    let state = &model.ctx.library.items[SERIES].state;
    assert_eq!(
        (progressed, state.video_id.as_deref(), state.time_offset),
        (expected.0, Some(expected.1), expected.2)
    );
    state.clone()
}

#[test]
fn unloading_without_playback_progress_preserves_resume() {
    assert_session(EP1, RESUME, &[], (false, EP1, RESUME));
    assert_session(EP1, RESUME, &[time(RESUME, DUR)], (false, EP1, RESUME));
    let overshoot = [PAUSED, time(RESUME + 1_500, DUR)];
    assert_session(EP1, RESUME, &overshoot, (false, EP1, RESUME + 1_500));
    assert_session(EP1, 100_000, &[seek(RESUME, DUR)], (false, EP1, RESUME));
    assert_session(EP1, RESUME, &[ActionPlayer::Ended], (false, EP1, RESUME));
}

#[test]
fn advancing_playback_with_duration_advances_on_unload() {
    assert_session(EP1, RESUME, &[time(RESUME + 1_000, DUR)], (true, EP2, 1));
    let resumed = [
        PAUSED,
        time(RESUME + 1_500, DUR),
        PLAYING,
        time(RESUME + 2_500, DUR),
    ];
    assert_session(EP1, RESUME, &resumed, (true, EP2, 1));
    let final_ep = [PLAYING, time(RESUME + 5_000, DUR)];
    assert_session(EP2, RESUME, &final_ep, (true, EP2, 0));
}

#[test]
fn zero_duration_after_progress_does_not_advance() {
    let zero_dur = [time(RESUME + 1_000, 0)];
    assert_session(EP1, RESUME, &zero_dur, (false, EP1, RESUME + 1_000));
    let actions = [
        PLAYING,
        time(105_000, DUR),
        seek(200_000, 0),
        time(200_000, 0),
    ];
    let state = assert_session(EP1, 100_000, &actions, (true, EP1, 200_000));
    assert_eq!(state.duration, 0);
}

#[test]
fn mark_video_as_watched_advances_without_playback_progress() {
    let actions = [ActionPlayer::MarkVideoAsWatched(video(1), true)];
    let state = assert_session(EP1, RESUME, &actions, (false, EP2, 1));
    let watched = state.watched_bitfield(&[video(1), video(2)]);
    assert!(watched.get_video(EP1) && !watched.get_video(EP2));
}
