use std::{
    any::Any,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, RwLock,
    },
};

use chrono::Duration;
use enclose::enclose;
use futures::future;
use percent_encoding::utf8_percent_encode;
use stremio_derive::Model;
use url::Url;

use crate::{
    constants::{META_RESOURCE_NAME, STREAM_RESOURCE_NAME, URI_COMPONENT_ENCODE_SET},
    deep_links::LibraryItemDeepLinks,
    models::{
        common::Loadable,
        continue_watching_preview::ContinueWatchingPreview,
        ctx::Ctx,
        library_by_type::{LibraryByType, Selected as LibraryByTypeSelected},
        library_with_filters::{
            LibraryRequest, LibraryWithFilters, NotRemovedFilter, Selected as LibrarySelected,
        },
        player::{Player, Selected},
    },
    runtime::{
        msg::{Action, ActionCtx, ActionDownloads, ActionLoad, ActionPlayer, DownloadProgress},
        EnvError, EnvFutureExt, Runtime, RuntimeAction, RuntimeEvent, TryEnvFuture,
    },
    types::{
        addon::{ResourcePath, ResourceRequest},
        api::{APIResult, AuthenticateProfileResponse, LibraryItemModified, SuccessResponse},
        downloads::{
            Download, DownloadAsset, DownloadAssetStatus, DownloadFile, DownloadLocation,
            DownloadOwner, DownloadPackage, DownloadStatus, DownloadsIndex,
        },
        library::{LibraryBucket, LibraryItem, LibraryItemState},
        profile::{Auth, AuthKey, Profile, Settings, User},
        resource::{MetaItem, MetaItemPreview, SeriesInfo, Stream, StreamSource, Video},
        watched_bitfield::WatchedBitField,
        True,
    },
    unit_tests::{default_fetch_handler, Request, TestEnv, EVENTS, FETCH_HANDLER, NOW, REQUESTS},
};

#[derive(Model, Default, Clone, Debug)]
#[model(TestEnv)]
struct TestModel {
    ctx: Ctx,
    player: Player,
    continue_watching_preview: ContinueWatchingPreview,
    library: LibraryWithFilters<NotRemovedFilter>,
    library_by_type: LibraryByType<NotRemovedFilter>,
}

const SERVER_URL: &str = "http://127.0.0.1:11470/";

fn video(episode: u32) -> Video {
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

fn snapshot() -> MetaItem {
    MetaItem {
        preview: MetaItemPreview {
            id: "tt123456".to_owned(),
            r#type: "series".to_owned(),
            name: "Test Series".to_owned(),
            ..Default::default()
        },
        videos: vec![video(1), video(2)],
    }
}

fn request(resource: &str, id: &str) -> ResourceRequest {
    ResourceRequest {
        base: format!("https://{resource}.example/manifest.json")
            .parse()
            .unwrap(),
        path: ResourcePath {
            resource: resource.to_owned(),
            r#type: "series".to_owned(),
            id: id.to_owned(),
            extra: vec![],
        },
    }
}

fn download(episode: u32) -> Download {
    Download {
        id: format!("ep{episode}"),
        provider: "server".into(),
        local_file: Some(DownloadFile {
            relative: format!("ep{episode}/video/ep{episode}.mkv"),
        }),
        status: DownloadStatus::Finished,
        progress: 100.0,
        total: 100,
        downloaded: 100,
        speed: 0,
        error: None,
        file_name: Some(format!("ep{episode}.mkv")),
        created_at: None,
        package: Some(DownloadPackage {
            meta_request: request(META_RESOURCE_NAME, "tt123456"),
            stream_request: request(STREAM_RESOURCE_NAME, &format!("tt123456:1:{episode}")),
            stream: Stream {
                source: StreamSource::Url {
                    url: "https://media.example/video.mkv".parse().unwrap(),
                },
                name: Some("Original".to_owned()),
                description: None,
                thumbnail: None,
                subtitles: vec![],
                behavior_hints: Default::default(),
            },
            meta: snapshot().preview,
            video: Some(video(episode)),
            owner: None,
        }),
        assets: vec![DownloadAsset {
            key: "poster".to_owned(),
            status: DownloadAssetStatus::Finished,
            local_file: None,
            lang: None,
            label: None,
            id: None,
        }],
    }
}

fn downloads(meta_item: Option<MetaItem>) -> DownloadsIndex {
    DownloadsIndex {
        location: Some(DownloadLocation {
            folder_url: Url::parse("file:///offline/").unwrap(),
            server_url: SERVER_URL.parse().unwrap(),
        }),
        items: vec![download(1), download(2)],
        meta_items: meta_item
            .map(|meta_item| ("tt123456".to_owned(), meta_item))
            .into_iter()
            .collect(),
        ..Default::default()
    }
}

fn local_stream(downloads: &DownloadsIndex, episode: u32) -> Stream {
    downloads.local_stream(&download(episode)).unwrap()
}

#[test]
fn native_download_artwork_uses_the_local_file() {
    let mut index = downloads(None);
    let location = DownloadLocation {
        folder_url: Url::parse("file:///offline/My%20Downloads/").unwrap(),
        server_url: Url::parse("http://127.0.0.1:23456/").unwrap(),
    };
    let file = DownloadFile {
        relative: "package/.assets/postér #%2F?.png".to_owned(),
    };
    let suffix = "package/.assets/post%C3%A9r%20%23%252F%3F.png";
    let local = Url::parse(&format!("file:///offline/My%20Downloads/{suffix}")).unwrap();
    assert_eq!(file.file_url(&location), Some(local.clone()));
    assert_eq!(
        file.playback_url(&location).unwrap().as_str(),
        format!("http://127.0.0.1:23456/downloads/{suffix}")
    );
    for relative in ["", "/file", "../outside", "dir/./file", "dir//file"] {
        let invalid = DownloadFile {
            relative: relative.to_owned(),
        };
        assert!(invalid.file_url(&location).is_none());
        assert!(invalid.playback_url(&location).is_none());
    }
    index.location = Some(location);
    let mut item = download(1);
    item.assets[0].local_file = Some(file);
    assert_eq!(index.asset_url(&item, "poster"), Some(local));
}

fn account_watched() -> WatchedBitField {
    WatchedBitField::construct_from_array(
        vec![false, true, true],
        vec![
            "tt123456:1:1".to_owned(),
            "tt123456:1:2".to_owned(),
            "tt123456:1:3".to_owned(),
        ],
    )
}

fn library_item(watched: Option<WatchedBitField>) -> LibraryItem {
    LibraryItem {
        id: "tt123456".to_owned(),
        name: "Test Series".to_owned(),
        r#type: "series".to_owned(),
        poster: None,
        poster_shape: Default::default(),
        removed: false,
        temp: false,
        ctime: None,
        mtime: Default::default(),
        state: LibraryItemState {
            video_id: Some("tt123456:1:1".to_owned()),
            watched: watched.map(Into::into),
            ..Default::default()
        },
        behavior_hints: Default::default(),
    }
}

fn offline_fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
    if request.url.starts_with("https://") {
        return future::err(EnvError::Fetch("offline".to_owned())).boxed_env();
    }
    default_fetch_handler(request)
}

fn runtime(
    downloads: DownloadsIndex,
    library_item: LibraryItem,
) -> (
    Runtime<TestEnv, TestModel>,
    futures::channel::mpsc::Receiver<RuntimeEvent<TestEnv, TestModel>>,
) {
    let mut library = LibraryBucket::default();
    library
        .items
        .insert(library_item.id.to_owned(), library_item);
    Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                library,
                downloads,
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

fn load_episode_1(runtime: &Runtime<TestEnv, TestModel>, stream: Stream) {
    dispatch(
        runtime,
        Action::Load(ActionLoad::Player(Box::new(Selected {
            stream,
            stream_request: Some(request(STREAM_RESOURCE_NAME, "tt123456:1:1")),
            meta_request: Some(request(META_RESOURCE_NAME, "tt123456")),
            subtitles_path: None,
        }))),
    );
}

fn watch_past_threshold(runtime: &Runtime<TestEnv, TestModel>) {
    dispatch(
        runtime,
        Action::Player(ActionPlayer::TimeChanged {
            time: 800,
            duration: 1000,
            device: "test_device".to_owned(),
        }),
    );
}

#[test]
fn failed_meta_request_uses_the_download_snapshot() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(offline_fetch_handler);
    let downloads = downloads(Some(snapshot()));
    let stream = local_stream(&downloads, 1);
    let (runtime, _rx) = runtime(downloads, library_item(None));

    load_episode_1(&runtime, stream);
    watch_past_threshold(&runtime);

    let model = runtime.model().unwrap();
    assert_eq!(
        model
            .player
            .meta_item
            .as_ref()
            .and_then(|meta_item| meta_item.content.as_ref()),
        Some(&Loadable::Ready(snapshot()))
    );
    assert_eq!(
        model.player.series_info,
        Some(SeriesInfo {
            season: 1,
            episode: 1
        })
    );
    let state = &model.ctx.library.items["tt123456"].state;
    assert_eq!(state.flagged_watched, 1);
    assert!(state
        .watched_bitfield(&snapshot().videos)
        .get_video("tt123456:1:1"));
}

#[test]
fn snapshot_arriving_after_a_failed_meta_request_is_used() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(offline_fetch_handler);
    let downloads = DownloadsIndex {
        items: vec![],
        ..downloads(None)
    };
    let stream = local_stream(&downloads, 1);
    let (runtime, _rx) = runtime(downloads, library_item(None));

    load_episode_1(&runtime, stream);
    assert!(matches!(
        runtime
            .model()
            .unwrap()
            .player
            .meta_item
            .as_ref()
            .and_then(|meta_item| meta_item.content.as_ref()),
        Some(Loadable::Err(_))
    ));

    dispatch(
        &runtime,
        Action::Ctx(ActionCtx::Downloads(ActionDownloads::NativeItem {
            download: Box::new(download(1)),
            meta: Some(Box::new(snapshot())),
        })),
    );

    let model = runtime.model().unwrap();
    assert_eq!(
        model
            .player
            .meta_item
            .as_ref()
            .and_then(|meta_item| meta_item.content.as_ref()),
        Some(&Loadable::Ready(snapshot()))
    );
    assert!(model.player.next_video.is_none());
}

#[test]
fn stale_snapshot_does_not_write_the_watched_bitfield() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(offline_fetch_handler);
    let downloads = downloads(Some(snapshot()));
    let stream = local_stream(&downloads, 1);
    let (runtime, _rx) = runtime(downloads, library_item(Some(account_watched())));

    load_episode_1(&runtime, stream);
    watch_past_threshold(&runtime);

    let model = runtime.model().unwrap();
    let state = &model.ctx.library.items["tt123456"].state;
    assert_eq!(state.watched, Some(account_watched().into()));
    assert_eq!(state.flagged_watched, 1);
    assert_eq!(state.times_watched, 1);
    assert_eq!(state.time_watched, 800);
}

#[test]
fn snapshot_dropped_from_downloads_does_not_write_the_watched_bitfield() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(offline_fetch_handler);
    let downloads = downloads(Some(snapshot()));
    let stream = local_stream(&downloads, 1);
    let (runtime, _rx) = runtime(downloads, library_item(Some(account_watched())));

    load_episode_1(&runtime, stream);
    for id in ["ep1", "ep2"] {
        dispatch(
            &runtime,
            Action::Ctx(ActionCtx::Downloads(ActionDownloads::NativeRemove(
                id.to_owned(),
            ))),
        );
    }
    assert!(runtime.model().unwrap().ctx.downloads.meta_items.is_empty());
    dispatch(
        &runtime,
        Action::Player(ActionPlayer::TimeChanged {
            time: 100,
            duration: 1000,
            device: "test_device".to_owned(),
        }),
    );
    *NOW.write().unwrap() += Duration::hours(1);
    watch_past_threshold(&runtime);

    let model = runtime.model().unwrap();
    let state = &model.ctx.library.items["tt123456"].state;
    assert_eq!(state.watched, Some(account_watched().into()));
    assert_eq!(state.flagged_watched, 1);
}

#[test]
fn download_progress_does_not_update_library_models() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(offline_fetch_handler);
    let (runtime, rx) = runtime(DownloadsIndex::default(), library_item(None));
    let runtime = Arc::new(RwLock::new(runtime));
    TestEnv::run_with_runtime(
        rx,
        runtime.clone(),
        enclose!((runtime) move || {
            let runtime = runtime.read().unwrap();
            runtime.dispatch(RuntimeAction {
                field: None,
                action: Action::Load(ActionLoad::LibraryWithFilters(LibrarySelected {
                    request: LibraryRequest {
                        r#type: None,
                        sort: Default::default(),
                        page: Default::default(),
                    },
                })),
            });
            runtime.dispatch(RuntimeAction {
                field: None,
                action: Action::Load(ActionLoad::LibraryByType(LibraryByTypeSelected {
                    sort: Default::default(),
                })),
            });
            let mut running = download(2);
            running.status = DownloadStatus::Running;
            running.local_file = None;
            running.downloaded = 0;
            running.progress = 0.0;
            for action in [
                ActionDownloads::NativeItem {
                    download: Box::new(download(1)),
                    meta: Some(Box::new(snapshot())),
                },
                ActionDownloads::NativeItem {
                    download: Box::new(running),
                    meta: None,
                },
                ActionDownloads::NativeProgress([
                    ("ep1".to_owned(), DownloadProgress { received: 0, total: None }),
                    ("ep2".to_owned(), DownloadProgress { received: 25, total: Some(100) }),
                ].into()),
            ] {
                if matches!(action, ActionDownloads::NativeProgress(_)) {
                    *NOW.write().unwrap() += Duration::milliseconds(500);
                }
                runtime.dispatch(RuntimeAction { field: None, action: Action::Ctx(ActionCtx::Downloads(action)) });
            }
        }),
    );

    let runtime = runtime.read().unwrap();
    let model = runtime.model().unwrap();
    assert_eq!(model.ctx.downloads.items[1].speed, 50);
    assert_eq!(model.ctx.downloads.items[0].progress, 100.0);
    assert_eq!(model.ctx.downloads.items[1].progress, 25.0);
    let events = EVENTS.read().unwrap();
    let updates = |field: TestModelField| {
        events
            .iter()
            .filter(|event| {
                matches!(
                    event.downcast_ref::<RuntimeEvent<TestEnv, TestModel>>(),
                    Some(RuntimeEvent::NewState(fields, _)) if fields.contains(&field)
                )
            })
            .count()
    };
    assert_eq!(
        updates(TestModelField::ContinueWatchingPreview),
        1,
        "only the new finished download updates continue watching"
    );
    assert_eq!(
        updates(TestModelField::Library),
        2,
        "the library updates on load and on the new finished download"
    );
    assert_eq!(
        updates(TestModelField::LibraryByType),
        2,
        "the library by type updates on load and on the new finished download"
    );
}

#[test]
fn download_stream_is_not_recorded_as_last_used() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(offline_fetch_handler);
    let downloads = downloads(Some(snapshot()));
    let mut previous = downloads.clone();
    previous.location.as_mut().unwrap().server_url = "http://127.0.0.1:11471/".parse().unwrap();
    let stream = local_stream(&previous, 1);
    let (runtime, _rx) = runtime(downloads, library_item(None));

    load_episode_1(&runtime, stream);

    assert!(runtime.model().unwrap().ctx.streams.items.is_empty());
}

#[test]
fn next_stream_comes_from_the_finished_download_of_the_next_video() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(offline_fetch_handler);
    let downloads = downloads(Some(snapshot()));
    let stream = local_stream(&downloads, 1);
    let next_stream = local_stream(&downloads, 2);
    let (runtime, _rx) = runtime(downloads, library_item(None));

    load_episode_1(&runtime, stream);

    let model = runtime.model().unwrap();
    assert!(model.player.next_streams.is_none());
    assert_eq!(model.player.next_stream, Some(next_stream.clone()));
    assert_eq!(
        model.player.next_video.as_ref().map(|video| &video.streams),
        Some(&vec![next_stream])
    );
}

#[test]
fn missing_local_episode_hides_next_but_still_advances_continue_watching() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(offline_fetch_handler);
    let mut meta = snapshot();
    meta.videos.push(video(3));
    let downloads = DownloadsIndex {
        items: vec![download(1), download(3)],
        ..downloads(Some(meta))
    };
    let stream = local_stream(&downloads, 1);
    let (runtime, _rx) = runtime(downloads, library_item(None));
    load_episode_1(&runtime, stream);
    {
        let model = runtime.model().unwrap();
        assert!(model.player.next_video.is_none());
        assert!(model.player.next_stream.is_none());
        assert!(model.player.next_streams.is_none());
    }
    assert!(!REQUESTS
        .read()
        .unwrap()
        .iter()
        .any(|request| request.url.starts_with("https://stream.example/")));

    dispatch(
        &runtime,
        Action::Player(ActionPlayer::PausedChanged { paused: false }),
    );
    dispatch(
        &runtime,
        Action::Player(ActionPlayer::TimeChanged {
            time: 95_000,
            duration: 100_000,
            device: "test_device".to_owned(),
        }),
    );
    dispatch(&runtime, Action::Unload);
    let model = runtime.model().unwrap();
    let state = &model.ctx.library.items["tt123456"].state;
    assert_eq!(state.video_id.as_deref(), Some("tt123456:1:2"));
    assert_eq!(state.time_offset, 1);
}

#[test]
fn next_video_follows_the_playing_source_when_switching_the_same_episode() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(offline_fetch_handler);
    let downloads = DownloadsIndex {
        items: vec![download(1)],
        ..downloads(Some(snapshot()))
    };
    let local = local_stream(&downloads, 1);
    let original = downloads.items[0].package.as_ref().unwrap().stream.clone();
    let (runtime, _rx) = runtime(downloads, library_item(None));

    load_episode_1(&runtime, original.clone());
    assert_eq!(runtime.model().unwrap().player.next_video, Some(video(2)));
    load_episode_1(&runtime, local);
    {
        let model = runtime.model().unwrap();
        assert!(model.player.next_video.is_none());
        assert!(model.player.next_streams.is_none());
    }
    load_episode_1(&runtime, original);
    assert_eq!(runtime.model().unwrap().player.next_video, Some(video(2)));
}

#[test]
fn next_stream_follows_the_finished_downloads_during_playback() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(offline_fetch_handler);
    let downloads = DownloadsIndex {
        items: vec![download(1)],
        ..downloads(Some(snapshot()))
    };
    let stream = local_stream(&downloads, 1);
    let next_stream = local_stream(&downloads, 2);
    let (runtime, _rx) = runtime(downloads, library_item(None));

    load_episode_1(&runtime, stream);
    let mut running = download(2);
    running.status = DownloadStatus::Running;
    running.local_file = None;
    let next_streams = [
        ActionDownloads::NativeItem {
            download: Box::new(running),
            meta: None,
        },
        ActionDownloads::NativeItem {
            download: Box::new(download(2)),
            meta: None,
        },
        ActionDownloads::NativeRemove("ep2".to_owned()),
    ]
    .into_iter()
    .map(|action| {
        dispatch(&runtime, Action::Ctx(ActionCtx::Downloads(action)));
        let model = runtime.model().unwrap();
        (
            model.player.next_stream.to_owned(),
            model
                .player
                .next_video
                .as_ref()
                .map(|video| video.streams.clone()),
        )
    })
    .collect::<Vec<_>>();

    assert_eq!(
        next_streams,
        vec![
            (None, None),
            (Some(next_stream.clone()), Some(vec![next_stream])),
            (None, None),
        ],
        "a running download is not used and a removed one is dropped"
    );
}

#[test]
fn continue_watching_player_link_uses_the_finished_download() {
    let downloads = downloads(None);
    let server_url: Url = SERVER_URL.parse().unwrap();
    let mut library_item = library_item(None);
    library_item.state.time_offset = 5000;
    let streams_item = downloads.streams_item(&None, "tt123456", "tt123456:1:1");

    let player = LibraryItemDeepLinks::from((
        &library_item,
        streams_item.as_ref(),
        Some(&server_url),
        &Settings::default(),
    ))
    .player
    .unwrap();

    let encode = |value: &str| utf8_percent_encode(value, URI_COMPONENT_ENCODE_SET).to_string();
    assert_eq!(
        player,
        format!(
            "stremio:///player/{}/{}/{}/series/tt123456/{}?position=5",
            encode(&local_stream(&downloads, 1).encode().unwrap()),
            encode("https://stream.example/manifest.json"),
            encode("https://meta.example/manifest.json"),
            encode("tt123456:1:1"),
        )
    );
    assert_eq!(
        local_stream(&downloads, 1).source,
        StreamSource::Url {
            url: "http://127.0.0.1:11470/downloads/ep1/video/ep1.mkv"
                .parse()
                .unwrap()
        }
    );
}

static API_ONLINE: AtomicBool = AtomicBool::new(false);

fn api_fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
    if !API_ONLINE.load(Ordering::SeqCst) {
        return offline_fetch_handler(request);
    }
    let response: Box<dyn Any + Send> = match request.url.as_str() {
        "https://api.strem.io/api/premiumPrefs/authenticateProfile" => {
            let id = if request.body.contains("profile_b") {
                "profile_b"
            } else {
                "user_a"
            };
            Box::new(APIResult::Ok(AuthenticateProfileResponse {
                auth_key: AuthKey(format!("key_{id}")),
                user: User {
                    id: id.into(),
                    ..Default::default()
                },
            }))
        }
        "https://api.strem.io/api/datastoreMeta" => {
            Box::new(APIResult::Ok(Vec::<LibraryItemModified>::new()))
        }
        "https://api.strem.io/api/datastorePut" => {
            Box::new(APIResult::Ok(SuccessResponse { success: True {} }))
        }
        _ => return offline_fetch_handler(request),
    };
    future::ok(response).boxed_env()
}

fn profile_runtime(
    downloads: DownloadsIndex,
    library_item: Option<LibraryItem>,
) -> (
    Runtime<TestEnv, TestModel>,
    futures::channel::mpsc::Receiver<RuntimeEvent<TestEnv, TestModel>>,
) {
    API_ONLINE.store(false, Ordering::SeqCst);
    *FETCH_HANDLER.write().unwrap() = Box::new(api_fetch_handler);
    let library = LibraryBucket::new(Some("user_a".into()), library_item.into_iter().collect());
    let (continue_watching_preview, _) =
        ContinueWatchingPreview::new(&library, &Default::default());
    Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile: Profile {
                    auth: Some(Auth {
                        key: AuthKey("key_user_a".to_owned()),
                        user: User {
                            id: "user_a".into(),
                            ..Default::default()
                        },
                    }),
                    ..Default::default()
                },
                library,
                downloads,
                ..Default::default()
            },
            continue_watching_preview,
            ..Default::default()
        },
        vec![],
        1000,
    )
}

fn start_episode_1(runtime: &Runtime<TestEnv, TestModel>) {
    dispatch(
        runtime,
        Action::Player(ActionPlayer::TimeChanged {
            time: 0,
            duration: 1000,
            device: "test_device".to_owned(),
        }),
    );
    *NOW.write().unwrap() += Duration::hours(1);
}

fn switch_profile(runtime: &Runtime<TestEnv, TestModel>, profile_id: &str) {
    dispatch(
        runtime,
        Action::Ctx(ActionCtx::SwitchProfile {
            profile_id: Some(profile_id.into()),
            pin: None,
        }),
    );
}

fn pushed_library_items(auth_key: &str) -> Vec<String> {
    let mut ids = REQUESTS
        .read()
        .unwrap()
        .iter()
        .filter(|request| request.url == "https://api.strem.io/api/datastorePut")
        .filter(|request| {
            request
                .body
                .contains(&format!("\"authKey\":\"{auth_key}\""))
        })
        .flat_map(|request| {
            serde_json::from_str::<serde_json::Value>(&request.body).unwrap()["changes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|item| item["_id"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    ids.dedup();
    ids
}

#[test]
fn switching_profile_offline_keeps_the_current_profile() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let downloads = downloads(Some(snapshot()));
    let stream = local_stream(&downloads, 1);
    let (runtime, _rx) = profile_runtime(downloads, None);

    switch_profile(&runtime, "profile_b");
    load_episode_1(&runtime, stream);
    start_episode_1(&runtime);
    watch_past_threshold(&runtime);

    let model = runtime.model().unwrap();
    assert_eq!(model.ctx.profile.uid(), Some("user_a".into()));
    assert_eq!(model.ctx.library.uid, Some("user_a".into()));
    assert_eq!(model.ctx.library.items["tt123456"].state.flagged_watched, 1);
}

#[test]
fn switching_profile_in_the_player_tracks_the_new_profile() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let downloads = downloads(Some(snapshot()));
    let stream = local_stream(&downloads, 1);
    let (runtime, _rx) = profile_runtime(downloads, Some(library_item(Some(account_watched()))));

    load_episode_1(&runtime, stream);
    API_ONLINE.store(true, Ordering::SeqCst);
    switch_profile(&runtime, "profile_b");
    start_episode_1(&runtime);
    watch_past_threshold(&runtime);

    let model = runtime.model().unwrap();
    assert_eq!(model.ctx.library.uid, Some("profile_b".into()));
    let state = &model.ctx.library.items["tt123456"].state;
    assert_eq!(state.flagged_watched, 1);
    assert!(
        state
            .watched_bitfield(&snapshot().videos)
            .get_video("tt123456:1:1"),
        "the new profile has no history the snapshot could blank"
    );
    assert_eq!(pushed_library_items("key_profile_b"), vec!["tt123456"]);
    assert!(pushed_library_items("key_user_a").is_empty());
}

#[test]
fn offline_progress_of_a_profile_is_pushed_with_its_own_key() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let downloads = downloads(Some(snapshot()));
    let stream = local_stream(&downloads, 1);
    let (runtime, _rx) = profile_runtime(downloads, None);

    load_episode_1(&runtime, stream);
    start_episode_1(&runtime);
    watch_past_threshold(&runtime);
    REQUESTS.write().unwrap().clear();
    API_ONLINE.store(true, Ordering::SeqCst);
    dispatch(&runtime, Action::Ctx(ActionCtx::SyncLibraryWithAPI));

    assert_eq!(pushed_library_items("key_user_a"), vec!["tt123456"]);
}

fn owned_download(episode: u32, id: &str, profile_id: &str) -> Download {
    let mut download = download(episode);
    download.id = id.to_owned();
    download.local_file = Some(DownloadFile {
        relative: format!("{id}/video/{id}.mkv"),
    });
    if let Some(package) = &mut download.package {
        package.owner = Some(DownloadOwner {
            profile_id: profile_id.into(),
            account_id: "user_a".into(),
        });
    }
    download
}

#[test]
fn next_stream_comes_only_from_downloads_of_the_loaded_profile() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let downloads = DownloadsIndex {
        items: vec![download(1), owned_download(2, "ep2_a", "user_a")],
        ..downloads(Some(snapshot()))
    };
    let stream = local_stream(&downloads, 1);
    let next_stream = downloads.local_stream(&downloads.items[1]).unwrap();
    let (runtime, _rx) = profile_runtime(downloads, None);

    load_episode_1(&runtime, stream.clone());
    assert_eq!(
        runtime.model().unwrap().player.next_stream,
        Some(next_stream)
    );

    API_ONLINE.store(true, Ordering::SeqCst);
    switch_profile(&runtime, "profile_b");
    API_ONLINE.store(false, Ordering::SeqCst);
    load_episode_1(&runtime, stream);
    assert_eq!(runtime.model().unwrap().player.next_stream, None);
    assert!(runtime.model().unwrap().player.next_video.is_none());
}

#[test]
fn switching_profile_relinks_continue_watching_and_library() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let downloads = DownloadsIndex {
        items: vec![
            owned_download(1, "ep1_a", "user_a"),
            owned_download(1, "ep1_b", "profile_b"),
        ],
        ..downloads(None)
    };
    let mut library_item = library_item(None);
    library_item.state.time_offset = 5000;
    let (runtime, _rx) = profile_runtime(downloads, Some(library_item));
    let downloaded_stream = |runtime: &Runtime<TestEnv, TestModel>| {
        let model = runtime.model().unwrap();
        model
            .ctx
            .downloads
            .streams_item(&model.ctx.profile.uid(), "tt123456", "tt123456:1:1")
            .map(|streams_item| streams_item.stream.source)
    };
    let stream_source = |id: &str| {
        Some(StreamSource::Url {
            url: format!("http://127.0.0.1:11470/downloads/{id}/video/{id}.mkv")
                .parse()
                .unwrap(),
        })
    };

    assert_eq!(downloaded_stream(&runtime), stream_source("ep1_a"));
    assert_eq!(
        runtime
            .model()
            .unwrap()
            .continue_watching_preview
            .items
            .len(),
        1
    );

    API_ONLINE.store(true, Ordering::SeqCst);
    EVENTS.write().unwrap().clear();
    switch_profile(&runtime, "profile_b");

    assert_eq!(downloaded_stream(&runtime), stream_source("ep1_b"));
    let model = runtime.model().unwrap();
    assert!(model.continue_watching_preview.items.is_empty());
    assert!(model.library.catalog.is_empty());
}
