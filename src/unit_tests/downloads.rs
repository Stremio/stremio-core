use std::{
    any::Any,
    sync::{Arc, RwLock},
};

use enclose::enclose;
use futures::future;
use itertools::Itertools;
use serde_json::{json, Value};
use stremio_derive::Model;

use crate::{
    constants::SUBTITLES_RESOURCE_NAME,
    models::{
        common::Loadable,
        ctx::{Ctx, CtxError},
        downloads::Downloads,
    },
    runtime::{
        msg::{Action, ActionCtx, ActionDownloads, ActionStreamingServer, Event},
        EnvError, EnvFutureExt, Runtime, RuntimeAction, RuntimeEvent, TryEnvFuture,
    },
    types::{
        addon::{Descriptor, Manifest, ManifestResource, ResourceRequest, ResourceResponse},
        api::{
            APIResult, AuthRequest, AuthResponse, AuthenticateProfileResponse, LibraryItemModified,
            LibraryItemsResponse, SuccessResponse,
        },
        downloads::{Download, DownloadStatus, DownloadsResponse},
        library::{LibraryBucket, LibraryItem, LibraryItemState},
        profile::{Auth, AuthKey, Profile, User, UserFeatures},
        resource::{MetaItem, Stream, StreamSource},
        watched_bitfield::WatchedBitField,
        True,
    },
    unit_tests::{default_fetch_handler, Request, TestEnv, EVENTS, FETCH_HANDLER, REQUESTS},
};

#[derive(Model, Default, Clone, Debug)]
#[model(TestEnv)]
struct TestModel {
    ctx: Ctx,
    downloads: Downloads,
}

const GET_ALL_URL: &str = "http://127.0.0.1:11470/ipc/downloader/getAll";

fn package(meta_id: &str, r#type: &str, video: Option<Value>) -> Value {
    let video_id = video
        .as_ref()
        .map(|video| video["id"].clone())
        .unwrap_or_else(|| json!(meta_id));
    json!({
        "metaRequest": { "base": "https://meta.example/manifest.json", "path": { "resource": "meta", "type": r#type, "id": meta_id, "extra": [] } },
        "streamRequest": { "base": "https://streams.example/manifest.json", "path": { "resource": "stream", "type": r#type, "id": video_id, "extra": [] } },
        "stream": { "url": "https://media.example/video.mkv" },
        "meta": { "id": meta_id, "type": r#type, "name": meta_id },
        "video": video,
    })
}

fn episode(episode: u32) -> Value {
    json!({ "id": format!("tt2:1:{episode}"), "title": format!("Episode {episode}"), "season": 1, "episode": episode })
}

fn series_meta_item() -> MetaItem {
    serde_json::from_value(json!({
        "id": "tt2",
        "type": "series",
        "name": "Series",
        "poster": "data:image/png;base64,iVBORw0KGgo=",
        "videos": [
            { "id": "tt2:1:1", "title": "Episode 1", "season": 1, "episode": 1, "streams": [{ "url": "https://media.example/1.mkv" }] },
            { "id": "tt2:1:2", "title": "Episode 2", "season": 1, "episode": 2, "thumbnail": "https://images.example/2.jpg" }
        ]
    }))
    .unwrap()
}

fn records() -> DownloadsResponse {
    serde_json::from_value(json!([
        {
            "id": "ep1", "status": "paused", "total": 100, "downloaded": 10, "progress": 10, "speed": 0, "fileName": "ep1.mkv",
            "createdAt": 1000, "package": package("tt2", "series", Some(episode(1))),
            "assets": [{ "key": "meta", "status": "finished" }]
        },
        {
            "id": "movie", "status": "finished", "total": 300, "downloaded": 300, "progress": 100, "speed": 0, "fileName": "movie.mkv",
            "createdAt": 3000, "package": package("tt1", "movie", None), "unknown": { "field": true },
            "assets": [{ "key": "poster", "status": "finished", "url": "https://images.example/poster.jpg" }, { "key": "subtitles-0", "status": "unknown" }]
        },
        {
            "id": "ep2", "status": "running", "total": 200, "downloaded": 100, "progress": 50, "speed": 5, "fileName": "ep2.mkv",
            "createdAt": 2000, "package": package("tt2", "series", Some(episode(2))),
            "assets": [{ "key": "meta", "status": "finished" }]
        },
        { "id": "legacy", "status": "finished", "total": null, "downloaded": 1, "progress": 100, "speed": 0, "fileName": "legacy.mkv" },
        { "id": "malformed", "status": "running", "total": 1, "downloaded": null, "progress": 0, "speed": 0 },
        { "id": "broken", "status": "unexpected", "total": 1, "downloaded": 0, "progress": 0, "speed": 0, "fileName": null, "package": "not a package" }
    ]))
    .unwrap()
}

fn library_item(id: &str, r#type: &str, state: LibraryItemState) -> LibraryItem {
    LibraryItem {
        id: id.to_owned(),
        name: id.to_owned(),
        r#type: r#type.to_owned(),
        poster: None,
        poster_shape: Default::default(),
        removed: false,
        temp: false,
        ctime: None,
        mtime: Default::default(),
        state,
        behavior_hints: Default::default(),
    }
}

fn dispatch(runtime: &Runtime<TestEnv, TestModel>, action: Action) {
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action,
        })
    });
}

fn requested_urls() -> Vec<String> {
    REQUESTS
        .read()
        .unwrap()
        .iter()
        .map(|request| request.url.to_owned())
        .collect()
}

#[test]
fn downloads_list_is_normalized_grouped_and_joined_with_library() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        match request.url.as_str() {
            GET_ALL_URL => future::ok(Box::new(records()) as Box<dyn Any + Send>).boxed_env(),
            "http://127.0.0.1:11470/ipc/downloader/asset?id=ep2&key=meta" => {
                future::ok(Box::new(series_meta_item()) as Box<dyn Any + Send>).boxed_env()
            }
            _ => default_fetch_handler(request),
        }
    }
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);

    let watched = WatchedBitField::construct_from_array(
        vec![true, false],
        vec!["tt2:1:1".to_owned(), "tt2:1:2".to_owned()],
    );
    let mut library = LibraryBucket::default();
    library.items.insert(
        "tt2".to_owned(),
        library_item(
            "tt2",
            "series",
            LibraryItemState {
                video_id: Some("tt2:1:2".to_owned()),
                time_offset: 50,
                duration: 100,
                watched: Some(watched.into()),
                ..Default::default()
            },
        ),
    );
    library.items.insert(
        "tt1".to_owned(),
        library_item(
            "tt1",
            "movie",
            LibraryItemState {
                times_watched: 1,
                ..Default::default()
            },
        ),
    );

    let (runtime, rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                library,
                ..Default::default()
            },
            downloads: Default::default(),
        },
        vec![],
        1000,
    );
    let runtime = Arc::new(RwLock::new(runtime));
    TestEnv::run_with_runtime(
        rx,
        runtime.clone(),
        enclose!((runtime) move || {
            runtime.read().unwrap().dispatch(RuntimeAction {
                field: None,
                action: Action::StreamingServer(ActionStreamingServer::SetIpcKey("ipc".to_owned())),
            });
        }),
    );

    let runtime = runtime.read().unwrap();
    let model = runtime.model().unwrap();
    let items = &model.ctx.downloads.items;
    assert_eq!(
        items
            .iter()
            .map(|download| (download.id.as_str(), download.status, download.progress))
            .collect::<Vec<_>>(),
        vec![
            ("ep1", DownloadStatus::Paused, 10.0),
            ("movie", DownloadStatus::Finished, 100.0),
            ("ep2", DownloadStatus::Running, 50.0),
            ("legacy", DownloadStatus::Finished, 100.0),
            ("broken", DownloadStatus::Error, 0.0),
        ]
    );
    assert!(items[1].package.is_some());
    assert_eq!(
        items[1].assets.len(),
        1,
        "an unknown asset status is skipped"
    );
    assert!(items[3].package.is_none());
    assert!(
        items[4].package.is_none(),
        "an unparsable package is absent"
    );
    assert_eq!(
        model.ctx.downloads.meta_items.get("tt2"),
        Some(&Loadable::Ready(series_meta_item())),
        "the snapshot is fetched once from the newest download of the title"
    );
    assert_eq!(model.ctx.downloads.meta_items.len(), 1);

    let titles = &model.downloads.titles;
    assert_eq!(
        titles
            .iter()
            .map(|title| (
                title.meta.as_ref().map(|meta| meta.id.as_str()),
                title.size,
                title
                    .items
                    .iter()
                    .map(|item| (
                        item.download.id.as_str(),
                        item.watched,
                        item.playback_progress,
                        item.playback_time_left
                    ))
                    .collect::<Vec<_>>()
            ))
            .collect::<Vec<_>>(),
        vec![
            (Some("tt1"), 300, vec![("movie", true, 0.0, 0)]),
            (
                Some("tt2"),
                300,
                vec![("ep1", true, 0.0, 0), ("ep2", false, 50.0, 50)]
            ),
            (
                None,
                1,
                vec![("legacy", false, 0.0, 0), ("broken", false, 0.0, 0)]
            ),
        ]
    );

    let events = EVENTS.read().unwrap();
    assert!(
        events.iter().all(|event| !matches!(
            event.downcast_ref::<RuntimeEvent<TestEnv, TestModel>>(),
            Some(RuntimeEvent::NewState(fields, _)) if fields.contains(&TestModelField::Ctx)
        )),
        "downloads updates must not mark ctx as changed"
    );
    assert!(events.iter().any(|event| matches!(
        event.downcast_ref::<RuntimeEvent<TestEnv, TestModel>>(),
        Some(RuntimeEvent::NewState(fields, _)) if fields == &vec![TestModelField::Downloads]
    )));
}

#[test]
fn add_download_sends_package_and_assets_in_one_request() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        match request.url.as_str() {
            GET_ALL_URL => {
                future::ok(Box::new(DownloadsResponse(vec![])) as Box<dyn Any + Send>).boxed_env()
            }
            "https://meta.example/meta/series/tt2.json" => {
                future::ok(Box::new(ResourceResponse::Meta {
                    meta: series_meta_item(),
                }) as Box<dyn Any + Send>)
                .boxed_env()
            }
            url if url.starts_with("https://subtitles.example/subtitles/series/") => {
                future::ok(Box::new(
                    serde_json::from_value::<ResourceResponse>(json!({ "subtitles": [
                        { "id": "a", "lang": "eng", "url": "https://subtitles.example/a.srt" },
                        { "id": "b", "lang": "ENG", "url": "https://subtitles.example/b.srt" },
                        { "id": "c", "lang": "fre", "url": "https://subtitles.example/c.srt" },
                        { "id": "d", "lang": "bul", "url": "https://subtitles.example/d.srt" }
                    ] }))
                    .unwrap(),
                ) as Box<dyn Any + Send>)
                .boxed_env()
            }
            "http://127.0.0.1:11470/ipc/downloader/add" if request.method == "POST" => {
                future::ok(Box::new(
                    serde_json::from_value::<Download>(json!({
                        "id": "ep2", "status": "running", "total": 0, "downloaded": 0, "progress": 0, "speed": 0, "fileName": null
                    }))
                    .unwrap(),
                ) as Box<dyn Any + Send>)
                .boxed_env()
            }
            _ => default_fetch_handler(request),
        }
    }
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);

    let mut ctx = Ctx::default();
    ctx.profile.auth = Some(Auth {
        key: AuthKey("auth_key".to_owned()),
        user: User {
            features: Some(UserFeatures {
                profiles: 1,
                catalog_weights: false,
                stream_presets: false,
                downloads: true,
            }),
            ..Default::default()
        },
    });
    ctx.profile.settings.subtitles_language = Some("eng".to_owned());
    ctx.profile.settings.secondary_subtitles_language = Some("bul".to_owned());
    ctx.profile.addons = vec![Descriptor {
        transport_url: "https://subtitles.example/manifest.json".parse().unwrap(),
        manifest: Manifest {
            id: "subtitles".to_owned(),
            types: vec!["series".to_owned()],
            resources: vec![ManifestResource::Short(SUBTITLES_RESOURCE_NAME.to_owned())],
            ..Default::default()
        },
        flags: Default::default(),
    }];
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx,
            downloads: Default::default(),
        },
        vec![],
        1000,
    );
    dispatch(
        &runtime,
        Action::StreamingServer(ActionStreamingServer::SetIpcKey("ipc".to_owned())),
    );

    let package = package("tt2", "series", Some(episode(2)));
    let stream: Stream = serde_json::from_value(json!({
        "url": "https://media.example/video.mkv",
        "subtitles": [
            { "id": "refused", "lang": "eng", "url": "ftp://media.example/refused.srt" },
            { "id": "embedded", "lang": "eng", "url": "https://media.example/embedded.srt", "label": "Embedded" }
        ],
        "behaviorHints": { "filename": "video.mkv" }
    }))
    .unwrap();
    dispatch(
        &runtime,
        Action::Ctx(ActionCtx::Downloads(ActionDownloads::Add {
            stream,
            stream_request: serde_json::from_value::<ResourceRequest>(
                package["streamRequest"].clone(),
            )
            .unwrap(),
            meta_request: serde_json::from_value::<ResourceRequest>(package["metaRequest"].clone())
                .unwrap(),
        })),
    );

    let urls = requested_urls();
    assert_eq!(urls[0], GET_ALL_URL);
    assert_eq!(urls[1], "https://meta.example/meta/series/tt2.json");
    assert!(urls[2].starts_with("https://subtitles.example/subtitles/series/"));
    assert_eq!(urls[3], "http://127.0.0.1:11470/ipc/downloader/add");
    assert_eq!(urls[4], GET_ALL_URL, "the list reloads after the add");

    let body: Value = serde_json::from_str(&REQUESTS.read().unwrap()[3].body).unwrap();
    assert_eq!(body["url"], "https://media.example/video.mkv");
    assert_eq!(body["package"]["metaRequest"], package["metaRequest"]);
    assert_eq!(body["package"]["streamRequest"], package["streamRequest"]);
    assert_eq!(
        body["package"]["stream"]["behaviorHints"]["filename"],
        "video.mkv"
    );
    assert_eq!(body["package"]["meta"]["id"], "tt2");
    assert_eq!(body["package"]["video"]["id"], "tt2:1:2");
    assert_eq!(body["package"]["video"]["streams"], json!([]));
    let assets = body["assets"].as_array().unwrap();
    assert_eq!(assets[0]["key"], "meta");
    assert_eq!(assets[0]["content"]["videos"][0]["streams"], json!([]));
    assert_eq!(
        assets[1..].to_vec(),
        vec![
            json!({ "key": "thumbnail", "url": "https://images.example/2.jpg" }),
            json!({ "key": "subtitles-0", "url": "https://media.example/embedded.srt", "lang": "eng", "label": "Embedded", "id": "embedded" }),
            json!({ "key": "subtitles-1", "url": "https://subtitles.example/a.srt", "lang": "eng", "id": "a" }),
            json!({ "key": "subtitles-2", "url": "https://subtitles.example/d.srt", "lang": "bul", "id": "d" }),
        ],
        "assets with a url the server refuses are left out"
    );
}

#[test]
fn add_download_posts_server_urls_and_refuses_non_files() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        match request.url.as_str() {
            GET_ALL_URL => {
                future::ok(Box::new(DownloadsResponse(vec![])) as Box<dyn Any + Send>).boxed_env()
            }
            "https://meta.example/meta/series/tt2.json" => {
                future::ok(Box::new(ResourceResponse::Meta {
                    meta: series_meta_item(),
                }) as Box<dyn Any + Send>)
                .boxed_env()
            }
            "http://127.0.0.1:11470/ipc/downloader/add" if request.method == "POST" => {
                future::ok(Box::new(
                    serde_json::from_value::<Download>(json!({
                        "id": "ep2", "status": "running", "total": 0, "downloaded": 0, "progress": 0, "speed": 0, "fileName": null
                    }))
                    .unwrap(),
                ) as Box<dyn Any + Send>)
                .boxed_env()
            }
            _ => default_fetch_handler(request),
        }
    }
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);

    let mut ctx = Ctx::default();
    ctx.profile.auth = Some(Auth {
        key: AuthKey("auth_key".to_owned()),
        user: User {
            features: Some(UserFeatures {
                profiles: 1,
                catalog_weights: false,
                stream_presets: false,
                downloads: true,
            }),
            ..Default::default()
        },
    });
    ctx.profile.addons = vec![];
    let (runtime, rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx,
            downloads: Default::default(),
        },
        vec![],
        1000,
    );
    let package = package("tt2", "series", Some(episode(2)));
    let add = move |stream: Value| {
        Action::Ctx(ActionCtx::Downloads(ActionDownloads::Add {
            stream: serde_json::from_value(stream).unwrap(),
            stream_request: serde_json::from_value(package["streamRequest"].clone()).unwrap(),
            meta_request: serde_json::from_value(package["metaRequest"].clone()).unwrap(),
        }))
    };
    let runtime = Arc::new(RwLock::new(runtime));
    TestEnv::run_with_runtime(
        rx,
        runtime.clone(),
        enclose!((runtime) move || {
            let runtime = runtime.read().unwrap();
            for action in [
                Action::StreamingServer(ActionStreamingServer::SetIpcKey("ipc".to_owned())),
                add(json!({ "infoHash": "0123456789abcdef0123456789abcdef01234567", "fileIdx": 2, "sources": ["tracker:udp://tracker.example:80"] })),
                add(json!({ "ytId": "dQw4w9WgXcQ" })),
            ] {
                runtime.dispatch(RuntimeAction { field: None, action });
            }
        }),
    );

    let torrent_url =
        "http://127.0.0.1:11470/0123456789abcdef0123456789abcdef01234567/2?external=1&download=1";
    assert_eq!(
        requested_urls(),
        vec![
            GET_ALL_URL,
            "https://meta.example/meta/series/tt2.json",
            "http://127.0.0.1:11470/ipc/downloader/add",
            GET_ALL_URL,
            GET_ALL_URL
        ],
        "a stream without a file is never posted"
    );
    let body: Value = serde_json::from_str(&REQUESTS.read().unwrap()[2].body).unwrap();
    assert_eq!(body["url"], torrent_url);
    let events = EVENTS.read().unwrap();
    assert!(events.iter().any(|event| matches!(
        event.downcast_ref::<RuntimeEvent<TestEnv, TestModel>>(),
        Some(RuntimeEvent::CoreEvent(Event::DownloadAdded { download_url })) if download_url == torrent_url
    )));
    assert!(events.iter().any(|event| matches!(
        event.downcast_ref::<RuntimeEvent<TestEnv, TestModel>>(),
        Some(RuntimeEvent::CoreEvent(Event::Error { source, .. }))
            if matches!(source.as_ref(), Event::DownloadAdded { download_url } if download_url.is_empty())
    )));
}

#[test]
fn failed_downloads_list_is_reported() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    fn available(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        match request.url.as_str() {
            GET_ALL_URL => {
                future::ok(Box::new(DownloadsResponse(vec![])) as Box<dyn Any + Send>).boxed_env()
            }
            _ => default_fetch_handler(request),
        }
    }
    fn unavailable(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        match request.url.as_str() {
            GET_ALL_URL => future::err(EnvError::Fetch("unavailable".to_owned())).boxed_env(),
            _ => default_fetch_handler(request),
        }
    }
    let refresh = || Action::Ctx(ActionCtx::Downloads(ActionDownloads::Refresh));
    *FETCH_HANDLER.write().unwrap() = Box::new(available);

    let (runtime, _rx) = Runtime::<TestEnv, _>::new(TestModel::default(), vec![], 1000);
    dispatch(
        &runtime,
        Action::StreamingServer(ActionStreamingServer::SetIpcKey("ipc".to_owned())),
    );
    assert!(!runtime.model().unwrap().downloads.failed);

    *FETCH_HANDLER.write().unwrap() = Box::new(unavailable);
    dispatch(&runtime, refresh());
    assert!(
        runtime.model().unwrap().downloads.failed,
        "an empty list after a failed request is not an empty device"
    );

    *FETCH_HANDLER.write().unwrap() = Box::new(available);
    dispatch(&runtime, refresh());
    assert!(!runtime.model().unwrap().downloads.failed);
}

#[test]
fn first_downloads_answer_marks_the_list_as_loaded() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    fn available(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        match request.url.as_str() {
            GET_ALL_URL => {
                future::ok(Box::new(DownloadsResponse(vec![])) as Box<dyn Any + Send>).boxed_env()
            }
            _ => default_fetch_handler(request),
        }
    }
    fn unavailable(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        match request.url.as_str() {
            GET_ALL_URL => future::err(EnvError::Fetch("unavailable".to_owned())).boxed_env(),
            _ => default_fetch_handler(request),
        }
    }

    *FETCH_HANDLER.write().unwrap() = Box::new(available);
    let (runtime, rx) = Runtime::<TestEnv, _>::new(TestModel::default(), vec![], 1000);
    assert!(!runtime.model().unwrap().downloads.loaded);
    let runtime = Arc::new(RwLock::new(runtime));
    TestEnv::run_with_runtime(
        rx,
        runtime.clone(),
        enclose!((runtime) move || {
            runtime.read().unwrap().dispatch(RuntimeAction {
                field: None,
                action: Action::StreamingServer(ActionStreamingServer::SetIpcKey("ipc".to_owned())),
            });
        }),
    );
    let runtime = runtime.read().unwrap();
    let downloads = &runtime.model().unwrap().downloads;
    assert!(downloads.loaded && !downloads.failed);
    assert!(
        EVENTS.read().unwrap().iter().any(|event| matches!(
            event.downcast_ref::<RuntimeEvent<TestEnv, TestModel>>(),
            Some(RuntimeEvent::NewState(fields, _)) if fields == &vec![TestModelField::Downloads]
        )),
        "an empty first answer notifies the model"
    );

    *FETCH_HANDLER.write().unwrap() = Box::new(unavailable);
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(TestModel::default(), vec![], 1000);
    dispatch(
        &runtime,
        Action::StreamingServer(ActionStreamingServer::SetIpcKey("ipc".to_owned())),
    );
    let downloads = &runtime.model().unwrap().downloads;
    assert!(downloads.loaded && downloads.failed);
}

#[test]
fn only_add_requires_the_downloads_feature() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        match request.url.as_str() {
            GET_ALL_URL => future::ok(Box::new(
                serde_json::from_value::<DownloadsResponse>(json!([
                    { "id": "movie", "status": "finished", "total": 1, "downloaded": 1, "progress": 100, "speed": 0, "fileName": "movie.mkv" }
                ]))
                .unwrap(),
            ) as Box<dyn Any + Send>)
            .boxed_env(),
            "http://127.0.0.1:11470/ipc/downloader/remove?id=movie" => {
                future::ok(Box::new(SuccessResponse { success: True }) as Box<dyn Any + Send>)
                    .boxed_env()
            }
            _ => default_fetch_handler(request),
        }
    }
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);

    let (runtime, _rx) = Runtime::<TestEnv, _>::new(TestModel::default(), vec![], 1000);
    dispatch(
        &runtime,
        Action::StreamingServer(ActionStreamingServer::SetIpcKey("ipc".to_owned())),
    );
    let package = package("tt1", "movie", None);
    dispatch(
        &runtime,
        Action::Ctx(ActionCtx::Downloads(ActionDownloads::Add {
            stream: serde_json::from_value(package["stream"].clone()).unwrap(),
            stream_request: serde_json::from_value(package["streamRequest"].clone()).unwrap(),
            meta_request: serde_json::from_value(package["metaRequest"].clone()).unwrap(),
        })),
    );
    dispatch(
        &runtime,
        Action::Ctx(ActionCtx::Downloads(ActionDownloads::Remove(
            "movie".to_owned(),
        ))),
    );

    assert_eq!(
        requested_urls(),
        vec![
            GET_ALL_URL,
            "http://127.0.0.1:11470/ipc/downloader/remove?id=movie",
            GET_ALL_URL
        ]
    );
}

#[test]
fn downloads_model_follows_the_signed_in_library() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        let response: Box<dyn Any + Send> = match request.url.as_str() {
            GET_ALL_URL => Box::new(records()),
            "http://127.0.0.1:11470/ipc/downloader/asset?id=ep2&key=meta" => {
                Box::new(series_meta_item())
            }
            "https://api.strem.io/api/premiumPrefs/authenticateProfile" => {
                Box::new(APIResult::Ok(AuthenticateProfileResponse {
                    auth_key: AuthKey("key_b".to_owned()),
                    user: User {
                        id: "profile_b".into(),
                        parent_id: Some("user_a".into()),
                        ..Default::default()
                    },
                }))
            }
            "https://api.strem.io/api/datastoreMeta" => {
                Box::new(APIResult::Ok(Vec::<LibraryItemModified>::new()))
            }
            "https://api.strem.io/api/login" => Box::new(APIResult::Ok(AuthResponse {
                key: AuthKey("key_c".to_owned()),
                user: User {
                    id: "user_c".into(),
                    ..Default::default()
                },
            })),
            "https://api.strem.io/api/datastoreGet" => {
                Box::new(APIResult::Ok(LibraryItemsResponse(vec![library_item(
                    "tt2",
                    "series",
                    LibraryItemState {
                        video_id: Some("tt2:1:1".to_owned()),
                        time_offset: 25,
                        duration: 100,
                        ..Default::default()
                    },
                )])))
            }
            url if url.starts_with("https://") => {
                return future::err(EnvError::Fetch("unavailable".to_owned())).boxed_env()
            }
            _ => return default_fetch_handler(request),
        };
        future::ok(response).boxed_env()
    }
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);

    let watched = WatchedBitField::construct_from_array(
        vec![true, false],
        vec!["tt2:1:1".to_owned(), "tt2:1:2".to_owned()],
    );
    let library = LibraryBucket::new(
        Some("user_a".into()),
        vec![
            library_item(
                "tt2",
                "series",
                LibraryItemState {
                    video_id: Some("tt2:1:2".to_owned()),
                    time_offset: 50,
                    duration: 100,
                    watched: Some(watched.into()),
                    ..Default::default()
                },
            ),
            library_item(
                "tt1",
                "movie",
                LibraryItemState {
                    times_watched: 1,
                    ..Default::default()
                },
            ),
        ],
    );
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile: Profile {
                    auth: Some(Auth {
                        key: AuthKey("key_a".to_owned()),
                        user: User {
                            id: "user_a".into(),
                            ..Default::default()
                        },
                    }),
                    ..Default::default()
                },
                library,
                ..Default::default()
            },
            downloads: Default::default(),
        },
        vec![],
        1000,
    );
    let states = |runtime: &Runtime<TestEnv, TestModel>| {
        let model = runtime.model().unwrap();
        (
            model.ctx.profile.uid().map(|uid| uid.0),
            model
                .downloads
                .titles
                .iter()
                .flat_map(|title| &title.items)
                .filter(|item| item.download.package.is_some())
                .map(|item| {
                    (
                        item.download.id.to_owned(),
                        item.watched,
                        item.playback_progress,
                    )
                })
                .collect::<Vec<_>>(),
        )
    };
    let state = |uid: Option<&str>, ep1: (bool, f64), ep2: (bool, f64), movie: bool| {
        (
            uid.map(str::to_owned),
            vec![
                ("movie".to_owned(), movie, 0.0),
                ("ep1".to_owned(), ep1.0, ep1.1),
                ("ep2".to_owned(), ep2.0, ep2.1),
            ],
        )
    };

    dispatch(
        &runtime,
        Action::StreamingServer(ActionStreamingServer::SetIpcKey("ipc".to_owned())),
    );
    assert_eq!(
        states(&runtime),
        state(Some("user_a"), (true, 0.0), (false, 50.0), true)
    );

    dispatch(
        &runtime,
        Action::Ctx(ActionCtx::SwitchProfile {
            profile_id: Some("profile_b".into()),
            pin: None,
        }),
    );
    assert_eq!(
        states(&runtime),
        state(Some("profile_b"), (false, 0.0), (false, 0.0), false),
        "a profile with an empty library sees none of the previous profile's state"
    );

    dispatch(&runtime, Action::Ctx(ActionCtx::Logout));
    assert_eq!(
        states(&runtime),
        state(None, (false, 0.0), (false, 0.0), false)
    );

    dispatch(
        &runtime,
        Action::Ctx(ActionCtx::Authenticate(AuthRequest::Login {
            email: "user_c".into(),
            password: "password".into(),
            facebook: false,
        })),
    );
    assert_eq!(
        states(&runtime),
        state(Some("user_c"), (false, 25.0), (false, 0.0), false),
        "another account sees its own library state"
    );
}

fn owned(mut package: Value, profile_id: &str, account_id: &str) -> Value {
    package["owner"] = json!({ "profileId": profile_id, "accountId": account_id });
    package
}

fn owned_records() -> DownloadsResponse {
    serde_json::from_value(json!([
        {
            "id": "own", "status": "finished", "total": 100, "downloaded": 100, "progress": 100, "speed": 0, "fileName": "own.mkv",
            "createdAt": 1000, "package": owned(package("tt1", "movie", None), "user_a", "user_a")
        },
        {
            "id": "kid", "status": "finished", "total": 200, "downloaded": 200, "progress": 100, "speed": 0, "fileName": "kid.mkv",
            "createdAt": 2000, "package": owned(package("tt1", "movie", None), "profile_b", "user_a")
        },
        {
            "id": "shared", "status": "paused", "total": 300, "downloaded": 0, "progress": 0, "speed": 0, "fileName": "shared.mkv",
            "createdAt": 3000, "package": package("tt2", "series", Some(episode(1)))
        },
        {
            "id": "other", "status": "finished", "total": 400, "downloaded": 400, "progress": 100, "speed": 0, "fileName": "other.mkv",
            "createdAt": 4000, "package": owned(package("tt1", "movie", None), "user_c", "user_c")
        }
    ]))
    .unwrap()
}

fn owned_records_fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
    match request.url.as_str() {
        GET_ALL_URL => future::ok(Box::new(owned_records()) as Box<dyn Any + Send>).boxed_env(),
        url if url.starts_with("http://127.0.0.1:11470/ipc/downloader/") => {
            future::ok(Box::new(SuccessResponse { success: True }) as Box<dyn Any + Send>)
                .boxed_env()
        }
        _ => default_fetch_handler(request),
    }
}

fn auth(id: &str, parent_id: Option<&str>) -> Auth {
    Auth {
        key: AuthKey(format!("key_{id}")),
        user: User {
            id: id.into(),
            parent_id: parent_id.map(Into::into),
            features: Some(UserFeatures {
                profiles: 1,
                catalog_weights: false,
                stream_presets: false,
                downloads: true,
            }),
            ..Default::default()
        },
    }
}

fn runtime_with_auth(
    auth: Option<Auth>,
) -> (
    Runtime<TestEnv, TestModel>,
    futures::channel::mpsc::Receiver<RuntimeEvent<TestEnv, TestModel>>,
) {
    let (runtime, rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile: Profile {
                    auth,
                    addons: vec![],
                    ..Default::default()
                },
                ..Default::default()
            },
            downloads: Default::default(),
        },
        vec![],
        1000,
    );
    dispatch(
        &runtime,
        Action::StreamingServer(ActionStreamingServer::SetIpcKey("ipc".to_owned())),
    );
    (runtime, rx)
}

fn visible_titles(model: &TestModel) -> Vec<(Option<String>, Option<String>, Vec<String>)> {
    model
        .downloads
        .titles
        .iter()
        .map(|title| {
            (
                title.meta.as_ref().map(|meta| meta.id.to_owned()),
                title.owner_profile_id.as_ref().map(|id| id.0.to_owned()),
                title
                    .items
                    .iter()
                    .map(|item| item.download.id.to_owned())
                    .collect(),
            )
        })
        .collect()
}

fn downloaded_stream_url(model: &TestModel) -> Option<String> {
    model
        .ctx
        .downloads
        .streams_item(
            &model.ctx.profile.settings.streaming_server_url,
            &model.ctx.profile.uid(),
            "tt1",
            "tt1",
        )
        .map(|streams_item| match streams_item.stream.source {
            StreamSource::Url { url } => url.to_string(),
            source => panic!("unexpected source {source:?}"),
        })
}

fn title(
    meta_id: &str,
    owner: Option<&str>,
    ids: &[&str],
) -> (Option<String>, Option<String>, Vec<String>) {
    (
        Some(meta_id.to_owned()),
        owner.map(str::to_owned),
        ids.iter().map(|id| id.to_string()).collect(),
    )
}

fn stream_url(id: &str) -> Option<String> {
    Some(format!(
        "http://127.0.0.1:11470/ipc/downloader/stream?id={id}&external=1"
    ))
}

#[test]
fn add_download_records_the_profile_that_added_it() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        match request.url.as_str() {
            GET_ALL_URL => {
                future::ok(Box::new(DownloadsResponse(vec![])) as Box<dyn Any + Send>).boxed_env()
            }
            "https://meta.example/meta/movie/tt1.json" => {
                future::ok(Box::new(ResourceResponse::Meta {
                    meta: serde_json::from_value(
                        json!({ "id": "tt1", "type": "movie", "name": "Movie" }),
                    )
                    .unwrap(),
                }) as Box<dyn Any + Send>)
                .boxed_env()
            }
            "http://127.0.0.1:11470/ipc/downloader/add" if request.method == "POST" => {
                future::ok(Box::new(
                    serde_json::from_value::<Download>(json!({
                        "id": "movie", "status": "running", "total": 0, "downloaded": 0, "progress": 0, "speed": 0, "fileName": null
                    }))
                    .unwrap(),
                ) as Box<dyn Any + Send>)
                .boxed_env()
            }
            _ => default_fetch_handler(request),
        }
    }
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);

    let package = package("tt1", "movie", None);
    let owners = [auth("user_a", None), auth("profile_b", Some("user_a"))]
        .into_iter()
        .map(|auth| {
            REQUESTS.write().unwrap().clear();
            let (runtime, _rx) = runtime_with_auth(Some(auth));
            dispatch(
                &runtime,
                Action::Ctx(ActionCtx::Downloads(ActionDownloads::Add {
                    stream: serde_json::from_value(package["stream"].clone()).unwrap(),
                    stream_request: serde_json::from_value(package["streamRequest"].clone())
                        .unwrap(),
                    meta_request: serde_json::from_value(package["metaRequest"].clone()).unwrap(),
                })),
            );
            let requests = REQUESTS.read().unwrap();
            let add = requests
                .iter()
                .find(|request| request.method == "POST")
                .unwrap();
            serde_json::from_str::<Value>(&add.body).unwrap()["package"]["owner"].clone()
        })
        .collect::<Vec<_>>();

    assert_eq!(
        owners,
        vec![
            json!({ "profileId": "user_a", "accountId": "user_a" }),
            json!({ "profileId": "profile_b", "accountId": "user_a" }),
        ]
    );
}

#[test]
fn downloads_are_visible_to_their_profile_and_account_owner() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(owned_records_fetch_handler);

    let cases = [
        (
            Some(auth("user_a", None)),
            vec![
                title("tt2", None, &["shared"]),
                title("tt1", Some("profile_b"), &["kid"]),
                title("tt1", Some("user_a"), &["own"]),
            ],
            stream_url("own"),
        ),
        (
            Some(auth("profile_b", Some("user_a"))),
            vec![
                title("tt2", None, &["shared"]),
                title("tt1", Some("profile_b"), &["kid"]),
            ],
            stream_url("kid"),
        ),
        (
            Some(auth("user_d", None)),
            vec![title("tt2", None, &["shared"])],
            None,
        ),
        (None, vec![title("tt2", None, &["shared"])], None),
    ];
    for (auth, titles, stream) in cases {
        let uid = auth.as_ref().map(|auth| auth.user.id.0.to_owned());
        let (runtime, _rx) = runtime_with_auth(auth);
        let model = runtime.model().unwrap();
        assert_eq!(visible_titles(&model), titles, "titles of {uid:?}");
        assert_eq!(downloaded_stream_url(&model), stream, "link of {uid:?}");
    }
}

#[test]
fn downloads_of_other_profiles_cannot_be_controlled() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(owned_records_fetch_handler);

    let (runtime, _rx) = runtime_with_auth(Some(auth("profile_b", Some("user_a"))));
    REQUESTS.write().unwrap().clear();
    for action in [
        ActionDownloads::Pause("own".to_owned()),
        ActionDownloads::Remove("own".to_owned()),
        ActionDownloads::Remove("other".to_owned()),
        ActionDownloads::Pause("kid".to_owned()),
        ActionDownloads::Remove("shared".to_owned()),
    ] {
        dispatch(&runtime, Action::Ctx(ActionCtx::Downloads(action)));
    }

    assert_eq!(
        requested_urls(),
        vec![
            "http://127.0.0.1:11470/ipc/downloader/pause?id=kid",
            GET_ALL_URL,
            "http://127.0.0.1:11470/ipc/downloader/remove?id=shared",
            GET_ALL_URL,
        ]
    );
}

#[test]
fn downloads_follow_the_loaded_profile() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        let response: Box<dyn Any + Send> = match request.url.as_str() {
            "https://api.strem.io/api/premiumPrefs/authenticateProfile" => {
                let auth = if request.body.contains("profile_b") {
                    auth("profile_b", Some("user_a"))
                } else {
                    auth("user_a", None)
                };
                Box::new(APIResult::Ok(AuthenticateProfileResponse {
                    auth_key: auth.key,
                    user: auth.user,
                }))
            }
            "https://api.strem.io/api/datastoreMeta" => {
                Box::new(APIResult::Ok(Vec::<LibraryItemModified>::new()))
            }
            "https://api.strem.io/api/login" => {
                let auth = auth("user_c", None);
                Box::new(APIResult::Ok(AuthResponse {
                    key: auth.key,
                    user: auth.user,
                }))
            }
            "https://api.strem.io/api/datastoreGet" => {
                Box::new(APIResult::Ok(LibraryItemsResponse(vec![])))
            }
            "https://api.strem.io/api/getUser" => {
                Box::new(APIResult::Ok(auth("user_a", None).user))
            }
            url if url.starts_with("https://") => {
                return future::err(EnvError::Fetch("unavailable".to_owned())).boxed_env()
            }
            _ => return owned_records_fetch_handler(request),
        };
        future::ok(response).boxed_env()
    }
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);

    let (runtime, _rx) = runtime_with_auth(Some(auth("user_a", None)));
    let switch_profile = |profile_id: &str| {
        dispatch(
            &runtime,
            Action::Ctx(ActionCtx::SwitchProfile {
                profile_id: Some(profile_id.into()),
                pin: None,
            }),
        )
    };
    let state = |runtime: &Runtime<TestEnv, TestModel>| {
        let model = runtime.model().unwrap();
        (visible_titles(&model), downloaded_stream_url(&model))
    };

    switch_profile("profile_b");
    assert_eq!(
        state(&runtime),
        (
            vec![
                title("tt2", None, &["shared"]),
                title("tt1", Some("profile_b"), &["kid"]),
            ],
            stream_url("kid")
        )
    );

    switch_profile("user_a");
    assert_eq!(
        state(&runtime),
        (
            vec![
                title("tt2", None, &["shared"]),
                title("tt1", Some("profile_b"), &["kid"]),
                title("tt1", Some("user_a"), &["own"]),
            ],
            stream_url("own")
        )
    );

    dispatch(&runtime, Action::Ctx(ActionCtx::Logout));
    assert_eq!(
        state(&runtime),
        (vec![title("tt2", None, &["shared"])], None)
    );

    dispatch(
        &runtime,
        Action::Ctx(ActionCtx::Authenticate(AuthRequest::Login {
            email: "user_c".into(),
            password: "password".into(),
            facebook: false,
        })),
    );
    assert_eq!(
        state(&runtime),
        (
            vec![
                title("tt1", Some("user_c"), &["other"]),
                title("tt2", None, &["shared"]),
            ],
            stream_url("other")
        )
    );

    dispatch(
        &runtime,
        Action::Ctx(ActionCtx::PullUserFromAPI {
            token: Some(AuthKey("key_user_a".to_owned())),
        }),
    );
    assert_eq!(
        state(&runtime),
        (
            vec![
                title("tt2", None, &["shared"]),
                title("tt1", Some("profile_b"), &["kid"]),
                title("tt1", Some("user_a"), &["own"]),
            ],
            stream_url("own")
        )
    );
}

const SEASON_HASH: &str = "0123456789abcdef0123456789abcdef01234567";
const OTHER_HASH: &str = "fedcba9876543210fedcba9876543210fedcba98";

fn season_stream_url(video_id: &str) -> String {
    format!(
        "https://streams.example/stream/series/{}.json",
        video_id.replace(':', "%3A")
    )
}

fn season_meta_item() -> MetaItem {
    let released = "2020-01-01T00:00:00Z";
    serde_json::from_value(json!({
        "id": "tt3",
        "type": "series",
        "name": "Season",
        "videos": [
            { "id": "tt3:1:1", "title": "Watched", "season": 1, "episode": 1, "released": released },
            { "id": "tt3:1:2", "title": "Picked", "season": 1, "episode": 2, "released": released },
            { "id": "tt3:1:3", "title": "Same torrent", "season": 1, "episode": 3, "released": released },
            { "id": "tt3:1:4", "title": "No match", "season": 1, "episode": 4, "released": released },
            { "id": "tt3:1:5", "title": "Addon error", "season": 1, "episode": 5, "released": released },
            { "id": "tt3:1:6", "title": "Downloaded", "season": 1, "episode": 6, "released": released },
            { "id": "tt3:1:7", "title": "Unreleased", "season": 1, "episode": 7, "released": "2999-01-01T00:00:00Z" },
            { "id": "tt3:1:8", "title": "First match", "season": 1, "episode": 8 },
            { "id": "tt3:2:1", "title": "Next season", "season": 2, "episode": 1, "released": released }
        ]
    }))
    .unwrap()
}

fn season_fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
    let streams = |streams: Value| {
        future::ok(Box::new(
            serde_json::from_value::<ResourceResponse>(json!({ "streams": streams })).unwrap(),
        ) as Box<dyn Any + Send>)
        .boxed_env()
    };
    let url = request.url.as_str();
    if url == season_stream_url("tt3:1:3") {
        return streams(json!([
            { "infoHash": SEASON_HASH, "fileIdx": 9, "behaviorHints": { "bingeGroup": "addon-720p" } },
            { "url": "https://media.example/3.mkv", "behaviorHints": { "bingeGroup": "addon-1080p" } },
            { "infoHash": OTHER_HASH, "fileIdx": 0, "behaviorHints": { "bingeGroup": "addon-1080p" } },
            { "infoHash": SEASON_HASH, "fileIdx": 3, "behaviorHints": { "bingeGroup": "addon-1080p" } }
        ]));
    }
    if url == season_stream_url("tt3:1:4") {
        return streams(json!([
            { "url": "https://media.example/4.mkv", "behaviorHints": { "bingeGroup": "addon-720p" } }
        ]));
    }
    if url == season_stream_url("tt3:1:5") {
        return future::err(EnvError::Fetch("addon down".to_owned())).boxed_env();
    }
    if url == season_stream_url("tt3:1:8") {
        return streams(json!([
            { "url": "https://media.example/8-720p.mkv", "behaviorHints": { "bingeGroup": "addon-720p" } },
            { "url": "https://media.example/8a.mkv", "behaviorHints": { "bingeGroup": "addon-1080p" } },
            { "url": "https://media.example/8b.mkv", "behaviorHints": { "bingeGroup": "addon-1080p" } }
        ]));
    }
    match url {
        GET_ALL_URL => {
            let added = REQUESTS
                .read()
                .unwrap()
                .iter()
                .filter(|request| request.method == "POST")
                .map(|request| {
                    let body = serde_json::from_str::<Value>(&request.body).unwrap();
                    let video_id = body["package"]["streamRequest"]["path"]["id"].as_str().unwrap().to_owned();
                    json!({
                        "id": format!("id-{video_id}"), "status": "running", "total": 0, "downloaded": 0, "progress": 0, "speed": 0,
                        "fileName": null, "package": body["package"]
                    })
                })
                .collect::<Vec<_>>();
            let downloaded = json!({
                "id": "downloaded", "status": "error", "total": 0, "downloaded": 0, "progress": 0, "speed": 0, "fileName": null,
                "package": owned(package("tt3", "series", Some(json!({ "id": "tt3:1:6", "title": "Downloaded", "season": 1, "episode": 6 }))), "user_a", "user_a")
            });
            let kid = json!({
                "id": "kid", "status": "finished", "total": 1, "downloaded": 1, "progress": 100, "speed": 0, "fileName": "kid.mkv",
                "package": owned(package("tt3", "series", Some(json!({ "id": "tt3:1:3", "title": "Same torrent", "season": 1, "episode": 3 }))), "profile_b", "user_a")
            });
            future::ok(Box::new(
                serde_json::from_value::<DownloadsResponse>(json!([downloaded, kid]
                    .into_iter()
                    .chain(added)
                    .collect::<Vec<_>>()))
                .unwrap(),
            ) as Box<dyn Any + Send>)
            .boxed_env()
        }
        "https://meta.example/meta/series/tt3.json" => {
            future::ok(Box::new(ResourceResponse::Meta {
                meta: season_meta_item(),
            }) as Box<dyn Any + Send>)
            .boxed_env()
        }
        "http://127.0.0.1:11470/ipc/downloader/add" if request.method == "POST" => {
            let body = serde_json::from_str::<Value>(&request.body).unwrap();
            let video_id = body["package"]["streamRequest"]["path"]["id"]
                .as_str()
                .unwrap();
            future::ok(Box::new(
                serde_json::from_value::<Download>(json!({
                    "id": format!("id-{video_id}"), "status": "running", "total": 0, "downloaded": 0, "progress": 0, "speed": 0, "fileName": null
                }))
                .unwrap(),
            ) as Box<dyn Any + Send>)
            .boxed_env()
        }
        url if url.starts_with("http://127.0.0.1:11470/ipc/downloader/remove?id=") => {
            future::ok(Box::new(SuccessResponse { success: True }) as Box<dyn Any + Send>)
                .boxed_env()
        }
        _ => default_fetch_handler(request),
    }
}

fn add_season(stream: Value) -> Action {
    let package = package("tt3", "series", Some(json!({ "id": "tt3:1:2" })));
    Action::Ctx(ActionCtx::Downloads(ActionDownloads::AddSeason {
        stream: serde_json::from_value(stream).unwrap(),
        stream_request: serde_json::from_value(package["streamRequest"].clone()).unwrap(),
        meta_request: serde_json::from_value(package["metaRequest"].clone()).unwrap(),
    }))
}

fn season_runtime(
    auth: Option<Auth>,
    library: LibraryBucket,
    ipc_key: bool,
    action: Action,
) -> Arc<RwLock<Runtime<TestEnv, TestModel>>> {
    let (runtime, rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile: Profile {
                    auth,
                    addons: vec![],
                    ..Default::default()
                },
                library,
                ..Default::default()
            },
            downloads: Default::default(),
        },
        vec![],
        1000,
    );
    if ipc_key {
        dispatch(
            &runtime,
            Action::StreamingServer(ActionStreamingServer::SetIpcKey("ipc".to_owned())),
        );
    }
    let runtime = Arc::new(RwLock::new(runtime));
    TestEnv::run_with_runtime(
        rx,
        runtime.clone(),
        enclose!((runtime) move || {
            runtime.read().unwrap().dispatch(RuntimeAction { field: None, action });
        }),
    );
    runtime
}

fn season_events() -> Vec<Event> {
    EVENTS
        .read()
        .unwrap()
        .iter()
        .filter_map(
            |event| match event.downcast_ref::<RuntimeEvent<TestEnv, TestModel>>() {
                Some(RuntimeEvent::CoreEvent(
                    event @ (Event::DownloadSeasonAdded { .. }
                    | Event::DownloadAdded { .. }
                    | Event::DownloadRemoved { .. }
                    | Event::Error { .. }),
                )) => Some(event.to_owned()),
                _ => None,
            },
        )
        .collect()
}

fn posted() -> Vec<(String, Value)> {
    REQUESTS
        .read()
        .unwrap()
        .iter()
        .filter(|request| request.method == "POST")
        .map(|request| {
            let body = serde_json::from_str::<Value>(&request.body).unwrap();
            (
                body["package"]["streamRequest"]["path"]["id"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
                body,
            )
        })
        .sorted_by(|(a, _), (b, _)| a.cmp(b))
        .collect()
}

#[test]
fn add_season_downloads_the_binge_matches_of_the_season() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(season_fetch_handler);

    let season_video_ids = season_meta_item()
        .videos
        .iter()
        .map(|video| video.id.to_owned())
        .collect::<Vec<_>>();
    let mut watched = vec![false; season_video_ids.len()];
    watched[0] = true;
    let mut library = LibraryBucket::default();
    library.items.insert(
        "tt3".to_owned(),
        library_item(
            "tt3",
            "series",
            LibraryItemState {
                watched: Some(
                    WatchedBitField::construct_from_array(watched, season_video_ids).into(),
                ),
                ..Default::default()
            },
        ),
    );
    let picked = json!({ "infoHash": SEASON_HASH, "fileIdx": 2, "behaviorHints": { "bingeGroup": "addon-1080p" } });
    let runtime = season_runtime(
        Some(auth("user_a", None)),
        library,
        true,
        add_season(picked.clone()),
    );

    let urls = requested_urls();
    assert_eq!(
        urls.iter()
            .filter(|url| *url == "https://meta.example/meta/series/tt3.json")
            .count(),
        1,
        "the meta is requested once"
    );
    assert_eq!(
        urls.iter()
            .filter(|url| url.starts_with("https://streams.example/"))
            .sorted()
            .collect::<Vec<_>>(),
        ["tt3:1:3", "tt3:1:4", "tt3:1:5", "tt3:1:8"]
            .map(season_stream_url)
            .iter()
            .collect::<Vec<_>>(),
        "only the picked addon is asked, and only for episodes still missing"
    );
    let posted = posted();
    assert_eq!(
        posted
            .iter()
            .map(|(video_id, body)| (video_id.as_str(), body["url"].as_str().unwrap()))
            .collect::<Vec<_>>(),
        vec![
            (
                "tt3:1:2",
                "http://127.0.0.1:11470/0123456789abcdef0123456789abcdef01234567/2?external=1&download=1"
            ),
            (
                "tt3:1:3",
                "http://127.0.0.1:11470/0123456789abcdef0123456789abcdef01234567/3?external=1&download=1"
            ),
            ("tt3:1:8", "https://media.example/8a.mkv"),
        ]
    );
    assert_eq!(
        serde_json::from_value::<Stream>(posted[0].1["package"]["stream"].clone()).unwrap(),
        serde_json::from_value::<Stream>(picked).unwrap()
    );
    assert_eq!(
        posted[1].1["package"]["streamRequest"]["base"],
        "https://streams.example/manifest.json"
    );
    assert_eq!(posted[1].1["package"]["video"]["title"], "Same torrent");
    assert_eq!(
        posted[2].1["package"]["owner"],
        json!({ "profileId": "user_a", "accountId": "user_a" })
    );
    assert_eq!(
        season_events(),
        vec![Event::DownloadSeasonAdded {
            download_ids: vec![
                "id-tt3:1:2".to_owned(),
                "id-tt3:1:3".to_owned(),
                "id-tt3:1:8".to_owned()
            ],
            skipped: 2,
        }],
        "one result event and no DownloadAdded per episode"
    );
    assert_eq!(urls.last().unwrap(), GET_ALL_URL, "the list reloads once");

    let runtime = runtime.read().unwrap();
    let model = runtime.model().unwrap();
    assert_eq!(
        visible_titles(&model),
        vec![
            title("tt3", Some("profile_b"), &["kid"]),
            title(
                "tt3",
                Some("user_a"),
                &["id-tt3:1:2", "id-tt3:1:3", "downloaded", "id-tt3:1:8"]
            ),
        ],
        "the result ids are the listed downloads that Remove takes"
    );
}

#[test]
fn add_season_without_a_binge_group_adds_only_the_picked_episode() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(season_fetch_handler);

    season_runtime(
        Some(auth("user_a", None)),
        LibraryBucket::default(),
        true,
        add_season(json!({ "url": "https://media.example/2.mkv" })),
    );

    assert!(!requested_urls()
        .iter()
        .any(|url| url.starts_with("https://streams.example/")));
    assert_eq!(
        posted()
            .iter()
            .map(|(video_id, body)| (video_id.as_str(), body["url"].as_str().unwrap()))
            .collect::<Vec<_>>(),
        vec![("tt3:1:2", "https://media.example/2.mkv")]
    );
    assert_eq!(
        season_events(),
        vec![Event::DownloadSeasonAdded {
            download_ids: vec!["id-tt3:1:2".to_owned()],
            skipped: 5,
        }]
    );
}

#[test]
fn add_season_reports_a_failed_meta_as_one_error() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        match request.url.as_str() {
            "https://meta.example/meta/series/tt3.json" => {
                future::err(EnvError::Fetch("meta down".to_owned())).boxed_env()
            }
            _ => season_fetch_handler(request),
        }
    }
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);

    season_runtime(
        Some(auth("user_a", None)),
        LibraryBucket::default(),
        true,
        add_season(
            json!({ "url": "https://media.example/2.mkv", "behaviorHints": { "bingeGroup": "addon-1080p" } }),
        ),
    );

    assert!(posted().is_empty());
    assert_eq!(
        season_events(),
        vec![Event::Error {
            error: CtxError::Env(EnvError::Fetch("meta down".to_owned())),
            source: Box::new(Event::DownloadSeasonAdded {
                download_ids: vec![],
                skipped: 0,
            }),
        }]
    );
}

#[test]
fn add_season_fails_only_when_every_add_failed() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        if request.method == "POST" || request.url == season_stream_url("tt3:1:1") {
            return future::err(EnvError::Fetch("unavailable".to_owned())).boxed_env();
        }
        season_fetch_handler(request)
    }
    fn partial_fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        if request.method == "POST" && !request.body.contains("8a.mkv") {
            return season_fetch_handler(request);
        }
        fetch_handler(request)
    }
    let action = add_season(
        json!({ "infoHash": SEASON_HASH, "fileIdx": 2, "behaviorHints": { "bingeGroup": "addon-1080p" } }),
    );

    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);
    season_runtime(
        Some(auth("user_a", None)),
        LibraryBucket::default(),
        true,
        action.clone(),
    );
    assert_eq!(
        season_events(),
        vec![Event::Error {
            error: CtxError::Env(EnvError::Fetch("unavailable".to_owned())),
            source: Box::new(Event::DownloadSeasonAdded {
                download_ids: vec![],
                skipped: 0,
            }),
        }]
    );

    REQUESTS.write().unwrap().clear();
    EVENTS.write().unwrap().clear();
    *FETCH_HANDLER.write().unwrap() = Box::new(partial_fetch_handler);
    season_runtime(
        Some(auth("user_a", None)),
        LibraryBucket::default(),
        true,
        action,
    );
    assert_eq!(
        season_events(),
        vec![Event::DownloadSeasonAdded {
            download_ids: vec!["id-tt3:1:2".to_owned(), "id-tt3:1:3".to_owned()],
            skipped: 4,
        }]
    );
}

#[test]
fn add_season_requires_the_downloads_feature_and_the_ipc_key() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(season_fetch_handler);
    let stream = json!({ "url": "https://media.example/2.mkv", "behaviorHints": { "bingeGroup": "addon-1080p" } });

    season_runtime(
        Some(auth("user_a", None)),
        LibraryBucket::default(),
        false,
        add_season(stream.clone()),
    );
    season_runtime(None, LibraryBucket::default(), true, add_season(stream));

    assert_eq!(requested_urls(), vec![GET_ALL_URL]);
    assert!(season_events().is_empty());
}

#[test]
fn remove_download_reports_success_and_error_events() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    assert!(serde_json::from_value::<SuccessResponse>(json!({
        "error": { "message": "EBUSY: resource busy or locked" }
    }))
    .is_err());

    fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        match request.url.as_str() {
            GET_ALL_URL => future::ok(Box::new(owned_records()) as Box<dyn Any + Send>).boxed_env(),
            "http://127.0.0.1:11470/ipc/downloader/remove?id=shared" => future::err(
                EnvError::Fetch("Unexpected HTTP status code 500".to_owned()),
            )
            .boxed_env(),
            "http://127.0.0.1:11470/ipc/downloader/remove?id=kid" => {
                future::ok(Box::new(SuccessResponse { success: True }) as Box<dyn Any + Send>)
                    .boxed_env()
            }
            _ => default_fetch_handler(request),
        }
    }
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);

    let (runtime, rx) = runtime_with_auth(Some(auth("profile_b", Some("user_a"))));
    let runtime = Arc::new(RwLock::new(runtime));
    TestEnv::run_with_runtime(
        rx,
        runtime.clone(),
        enclose!((runtime) move || {
            for id in ["shared", "kid"] {
                runtime.read().unwrap().dispatch(RuntimeAction {
                    field: None,
                    action: Action::Ctx(ActionCtx::Downloads(ActionDownloads::Remove(
                        id.to_owned(),
                    ))),
                });
            }
        }),
    );

    assert_eq!(
        season_events(),
        vec![
            Event::Error {
                error: CtxError::Env(EnvError::Fetch(
                    "Unexpected HTTP status code 500".to_owned()
                )),
                source: Box::new(Event::DownloadRemoved {
                    id: "shared".to_owned(),
                }),
            },
            Event::DownloadRemoved {
                id: "kid".to_owned(),
            },
        ]
    );
}
