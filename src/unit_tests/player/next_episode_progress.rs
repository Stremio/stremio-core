use std::marker::PhantomData;

use chrono::Duration;
use futures::{channel::mpsc::Receiver, future};
use stremio_derive::Model;

use crate::{
    constants::{
        LIBRARY_RECENT_COUNT, LIBRARY_RECENT_STORAGE_KEY, META_RESOURCE_NAME, STREAM_RESOURCE_NAME,
    },
    models::{
        ctx::Ctx,
        player::{Player, Selected},
    },
    runtime::{
        msg::{Action, ActionLoad, ActionPlayer, Internal, Msg},
        Effect, EnvFutureExt, Runtime, RuntimeAction, RuntimeEvent, Update,
    },
    types::{
        addon::{ResourcePath, ResourceRequest, ResourceResponse},
        library::{LibraryBucket, LibraryItem},
        resource::{MetaItem, MetaItemBehaviorHints, MetaItemPreview, SeriesInfo, Video},
    },
    unit_tests::{default_fetch_handler, TestEnv, FETCH_HANDLER, NOW, STORAGE},
};

const SERIES: &str = "tt123456";
const EP1: &str = "tt123456:1:1";
const EP2: &str = "tt123456:1:2";
const EP3: &str = "tt123456:1:3";
const DURATION: u64 = 3_600_000;
const PLAYING: ActionPlayer = ActionPlayer::PausedChanged { paused: false };

#[derive(Model, Default, Clone, Debug)]
#[model(TestEnv)]
struct TestModel {
    ctx: Ctx,
    player: Player,
}

fn time(time: u64) -> ActionPlayer {
    ActionPlayer::TimeChanged {
        time,
        duration: DURATION,
        device: "test".to_owned(),
    }
}

/// A series with 3 episodes. `current` is the saved episode and position, `None` is a series
/// that has never been played. Live items are saved with their own id instead of an episode.
fn new_runtime(
    current: Option<(&str, u64)>,
) -> (
    Runtime<TestEnv, TestModel>,
    Receiver<RuntimeEvent<TestEnv, TestModel>>,
) {
    let meta = MetaItem {
        preview: MetaItemPreview {
            id: SERIES.to_owned(),
            r#type: "series".to_owned(),
            behavior_hints: MetaItemBehaviorHints {
                is_live: matches!(current, Some((SERIES, _))),
                ..Default::default()
            },
            ..Default::default()
        },
        videos: (1..=3)
            .map(|episode| Video {
                id: format!("{SERIES}:1:{episode}"),
                series_info: Some(SeriesInfo { season: 1, episode }),
                ..Default::default()
            })
            .collect(),
    };
    let items = current.map(|(video_id, time_offset)| {
        let mut item = LibraryItem::from((&meta.preview, PhantomData::<TestEnv>));
        (item.removed, item.temp) = (false, false);
        item.state.video_id = Some(video_id.to_owned());
        (item.state.time_offset, item.state.duration) = (time_offset, DURATION);
        item
    });
    *FETCH_HANDLER.write().unwrap() = Box::new(move |req| {
        let res = match req.url.as_str() {
            url if url.ends_with("tt123456.json") => ResourceResponse::Meta { meta: meta.clone() },
            url if url.contains("/stream/") => ResourceResponse::Streams { streams: vec![] },
            _ => return default_fetch_handler(req),
        };
        future::ok(Box::new(res) as _).boxed_env()
    });
    let mut model = TestModel::default();
    model.ctx.library = LibraryBucket::new(None, items.into_iter().collect());
    Runtime::<TestEnv, _>::new(model, vec![], 1000)
}

fn send(runtime: &Runtime<TestEnv, TestModel>, action: Action) {
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action,
        })
    });
}

fn load(runtime: &Runtime<TestEnv, TestModel>, video_id: &str) {
    let request = |resource, id| ResourceRequest {
        base: "https://transport_url/manifest.json".parse().unwrap(),
        path: ResourcePath::without_extra(resource, "series", id),
    };
    send(
        runtime,
        Action::Load(ActionLoad::Player(Box::new(Selected {
            stream: serde_json::from_str(r#"{"url":"https://source_url"}"#).unwrap(),
            stream_request: Some(request(STREAM_RESOURCE_NAME, video_id)),
            meta_request: Some(request(META_RESOURCE_NAME, SERIES)),
            subtitles_path: None,
        }))),
    );
}

fn play(runtime: &Runtime<TestEnv, TestModel>, actions: impl IntoIterator<Item = ActionPlayer>) {
    for action in actions {
        send(runtime, Action::Player(action));
    }
}

fn advance_clock(seconds: i64) {
    *NOW.write().unwrap() += Duration::seconds(seconds);
}

/// What the app would find on the next start if it was closed right now, without an `Unload`.
fn saved_item() -> LibraryItem {
    let storage = STORAGE.read().unwrap();
    let library = storage
        .get(LIBRARY_RECENT_STORAGE_KEY)
        .expect("library should be saved");
    serde_json::from_str::<LibraryBucket>(library)
        .unwrap()
        .items
        .remove(SERIES)
        .expect("series should be saved")
}

fn assert_saved(video_id: &str, time_offset: u64) {
    let item = saved_item();
    assert!(item.is_in_continue_watching(), "dropped from the list");
    assert_eq!(
        (item.state.video_id.as_deref(), item.state.time_offset),
        (Some(video_id), time_offset)
    );
}

#[test]
fn next_episode_stays_in_continue_watching_when_the_app_closes() {
    for (current, next) in [(EP1, EP2), (EP2, EP3)] {
        let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
        let (runtime, _rx) = new_runtime(Some((current, 3_400_000)));
        load(&runtime, current);
        play(&runtime, [PLAYING, time(3_500_000)]);

        play(&runtime, [ActionPlayer::Ended, ActionPlayer::NextVideo]);
        assert_saved(next, 1);

        load(&runtime, next);
        assert_saved(next, 1);

        advance_clock(5);
        play(&runtime, [PLAYING, time(0), time(4_000)]);
        assert_saved(next, 4_000);
    }
}

#[test]
fn next_episode_is_kept_without_loading_it() {
    // the previous episode can report its time once more before the player is closed
    for late_update in [None, Some(time(3_501_000))] {
        let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
        let (runtime, _rx) = new_runtime(Some((EP1, 3_400_000)));
        load(&runtime, EP1);
        play(&runtime, [PLAYING, time(3_500_000)]);
        play(&runtime, [ActionPlayer::Ended, ActionPlayer::NextVideo]);
        play(&runtime, late_update);
        send(&runtime, Action::Unload);
        assert_saved(EP2, 1);
    }
}

#[test]
fn late_update_of_the_previous_episode_does_not_move_it_back() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let (runtime, _rx) = new_runtime(Some((EP1, 600_000)));
    load(&runtime, EP1);
    play(&runtime, [PLAYING, time(700_000)]);
    advance_clock(200);
    play(&runtime, [ActionPlayer::NextVideo, time(701_000)]);
    load(&runtime, EP2);
    assert_saved(EP2, 1);
}

#[test]
fn late_update_of_the_previous_episode_does_not_mark_the_next_one_as_watched() {
    // with and without announcing the next episode first
    for next_video in [Some(ActionPlayer::NextVideo), None] {
        let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
        let (runtime, _rx) = new_runtime(Some((EP1, 3_400_000)));
        load(&runtime, EP1);
        play(&runtime, [PLAYING, time(3_500_000)]);
        play(&runtime, next_video);
        load(&runtime, EP2);

        play(&runtime, [time(3_501_000), time(3_502_000)]);
        let state = saved_item().state;
        assert_eq!(state.video_id.as_deref(), Some(EP2));
        assert_eq!((state.times_watched, state.flagged_watched), (0, 0));
        assert!(state.time_watched <= 1_000, "a jump is not watch time");
    }
}

#[test]
fn seek_of_the_previous_episode_is_not_saved_for_the_next_one() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let (runtime, _rx) = new_runtime(Some((EP1, 600_000)));
    load(&runtime, EP1);
    play(&runtime, [PLAYING, time(700_000), ActionPlayer::NextVideo]);
    let seek = ActionPlayer::Seek {
        time: 2_000_000,
        duration: DURATION,
        device: "test".to_owned(),
    };
    play(
        &runtime,
        [seek, ActionPlayer::PausedChanged { paused: true }],
    );
    load(&runtime, EP2);
    assert_saved(EP2, 1);
}

#[test]
fn finishing_the_last_episode_leaves_continue_watching() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let (runtime, _rx) = new_runtime(Some((EP3, 3_400_000)));
    load(&runtime, EP3);
    play(&runtime, [PLAYING, time(3_500_000), ActionPlayer::Ended]);
    send(&runtime, Action::Unload);
    assert!(!saved_item().is_in_continue_watching());
}

#[test]
fn picking_another_episode_moves_continue_watching_to_it() {
    for picked in [EP1, EP3] {
        let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
        let (runtime, _rx) = new_runtime(Some((EP2, 600_000)));
        load(&runtime, picked);
        assert_saved(picked, 1);
    }
}

#[test]
fn picking_a_program_does_not_move_a_live_item() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let (runtime, _rx) = new_runtime(Some((SERIES, 0)));
    load(&runtime, EP1);
    let library_item = runtime.model().unwrap().player.library_item.clone();
    let state = library_item.expect("should have a library item").state;
    assert_eq!(state.video_id.as_deref(), Some(SERIES));
    assert_eq!(state.time_offset, 0);
}

#[test]
fn first_playback_is_saved_as_soon_as_it_starts() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let (runtime, _rx) = new_runtime(None);
    load(&runtime, EP1);
    play(&runtime, [PLAYING, time(0), time(1_000)]);
    assert_saved(EP1, 1_000);
}

#[test]
fn progress_is_saved_between_library_updates() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let (runtime, _rx) = new_runtime(Some((EP1, 100_000)));
    load(&runtime, EP1);
    play(&runtime, [PLAYING, time(101_000)]);

    advance_clock(20);
    play(&runtime, [time(121_000)]);
    assert_saved(EP1, 121_000);

    // the item is only saved locally, so the next update still has something to push
    let library_item = |runtime: &Runtime<TestEnv, TestModel>| {
        runtime.model().unwrap().ctx.library.items[SERIES].clone()
    };
    assert_eq!(library_item(&runtime).state.time_offset, 101_000);
    assert!(saved_item().mtime > library_item(&runtime).mtime);
    play(&runtime, [ActionPlayer::PausedChanged { paused: true }]);
    assert_eq!(library_item(&runtime).state.time_offset, 121_000);
    assert_saved(EP1, 121_000);
}

#[test]
fn saving_progress_of_a_not_recent_item_updates_the_library() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let (runtime, _rx) = new_runtime(Some((EP1, 100_000)));
    let mut ctx = runtime.model().unwrap().ctx.clone();
    let item = ctx.library.items[SERIES].clone();
    for index in 0..LIBRARY_RECENT_COUNT {
        let mut newer = item.clone();
        newer.id = format!("newer{index}");
        newer.mtime += Duration::seconds(1);
        ctx.library.items.insert(newer.id.clone(), newer);
    }

    // saving it only to the storage would leave it in neither of the storage buckets
    let save = Msg::Internal(Internal::SaveLibraryItemProgress(item));
    let effects = Update::<TestEnv>::update(&mut ctx, &save);
    assert!(effects.into_iter().any(|effect| matches!(
        effect,
        Effect::Msg(msg) if matches!(*msg, Msg::Internal(Internal::UpdateLibraryItem(_)))
    )));
}
