use crate::{
    constants::{META_RESOURCE_NAME, STREAM_RESOURCE_NAME},
    models::{
        ctx::Ctx,
        meta_details::{self, MetaDetails},
        player::{Player, Selected},
    },
    runtime::{
        msg::{Action, ActionLoad, ActionPlayer, Event},
        EnvError, EnvFutureExt, Runtime, RuntimeAction, RuntimeEvent, TryEnvFuture,
    },
    types::{
        addon::{
            Descriptor, Manifest, ManifestResource, ResourcePath, ResourceRequest, ResourceResponse,
        },
        library::{LibraryBucket, LibraryItem},
        profile::Profile,
        resource::{MetaItem, MetaItemPreview, SeriesInfo, Stream, StreamSource, Video},
    },
    unit_tests::{default_fetch_handler, Request, TestEnv, EVENTS, FETCH_HANDLER, REQUESTS},
};
use futures::{channel::mpsc::Receiver, future};
use std::{
    any::Any,
    ops::RangeInclusive,
    sync::{Arc, RwLock},
};
use stremio_derive::Model;

#[derive(Model, Default, Clone, Debug)]
#[model(TestEnv)]
struct TestModel {
    ctx: Ctx,
    player: Player,
    meta_details: MetaDetails,
}

fn create_video(episode: u32) -> Video {
    Video {
        id: format!("tt123456:1:{episode}"),
        title: format!("S1E{episode}"),
        released: None,
        overview: None,
        thumbnail: None,
        streams: vec![],
        series_info: Some(SeriesInfo { season: 1, episode }),
        epg_info: None,
        trailer_streams: vec![],
    }
}

fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
    match request {
        Request { url, .. } if url == "https://transport_url/meta/series/tt123456.json" => {
            future::ok(Box::new(ResourceResponse::Meta {
                meta: MetaItem {
                    preview: MetaItemPreview {
                        id: "tt123456".to_owned(),
                        r#type: "series".to_owned(),
                        ..Default::default()
                    },
                    videos: (1..=102).map(create_video).collect(),
                },
            }) as Box<dyn Any + Send>)
            .boxed_env()
        }
        Request { url, .. } if url.starts_with("https://transport_url/stream/") => future::ok(
            Box::new(ResourceResponse::Streams { streams: vec![] }) as Box<dyn Any + Send>,
        )
        .boxed_env(),
        Request { url, .. } if url.starts_with("https://tracker/") => {
            future::err(EnvError::Fetch("ignored".to_owned())).boxed_env()
        }
        _ => default_fetch_handler(request),
    }
}

fn new_runtime() -> (
    Runtime<TestEnv, TestModel>,
    Receiver<RuntimeEvent<TestEnv, TestModel>>,
) {
    let library_item = LibraryItem {
        id: "tt123456".into(),
        name: "Test Series".into(),
        r#type: "series".into(),
        poster: None,
        poster_shape: Default::default(),
        removed: false,
        temp: false,
        ctime: None,
        mtime: Default::default(),
        state: Default::default(),
        behavior_hints: Default::default(),
    };
    new_runtime_with_library(LibraryBucket {
        uid: None,
        items: vec![("tt123456".into(), library_item)]
            .into_iter()
            .collect(),
    })
}

fn new_runtime_with_library(
    library: LibraryBucket,
) -> (
    Runtime<TestEnv, TestModel>,
    Receiver<RuntimeEvent<TestEnv, TestModel>>,
) {
    let tracker = Descriptor {
        manifest: Manifest {
            resources: vec![
                ManifestResource::Short("player".to_owned()),
                ManifestResource::Short("library".to_owned()),
                ManifestResource::Short(META_RESOURCE_NAME.to_owned()),
            ],
            types: vec!["series".to_owned()],
            id_prefixes: Some(vec!["tt".to_owned()]),
            ..Default::default()
        },
        transport_url: "https://tracker/manifest.json".parse().unwrap(),
        flags: Default::default(),
    };
    Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile: Profile {
                    addons: vec![tracker],
                    ..Default::default()
                },
                library,
                ..Default::default()
            },
            ..Default::default()
        },
        vec![],
        1000,
    )
}

fn dispatch(runtime: &Runtime<TestEnv, TestModel>, action: Action) {
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action,
        })
    });
}

fn load_action() -> Action {
    load_episode_action(1)
}

fn load_episode_action(episode: u32) -> Action {
    let request = |resource: &str, id: &str| ResourceRequest {
        base: "https://transport_url/manifest.json".parse().unwrap(),
        path: ResourcePath::without_extra(resource, "series", id),
    };
    Action::Load(ActionLoad::Player(Box::new(Selected {
        stream: Stream {
            source: StreamSource::Url {
                url: "https://source_url".parse().unwrap(),
            },
            name: None,
            description: None,
            thumbnail: None,
            badges: vec![],
            subtitles: vec![],
            behavior_hints: Default::default(),
        },
        stream_request: Some(request(
            STREAM_RESOURCE_NAME,
            &format!("tt123456:1:{episode}"),
        )),
        meta_request: Some(request(META_RESOURCE_NAME, "tt123456")),
        subtitles_path: None,
    })))
}

fn load(runtime: &Runtime<TestEnv, TestModel>) {
    dispatch(runtime, load_action());
}

fn player_action(runtime: &Runtime<TestEnv, TestModel>, action: ActionPlayer) {
    dispatch(runtime, Action::Player(action));
}

fn time_changed(time: u64) -> Action {
    Action::Player(ActionPlayer::TimeChanged {
        time,
        duration: 3_600_000,
        device: "test".to_owned(),
    })
}

fn seek(time: u64) -> Action {
    Action::Player(ActionPlayer::Seek {
        time,
        duration: 3_600_000,
        device: "test".to_owned(),
    })
}

fn tracker_urls() -> Vec<String> {
    REQUESTS
        .read()
        .unwrap()
        .iter()
        .map(|request| request.url.to_owned())
        .filter(|url| url.starts_with("https://tracker/"))
        .collect()
}

#[test]
fn opening_paused_does_not_send_addon_events_before_playback() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);
    let (runtime, _rx) = new_runtime();

    load(&runtime);
    player_action(&runtime, ActionPlayer::PausedChanged { paused: true });
    player_action(
        &runtime,
        ActionPlayer::Seek {
            time: 30_000,
            duration: 3_600_000,
            device: "test".to_owned(),
        },
    );
    dispatch(&runtime, Action::Unload);
    assert!(tracker_urls().is_empty());

    load(&runtime);
    player_action(&runtime, ActionPlayer::PausedChanged { paused: true });
    player_action(&runtime, ActionPlayer::PausedChanged { paused: false });
    dispatch(&runtime, Action::Unload);

    let urls = tracker_urls();
    assert_eq!(urls.len(), 2);
    assert!(urls[0].contains("/action=start&"));
    assert!(urls[1].contains("/action=stop&"));
}

#[test]
fn playback_sends_start_pause_and_stop() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);
    let (runtime, _rx) = new_runtime();

    load(&runtime);
    player_action(
        &runtime,
        ActionPlayer::TimeChanged {
            time: 600_000,
            duration: 3_600_000,
            device: "test".to_owned(),
        },
    );
    player_action(&runtime, ActionPlayer::PausedChanged { paused: false });
    player_action(
        &runtime,
        ActionPlayer::Seek {
            time: 900_000,
            duration: 3_600_000,
            device: "test".to_owned(),
        },
    );
    player_action(&runtime, ActionPlayer::PausedChanged { paused: true });
    dispatch(&runtime, Action::Unload);

    let url = "https://tracker/player/series/tt123456%3A1%3A1";
    assert_eq!(
        tracker_urls(),
        vec![
            format!("{url}/action=start&currentTime=600000&duration=3600000.json"),
            format!("{url}/action=start&currentTime=900000&duration=3600000.json"),
            format!("{url}/action=pause&currentTime=900000&duration=3600000.json"),
            format!("{url}/action=stop&currentTime=900000&duration=3600000.json"),
        ],
    );
}

#[test]
fn ended_playback_sends_a_single_stop() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);
    let (runtime, _rx) = new_runtime();

    load(&runtime);
    player_action(
        &runtime,
        ActionPlayer::TimeChanged {
            time: 3_590_000,
            duration: 3_600_000,
            device: "test".to_owned(),
        },
    );
    player_action(&runtime, ActionPlayer::PausedChanged { paused: false });
    player_action(&runtime, ActionPlayer::Ended);
    dispatch(&runtime, Action::Unload);

    let url = "https://tracker/player/series/tt123456%3A1%3A1";
    assert_eq!(
        tracker_urls(),
        vec![
            format!("{url}/action=start&currentTime=3590000&duration=3600000.json"),
            format!("{url}/action=stop&currentTime=3590000&duration=3600000.json"),
        ],
        "automatic watched is left to the tracker, no library event is sent"
    );
}

#[test]
fn next_video_reports_the_last_position() {
    // Every addon response reaches the player, no matter which model requested it.
    let addon_response = || {
        Action::Load(ActionLoad::MetaDetails(meta_details::Selected {
            meta_path: ResourcePath::without_extra(META_RESOURCE_NAME, "series", "tt123456"),
            stream_path: None,
            guess_stream: false,
        }))
    };
    let next_video = || Action::Player(ActionPlayer::NextVideo);

    for actions in [
        vec![next_video()],
        vec![addon_response(), next_video()],
        vec![next_video(), addon_response()],
        vec![next_video(), time_changed(0)],
        vec![next_video(), seek(0)],
    ] {
        let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
        *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);
        let (runtime, mut rx) = new_runtime();

        load(&runtime);
        player_action(&runtime, ActionPlayer::PausedChanged { paused: false });
        dispatch(&runtime, time_changed(3_400_000));
        dispatch(&runtime, time_changed(3_500_000));
        for action in actions.clone() {
            dispatch(&runtime, action);
        }
        dispatch(&runtime, load_episode_action(2));
        player_action(&runtime, ActionPlayer::PausedChanged { paused: false });
        dispatch(&runtime, seek(5_000));
        dispatch(&runtime, Action::Unload);

        let stops = tracker_urls()
            .into_iter()
            .filter(|url| url.contains("/action=stop&"))
            .collect::<Vec<_>>();
        let url = "https://tracker/player/series/tt123456%3A1%3A";
        assert_eq!(
            stops,
            vec![
                format!("{url}1/action=stop&currentTime=3500000&duration=3600000.json"),
                format!("{url}2/action=stop&currentTime=5000&duration=3600000.json"),
            ],
            "{actions:?}"
        );
        let trakt_times = std::iter::from_fn(|| rx.try_next().ok().flatten())
            .filter_map(|event| match event {
                RuntimeEvent::CoreEvent(Event::TraktPaused { context }) => context.time,
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(trakt_times, vec![3_500_000, 5_000], "{actions:?}");
    }
}

#[test]
fn next_video_without_a_load_reports_further_playback() {
    for (before_next_video, after_next_video) in [
        (None, seek(600_000)),
        (Some(time_changed(500_000)), time_changed(600_000)),
    ] {
        let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
        *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);
        let (runtime, _rx) = new_runtime();

        load(&runtime);
        player_action(&runtime, ActionPlayer::PausedChanged { paused: false });
        if let Some(action) = before_next_video {
            dispatch(&runtime, action);
        }
        player_action(&runtime, ActionPlayer::NextVideo);
        dispatch(&runtime, after_next_video);
        dispatch(&runtime, Action::Unload);

        assert_eq!(
            tracker_urls().last().unwrap(),
            "https://tracker/player/series/tt123456%3A1%3A1/action=stop&currentTime=600000&duration=3600000.json",
        );
    }
}

#[test]
fn playback_before_meta_is_loaded_sends_start() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);
    let (runtime, _rx) = new_runtime_with_library(LibraryBucket::default());

    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: load_action(),
        });
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Player(ActionPlayer::PausedChanged { paused: false }),
        });
    });
    player_action(
        &runtime,
        ActionPlayer::TimeChanged {
            time: 600_000,
            duration: 3_600_000,
            device: "test".to_owned(),
        },
    );
    player_action(&runtime, ActionPlayer::PausedChanged { paused: true });
    dispatch(&runtime, Action::Unload);

    let url = "https://tracker/player/series/tt123456%3A1%3A1";
    assert_eq!(
        tracker_urls(),
        vec![
            format!("{url}/action=start&currentTime=0&duration=0.json"),
            format!("{url}/action=pause&currentTime=600000&duration=3600000.json"),
            format!("{url}/action=stop&currentTime=600000&duration=3600000.json"),
        ],
    );
}

#[test]
fn rejected_stream_sends_no_playback_events() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);
    let (runtime, rx) = new_runtime();
    let runtime = Arc::new(RwLock::new(runtime));
    let Action::Load(ActionLoad::Player(mut selected)) = load_action() else {
        unreachable!()
    };
    selected.stream.source = StreamSource::Rar {
        urls: vec![],
        file_idx: None,
        file_must_include: vec![],
    };

    TestEnv::run_with_runtime(rx, runtime.clone(), || {
        let runtime = runtime.read().unwrap();
        for action in [
            Action::Load(ActionLoad::Player(selected)),
            Action::Player(ActionPlayer::PausedChanged { paused: false }),
            Action::Player(ActionPlayer::Ended),
            Action::Unload,
        ] {
            runtime.dispatch(RuntimeAction {
                field: None,
                action,
            });
        }
    });

    assert!(tracker_urls().is_empty());
    assert!(!EVENTS.read().unwrap().iter().any(|event| matches!(
        event.downcast_ref::<RuntimeEvent<TestEnv, TestModel>>(),
        Some(RuntimeEvent::CoreEvent(
            Event::PlayerPlaying { .. } | Event::PlayerEnded { .. }
        ))
    )));
}

#[test]
fn mark_season_as_watched_sends_changed_videos_in_batches() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);
    let (runtime, _rx) = new_runtime();

    load(&runtime);
    player_action(
        &runtime,
        ActionPlayer::MarkVideoAsWatched(create_video(1), true),
    );
    player_action(&runtime, ActionPlayer::MarkSeasonAsWatched(1, true));

    let url = "https://tracker/library/series/tt123456/action=watched&videoId=";
    let video_ids = |episodes: RangeInclusive<u32>| {
        episodes
            .map(|episode| format!("tt123456%3A1%3A{episode}"))
            .collect::<Vec<_>>()
            .join("%2C")
    };
    assert_eq!(
        tracker_urls(),
        vec![
            format!("{url}{}.json", video_ids(1..=1)),
            format!("{url}{}.json", video_ids(2..=101)),
            format!("{url}{}.json", video_ids(102..=102)),
        ],
        "the already watched video is not notified again, the rest go in batches of 100"
    );
}
