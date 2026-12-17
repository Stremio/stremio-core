use crate::{
    constants::{META_RESOURCE_NAME, STREAM_RESOURCE_NAME},
    models::{
        ctx::Ctx,
        player::{Player, Selected},
    },
    runtime::{
        msg::{Action, ActionLoad, ActionPlayer},
        EnvFutureExt, Runtime, RuntimeAction, TryEnvFuture,
    },
    types::{
        addon::{ResourcePath, ResourceRequest, ResourceResponse},
        library::{LibraryBucket, LibraryItem, LibraryItemState},
        resource::{MetaItem, MetaItemPreview, SeriesInfo, Stream, StreamSource, Video},
    },
    unit_tests::{default_fetch_handler, Request, TestEnv, FETCH_HANDLER},
};
use chrono::{DateTime, Utc};
use futures::future;
use std::any::Any;
use stremio_derive::Model;

#[derive(Model, Default, Clone, Debug)]
#[model(TestEnv)]
struct TestModel {
    ctx: Ctx,
    player: Player,
}

fn create_video(episode: u32) -> Video {
    Video {
        id: format!("tt123456:1:{episode}"),
        title: format!("Episode {episode}"),
        released: None,
        overview: None,
        thumbnail: None,
        streams: vec![],
        series_info: Some(SeriesInfo { season: 1, episode }),
        epg_info: None,
        trailer_streams: vec![],
    }
}

fn create_request(resource: &str, id: &str) -> ResourceRequest {
    ResourceRequest {
        base: "https://transport_url/manifest.json".parse().unwrap(),
        path: ResourcePath {
            resource: resource.to_owned(),
            r#type: "series".to_owned(),
            id: id.to_owned(),
            extra: vec![],
        },
    }
}

fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
    let response = match request.url.as_str() {
        "https://transport_url/meta/series/tt123456.json" => ResourceResponse::Meta {
            meta: MetaItem {
                preview: MetaItemPreview {
                    id: "tt123456".to_owned(),
                    r#type: "series".to_owned(),
                    ..Default::default()
                },
                videos: vec![create_video(1), create_video(2)],
            },
        },
        "https://transport_url/stream/series/tt123456%3A1%3A2.json" => {
            ResourceResponse::Streams { streams: vec![] }
        }
        _ => return default_fetch_handler(request),
    };
    future::ok(Box::new(response) as Box<dyn Any + Send>).boxed_env()
}

fn dispatch(runtime: &Runtime<TestEnv, TestModel>, action: Action) {
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action,
        });
    });
}

fn progress_after_failure(paused: bool) -> (Option<String>, u64) {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);

    let library_item = LibraryItem {
        id: "tt123456".to_owned(),
        name: "Test Series".to_owned(),
        r#type: "series".to_owned(),
        poster: None,
        poster_shape: Default::default(),
        removed: false,
        temp: false,
        ctime: None,
        mtime: DateTime::<Utc>::default(),
        state: LibraryItemState {
            video_id: Some("tt123456:1:1".to_owned()),
            ..Default::default()
        },
        behavior_hints: Default::default(),
    };
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                library: LibraryBucket {
                    uid: None,
                    items: [("tt123456".to_owned(), library_item)].into(),
                },
                ..Default::default()
            },
            player: Player::default(),
        },
        vec![],
        1000,
    );

    let selected = Selected {
        stream: Stream {
            source: StreamSource::Url {
                url: "https://source_url".parse().unwrap(),
            },
            name: None,
            description: None,
            thumbnail: None,
            subtitles: vec![],
            behavior_hints: Default::default(),
        },
        stream_request: Some(create_request(STREAM_RESOURCE_NAME, "tt123456:1:1")),
        meta_request: Some(create_request(META_RESOURCE_NAME, "tt123456")),
        subtitles_path: None,
    };
    for action in [
        Action::Load(ActionLoad::Player(Box::new(selected))),
        Action::Player(ActionPlayer::PausedChanged { paused: false }),
        Action::Player(ActionPlayer::TimeChanged {
            time: 95_000,
            duration: 100_000,
            device: "test_device".to_owned(),
        }),
        Action::Player(ActionPlayer::PlaybackFailed),
        Action::Player(ActionPlayer::PausedChanged { paused }),
        Action::Unload,
    ] {
        dispatch(&runtime, action);
    }

    let model = runtime.model().unwrap();
    let state = &model.ctx.library.items.get("tt123456").unwrap().state;
    (state.video_id.to_owned(), state.time_offset)
}

#[test]
fn unload_in_credits_after_failure_keeps_progress() {
    assert_eq!(
        progress_after_failure(true),
        (Some("tt123456:1:1".to_owned()), 95_000),
    );
}

#[test]
fn unload_in_credits_after_recovered_failure_advances_to_next_video() {
    assert_eq!(
        progress_after_failure(false),
        (Some("tt123456:1:2".to_owned()), 1),
    );
}

#[test]
fn playback_failed_is_not_serialized() {
    let player = Player {
        playback_failed: true,
        ..Default::default()
    };
    let serialized = serde_json::to_value(&player).unwrap();
    assert!(serialized.get("playbackFailed").is_none());
}
