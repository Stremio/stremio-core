use std::{
    any::Any,
    collections::HashMap,
    sync::{Arc, RwLock},
};

use assert_matches::assert_matches;
use chrono::{TimeZone, Utc};
use enclose::enclose;
use futures::future;
use once_cell::sync::Lazy;
use semver::Version;
use serde::Deserialize;
use url::Url;

use stremio_derive::Model;

use crate::{
    constants::{CATALOG_RESOURCE_NAME, LAST_VIDEOS_IDS_EXTRA_PROP},
    models::{
        continue_watching_preview::ContinueWatchingPreview,
        ctx::Ctx,
        meta_details::{MetaDetails, Selected as MetaDetailsSelected},
        player::{Player, Selected as PlayerSelected},
    },
    runtime::{
        msg::{Action, ActionCtx, ActionLoad, ActionMetaDetails, ActionPlayer, Event},
        Env, EnvFutureExt, Runtime, RuntimeAction, RuntimeEvent, TryEnvFuture,
    },
    types::{
        addon::{
            Descriptor, Manifest, ManifestCatalog, ManifestExtra, ResourcePath, ResourceRequest,
            ResourceResponse,
        },
        content_settings::ContentSettingsBucket,
        events::DismissedEventsBucket,
        library::{LibraryBucket, LibraryItem, LibraryItemState},
        notifications::{NotificationItem, NotificationsBucket},
        profile::Profile,
        resource::{
            MetaItem, MetaItemId, MetaItemPreview, PosterShape, SeriesInfo, Stream, StreamSource,
            Video, VideoId,
        },
        search_history::SearchHistoryBucket,
        server_urls::ServerUrlsBucket,
        stream_presets::StreamPresetsBucket,
        streams::StreamsBucket,
    },
    unit_tests::{
        default_fetch_handler, Request, TestEnv, EVENTS, FETCH_HANDLER, NOW, REQUESTS, STATES,
    },
};

pub const PULL_NOTIFICATIONS_TEST_DATA: &[u8] = include_bytes!("./pull_notifications_data.json");

#[derive(Deserialize)]
struct TestData {
    network_requests: HashMap<String, ResourceResponse>,
    addons: Vec<Descriptor>,
    library_items: Vec<LibraryItem>,
    notification_items: Vec<NotificationItem>,
    result: HashMap<MetaItemId, HashMap<VideoId, NotificationItem>>,
}

#[test]
fn test_pull_notifications_and_play_in_player() {
    #[derive(Model, Clone, Debug)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
        player: Player,
    }

    /// Addon 1 with lastVideosIds catalog
    pub static ADDON_1: Lazy<Descriptor> = Lazy::new(|| Descriptor {
        manifest: Manifest {
            id: "addon_1".to_owned(),
            version: Version::new(0, 0, 1),
            name: "Addon 1".to_owned(),
            contact_email: None,
            description: None,
            logo: None,
            background: None,
            types: vec!["series".into()],
            resources: vec![CATALOG_RESOURCE_NAME.into()],
            id_prefixes: Some(vec!["tt".to_owned()]),
            catalogs: vec![ManifestCatalog {
                id: "lastVideosIds".to_owned(),
                r#type: "series".to_owned(),
                name: None,
                extra: ManifestExtra::Full {
                    props: vec![LAST_VIDEOS_IDS_EXTRA_PROP.to_owned()],
                },
            }],
            addon_catalogs: vec![],
            behavior_hints: Default::default(),
        },
        transport_url: Url::parse("https://addon_1.com/manifest.json").unwrap(),
        flags: Default::default(),
    });

    /// Meta item 1 with id `tt1` and 7 episodes from season 1
    pub static META_ITEM_1: Lazy<MetaItem> = Lazy::new(|| MetaItem {
        preview: MetaItemPreview {
            id: "tt1".to_string(),
            name: "name".to_string(),
            r#type: "series".to_string(),
            poster: None,
            background: None,
            logo: None,
            description: None,
            release_info: None,
            runtime: None,
            released: None,
            poster_shape: PosterShape::default(),
            links: vec![],
            trailer_streams: vec![],
            behavior_hints: Default::default(),
        },
        videos: vec![
            Video {
                id: "tt1:1:4".to_owned(),
                title: "ep4".to_owned(),
                released: Some(Utc.with_ymd_and_hms(2019, 12, 20, 0, 0, 0).unwrap()),
                overview: None,
                thumbnail: None,
                streams: vec![],
                series_info: Some(SeriesInfo {
                    season: 1,
                    episode: 4,
                }),
                epg_info: None,
                trailer_streams: vec![],
            },
            Video {
                id: "tt1:1:5".to_owned(),
                title: "ep5".to_owned(),
                released: Some(Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap()),
                overview: None,
                thumbnail: None,
                streams: vec![],
                series_info: Some(SeriesInfo {
                    season: 1,
                    episode: 5,
                }),
                epg_info: None,
                trailer_streams: vec![],
            },
            Video {
                id: "tt1:1:6".to_owned(),
                title: "ep6".to_owned(),
                released: Some(Utc.with_ymd_and_hms(2020, 1, 5, 0, 0, 0).unwrap()),
                overview: None,
                thumbnail: None,
                streams: vec![],
                series_info: Some(SeriesInfo {
                    season: 1,
                    episode: 6,
                }),
                epg_info: None,
                trailer_streams: vec![],
            },
            Video {
                id: "tt1:1:7".to_owned(),
                title: "ep7".to_owned(),
                released: Some(Utc.with_ymd_and_hms(2020, 1, 15, 0, 0, 0).unwrap()),
                overview: None,
                thumbnail: None,
                streams: vec![],
                series_info: Some(SeriesInfo {
                    season: 1,
                    episode: 7,
                }),
                epg_info: None,
                trailer_streams: vec![],
            },
        ],
    });

    fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        let meta_item = META_ITEM_1.clone();
        match request {
            Request { url, method, .. }
                if url == "https://addon_1.com/catalog/series/lastVideosIds/lastVideosIds=tt1.json"
                    && method == "GET" =>
            {
                future::ok(Box::new(ResourceResponse::MetasDetailed {
                    metas_detailed: vec![meta_item],
                }) as Box<dyn Any + Send>)
                .boxed_env()
            }
            Request { url, method, .. }
                if url == "https://addon_1.com/meta/series/tt1.json" && method == "GET" =>
            {
                future::ok(
                    Box::new(ResourceResponse::Meta { meta: meta_item }) as Box<dyn Any + Send>
                )
                .boxed_env()
            }
            Request { url, method, .. }
                if url == "https://addon_1.com/stream/series/tt1%3A1%3A7.json"
                    && method == "GET" =>
            {
                future::ok(
                    Box::new(ResourceResponse::Streams { streams: vec![] }) as Box<dyn Any + Send>
                )
                .boxed_env()
            }
            _ => default_fetch_handler(request),
        }
    }
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);
    *NOW.write().unwrap() = Utc.with_ymd_and_hms(2024, 1, 1, 10, 30, 0).unwrap();
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx::new(
                Profile {
                    addons: vec![ADDON_1.clone()],
                    ..Default::default()
                },
                LibraryBucket::new(
                    None,
                    vec![LibraryItem {
                        id: "tt1".to_string(),
                        name: "name".to_string(),
                        r#type: "series".to_string(),
                        poster: None,
                        poster_shape: PosterShape::Poster,
                        removed: false,
                        temp: false,
                        ctime: Some(TestEnv::now()),
                        mtime: TestEnv::now(),
                        state: LibraryItemState {
                            watched: None,
                            time_watched: 1000,
                            overall_time_watched: 15 * 60 * 1000 + 1,
                            // Episode 5 is released on this date and we've watched it the later that day
                            last_watched: Some(Utc.with_ymd_and_hms(2020, 1, 1, 20, 0, 0).unwrap()),
                            times_watched: 5,
                            flagged_watched: 1,
                            time_offset: 100,
                            duration: 101,
                            video_id: Some("tt1:1:5".to_string()),
                            no_notif: false,
                        },
                        behavior_hints: Default::default(),
                    }],
                ),
                StreamsBucket::default(),
                ContentSettingsBucket::default(),
                StreamPresetsBucket::default(),
                ServerUrlsBucket::new::<TestEnv>(None),
                NotificationsBucket::new::<TestEnv>(None, vec![]),
                SearchHistoryBucket::default(),
                DismissedEventsBucket::default(),
            ),
            player: Default::default(),
        },
        vec![],
        1000,
    );
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::PullNotifications),
        })
    });
    assert_eq!(
        REQUESTS.read().unwrap().len(),
        1,
        "One request has been sent"
    );

    assert_eq!(
        runtime.model().unwrap().ctx.notifications.items.len(),
        1,
        "1 MetaItem should be in the notifications bucket"
    );

    let meta_notifs = runtime
        .model()
        .unwrap()
        .ctx
        .notifications
        .items
        .get("tt1")
        .expect("Should have new notifications for this MetaItem")
        .clone();

    assert_eq!(2, meta_notifs.len(), "Should have 2 video notifications");
    assert!(
        meta_notifs.contains_key("tt1:1:6"),
        "Should have notification for tt1:1:6"
    );
    assert!(
        meta_notifs.contains_key("tt1:1:7"),
        "Should have notification for tt1:1:7"
    );
    // Start watching episode 6
    // This should dismiss all notifications for this MetaItem Id.
    // libraryItem.state.lastWatched dismisses any unwatched episode notifications
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Load(ActionLoad::Player(Box::new(PlayerSelected {
                stream: Stream {
                    source: StreamSource::Url {
                        url: Url::parse("https://example.com/stream.mp4").unwrap(),
                    },
                    name: None,
                    description: None,
                    thumbnail: None,
                    subtitles: vec![],
                    behavior_hints: Default::default(),
                },
                meta_request: Some(ResourceRequest {
                    base: Url::parse("https://addon_1.com/manifest.json").unwrap(),
                    path: ResourcePath {
                        id: "tt1".to_owned(),
                        resource: "meta".to_owned(),
                        r#type: "series".to_owned(),
                        extra: vec![],
                    },
                }),
                stream_request: Some(ResourceRequest {
                    base: Url::parse("https://addon_1.com/manifest.json").unwrap(),
                    path: ResourcePath {
                        resource: "stream".to_owned(),
                        r#type: "series".to_owned(),
                        id: "tt1:1:6".to_owned(),
                        extra: vec![],
                    },
                }),
                subtitles_path: None,
            }))),
        });
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Player(ActionPlayer::TimeChanged {
                time: 95,
                duration: 100,
                device: "chromecast".to_owned(),
            }),
        });
    });

    assert!(
        !runtime
            .model()
            .unwrap()
            .ctx
            .notifications
            .items
            .contains_key("tt1"),
        "All notifications for this MetaItem should be now dismissed"
    );
    // before pulling notifications, make sure to update the last_updated time
    *NOW.write().unwrap() = Utc::now();
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::PullNotifications),
        })
    });

    assert_eq!(
        runtime.model().unwrap().ctx.notifications.items.len(),
        0,
        "MetaItem Id should be removed because it doesn't have any notifications anymore"
    );
}

#[test]
fn test_pull_notifications_test_cases() {
    let tests = serde_json::from_slice::<Vec<TestData>>(PULL_NOTIFICATIONS_TEST_DATA).unwrap();
    #[derive(Model, Clone, Debug)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }

    for test in tests {
        let _env_lock = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
        let fetch_handler = enclose!((test.network_requests => network_requests) move |request: Request| -> TryEnvFuture<Box<dyn Any + Send>> {
            if let Some(result) = network_requests.get(&request.url) {
                return future::ok(Box::new(result.to_owned()) as Box<dyn Any + Send>).boxed_env();
            }

            default_fetch_handler(request)
        });
        *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);

        let (runtime, _rx) = Runtime::<TestEnv, _>::new(
            TestModel {
                ctx: Ctx::new(
                    Profile {
                        addons: test.addons,
                        ..Default::default()
                    },
                    LibraryBucket::new(None, test.library_items),
                    StreamsBucket::default(),
                    ContentSettingsBucket::default(),
                    StreamPresetsBucket::default(),
                    ServerUrlsBucket::new::<TestEnv>(None),
                    NotificationsBucket::new::<TestEnv>(None, test.notification_items),
                    SearchHistoryBucket::default(),
                    DismissedEventsBucket::default(),
                ),
            },
            vec![],
            1000,
        );
        TestEnv::run(|| {
            runtime.dispatch(RuntimeAction {
                field: None,
                action: Action::Ctx(ActionCtx::PullNotifications),
            })
        });

        pretty_assertions::assert_eq!(
            runtime.model().unwrap().ctx.notifications.items,
            test.result,
            "Notifications items match"
        );
    }
}

#[test]
fn test_dismiss_notification() {
    #[derive(Model, Clone, Debug)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }

    let _env_lock = TestEnv::reset().expect("Should have exclusive lock to TestEnv");

    let (runtime, rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx::new(
                Profile {
                    ..Default::default()
                },
                LibraryBucket::new(
                    None,
                    vec![
                        LibraryItem {
                            id: "tt1".to_string(),
                            name: "Item 1".to_string(),
                            r#type: "series".to_string(),
                            poster: None,
                            poster_shape: PosterShape::Poster,
                            removed: false,
                            temp: false,
                            ctime: Some(Utc.with_ymd_and_hms(2022, 6, 20, 0, 0, 0).unwrap()),
                            mtime: Utc.with_ymd_and_hms(2022, 6, 20, 0, 0, 0).unwrap(),
                            state: LibraryItemState {
                                last_watched: Some(
                                    Utc.with_ymd_and_hms(2022, 6, 20, 0, 0, 0).unwrap(),
                                ),
                                time_watched: 40 * 60 * 60 * 1000,
                                time_offset: 15,
                                overall_time_watched: 140 * 60 * 60 * 1000,
                                times_watched: 2,
                                flagged_watched: 1,
                                duration: 55 * 60 * 60 * 1000,
                                video_id: Some("tt1:1".into()),
                                watched: None,
                                no_notif: false,
                            },
                            behavior_hints: Default::default(),
                        },
                        LibraryItem {
                            id: "tt2".to_string(),
                            name: "Item 2".to_string(),
                            r#type: "series".to_string(),
                            poster: None,
                            poster_shape: PosterShape::Poster,
                            removed: false,
                            temp: false,
                            ctime: Some(Utc.with_ymd_and_hms(2022, 6, 20, 0, 0, 0).unwrap()),
                            mtime: Utc.with_ymd_and_hms(2022, 6, 20, 0, 0, 0).unwrap(),
                            state: LibraryItemState {
                                last_watched: Some(
                                    Utc.with_ymd_and_hms(2022, 6, 20, 0, 0, 0).unwrap(),
                                ),
                                time_watched: 40 * 60 * 60 * 1000,
                                time_offset: 15,
                                overall_time_watched: 140 * 60 * 60 * 1000,
                                times_watched: 2,
                                flagged_watched: 1,
                                duration: 55 * 60 * 60 * 1000,
                                video_id: Some("tt1:1".into()),
                                watched: None,
                                no_notif: false,
                            },
                            behavior_hints: Default::default(),
                        },
                    ],
                ),
                StreamsBucket::default(),
                ContentSettingsBucket::default(),
                StreamPresetsBucket::default(),
                ServerUrlsBucket::new::<TestEnv>(None),
                NotificationsBucket::new::<TestEnv>(
                    None,
                    vec![
                        NotificationItem {
                            meta_id: "tt1".to_string(),
                            video_id: "tt1:2".to_string(),
                            video_released: Utc.with_ymd_and_hms(2023, 7, 10, 0, 0, 0).unwrap(),
                        },
                        NotificationItem {
                            meta_id: "tt2".to_string(),
                            video_id: "tt2:10".to_string(),
                            video_released: Utc.with_ymd_and_hms(2023, 8, 14, 0, 0, 0).unwrap(),
                        },
                    ],
                ),
                SearchHistoryBucket::default(),
                DismissedEventsBucket::default(),
            ),
        },
        vec![],
        1000,
    );
    let runtime = Arc::new(RwLock::new(runtime));
    // update now to later date than both last_watched
    let expected_last_watched = Utc.with_ymd_and_hms(2023, 8, 14, 0, 0, 0).unwrap();
    *NOW.write().unwrap() = expected_last_watched;

    TestEnv::run_with_runtime(
        rx,
        runtime.clone(),
        enclose!((runtime) move || {
            let runtime = runtime.read().unwrap();
            runtime.dispatch(RuntimeAction {
                field: None,
                action: Action::Ctx(ActionCtx::DismissNotificationItem("tt1".into())),
            })
        }),
    );
    let events = EVENTS.read().unwrap();
    assert_eq!(events.len(), 5);

    let events = events
        .iter()
        .map(|event| {
            event
                .downcast_ref::<RuntimeEvent<TestEnv, TestModel>>()
                .unwrap()
        })
        .collect::<Vec<_>>();

    assert_matches!(
        events[0],
        RuntimeEvent::NewState(fields, model) if fields.len() == 1 && *fields.first().unwrap() == TestModelField::Ctx && model.ctx.notifications.items.len() == 1,
        "We should have notifications for 1 LibraryItem ids"
    );
    assert_matches!(
        events[1],
        RuntimeEvent::NewState(fields, model) if fields.len() == 1 && *fields.first().unwrap() == TestModelField::Ctx && model.ctx.notifications.items.len() == 1,
        "We should have notifications for 1 LibraryItem ids"
    );

    assert_matches!(
        events[2],
        RuntimeEvent::CoreEvent(crate::runtime::msg::Event::NotificationsDismissed {
            id
        }) if id == "tt1"
    );
    assert_matches!(
        events[3],
        RuntimeEvent::CoreEvent(crate::runtime::msg::Event::NotificationsPushedToStorage {
            ids
        }) if ids == &["tt2".to_string()]
    );
    assert_matches!(
        events[4],
        RuntimeEvent::CoreEvent(Event::LibraryItemsPushedToStorage { ids }) if ids == &["tt1".to_string()],
        "LibraryItem should be pushed to storage"
    );

    let states = STATES.read().unwrap();
    let states = states
        .iter()
        .map(|state| state.downcast_ref::<TestModel>().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(3, states.len());

    // state 0 - we have both notifs.
    {
        let notification_items = &states[0].ctx.notifications.items;
        assert_eq!(
            2,
            notification_items.len(),
            "Should have both notifications"
        );
    }

    // state 1 - we have only the remaining notification after we've dismissed the other
    {
        let notification_items = &states[1].ctx.notifications.items;
        assert_eq!(
            1,
            notification_items.len(),
            "Should have single notification"
        );

        let notification_library_item = notification_items
            .get("tt2")
            .expect("Should have notification");
        assert!(
            notification_library_item.get("tt2:10").is_some(),
            "Should have notification"
        );
    }

    // state 2 - `LibraryItem.state.last_watched` of the dismissed item's notifications should be updated too
    // by the `UpdateLibraryItem`
    {
        assert_eq!(
            Some(expected_last_watched),
            states[2]
                .ctx
                .library
                .items
                .get("tt1")
                .unwrap()
                .state
                .last_watched
        );
    }
}

fn series_addon() -> Descriptor {
    Descriptor {
        manifest: Manifest {
            id: "addon_1".to_owned(),
            version: Version::new(0, 0, 1),
            name: "Addon 1".to_owned(),
            contact_email: None,
            description: None,
            logo: None,
            background: None,
            types: vec!["series".into()],
            resources: vec![CATALOG_RESOURCE_NAME.into(), "meta".into(), "stream".into()],
            id_prefixes: Some(vec!["tt".to_owned()]),
            catalogs: vec![ManifestCatalog {
                id: "lastVideosIds".to_owned(),
                r#type: "series".to_owned(),
                name: None,
                extra: ManifestExtra::Full {
                    props: vec![LAST_VIDEOS_IDS_EXTRA_PROP.to_owned()],
                },
            }],
            addon_catalogs: vec![],
            behavior_hints: Default::default(),
        },
        transport_url: Url::parse("https://addon_1.com/manifest.json").unwrap(),
        flags: Default::default(),
    }
}

fn series_meta_item() -> MetaItem {
    let video = |episode: u32, y: i32, m: u32, d: u32| Video {
        id: format!("tt1:1:{episode}"),
        title: format!("ep{episode}"),
        released: Some(Utc.with_ymd_and_hms(y, m, d, 0, 0, 0).unwrap()),
        overview: None,
        thumbnail: None,
        streams: vec![],
        series_info: Some(SeriesInfo { season: 1, episode }),
        epg_info: None,
        trailer_streams: vec![],
    };

    MetaItem {
        preview: MetaItemPreview {
            id: "tt1".to_owned(),
            name: "Show".to_owned(),
            r#type: "series".to_owned(),
            poster: None,
            background: None,
            logo: None,
            description: None,
            release_info: None,
            runtime: None,
            released: None,
            poster_shape: PosterShape::default(),
            links: vec![],
            trailer_streams: vec![],
            behavior_hints: Default::default(),
        },
        videos: vec![
            video(4, 2019, 12, 20),
            video(5, 2020, 1, 1),
            video(6, 2020, 1, 5),
            video(7, 2020, 1, 15),
            video(8, 2020, 1, 20),
        ],
    }
}

fn series_fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
    let meta_item = series_meta_item();
    match request {
        Request { url, method, .. }
            if url == "https://addon_1.com/catalog/series/lastVideosIds/lastVideosIds=tt1.json"
                && method == "GET" =>
        {
            future::ok(Box::new(ResourceResponse::MetasDetailed {
                metas_detailed: vec![meta_item],
            }) as Box<dyn Any + Send>)
            .boxed_env()
        }
        Request { url, method, .. }
            if url == "https://addon_1.com/meta/series/tt1.json" && method == "GET" =>
        {
            future::ok(Box::new(ResourceResponse::Meta { meta: meta_item }) as Box<dyn Any + Send>)
                .boxed_env()
        }
        Request { url, method, .. }
            if url.starts_with("https://addon_1.com/stream/series/tt1%3A1%3A")
                && method == "GET" =>
        {
            future::ok(
                Box::new(ResourceResponse::Streams { streams: vec![] }) as Box<dyn Any + Send>
            )
            .boxed_env()
        }
        _ => default_fetch_handler(request),
    }
}

#[test]
fn test_rewatching_older_episode_preserves_notification_and_continue_watching_badge() {
    #[derive(Model, Clone, Debug)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
        player: Player,
        continue_watching_preview: ContinueWatchingPreview,
    }

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(series_fetch_handler);
    *NOW.write().unwrap() = Utc.with_ymd_and_hms(2020, 1, 10, 10, 30, 0).unwrap();

    let ep5_watched_at = Utc.with_ymd_and_hms(2020, 1, 1, 20, 0, 0).unwrap();
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx::new(
                Profile {
                    addons: vec![series_addon()],
                    ..Default::default()
                },
                LibraryBucket::new(
                    None,
                    vec![LibraryItem {
                        id: "tt1".to_owned(),
                        name: "Show".to_owned(),
                        r#type: "series".to_owned(),
                        poster: None,
                        poster_shape: PosterShape::Poster,
                        removed: false,
                        temp: false,
                        ctime: Some(Utc.with_ymd_and_hms(2019, 12, 21, 0, 0, 0).unwrap()),
                        mtime: ep5_watched_at,
                        state: LibraryItemState {
                            watched: Some("tt1:1:5:2:eJxjAgAAAwAD".parse().unwrap()),
                            time_watched: 1000,
                            overall_time_watched: 15 * 60 * 1000 + 1,
                            last_watched: Some(ep5_watched_at),
                            times_watched: 5,
                            flagged_watched: 1,
                            time_offset: 0,
                            duration: 101,
                            video_id: Some("tt1:1:5".to_owned()),
                            no_notif: false,
                        },
                        behavior_hints: Default::default(),
                    }],
                ),
                StreamsBucket::default(),
                ContentSettingsBucket::default(),
                StreamPresetsBucket::default(),
                ServerUrlsBucket::new::<TestEnv>(None),
                NotificationsBucket::new::<TestEnv>(None, vec![]),
                SearchHistoryBucket::default(),
                DismissedEventsBucket::default(),
            ),
            player: Default::default(),
            continue_watching_preview: Default::default(),
        },
        vec![],
        1000,
    );

    let pull_notifications = || {
        TestEnv::run(|| {
            runtime.dispatch(RuntimeAction {
                field: None,
                action: Action::Ctx(ActionCtx::PullNotifications),
            });
        });
    };
    let badge_count = || {
        runtime
            .model()
            .unwrap()
            .continue_watching_preview
            .items
            .iter()
            .find(|item| item.library_item.id == "tt1")
            .map(|item| item.notifications)
            .unwrap_or_default()
    };
    let play = |episode: &str| {
        TestEnv::run(|| {
            runtime.dispatch(RuntimeAction {
                field: None,
                action: Action::Load(ActionLoad::Player(Box::new(PlayerSelected {
                    stream: Stream {
                        source: StreamSource::Url {
                            url: Url::parse("https://example.com/stream.mp4").unwrap(),
                        },
                        name: None,
                        description: None,
                        thumbnail: None,
                        subtitles: vec![],
                        behavior_hints: Default::default(),
                    },
                    meta_request: Some(ResourceRequest {
                        base: Url::parse("https://addon_1.com/manifest.json").unwrap(),
                        path: ResourcePath {
                            id: "tt1".to_owned(),
                            resource: "meta".to_owned(),
                            r#type: "series".to_owned(),
                            extra: vec![],
                        },
                    }),
                    stream_request: Some(ResourceRequest {
                        base: Url::parse("https://addon_1.com/manifest.json").unwrap(),
                        path: ResourcePath {
                            resource: "stream".to_owned(),
                            r#type: "series".to_owned(),
                            id: episode.to_owned(),
                            extra: vec![],
                        },
                    }),
                    subtitles_path: None,
                }))),
            });
        });
    };
    let finish = || {
        TestEnv::run(|| {
            runtime.dispatch(RuntimeAction {
                field: None,
                action: Action::Player(ActionPlayer::Seek {
                    time: 10,
                    duration: 100,
                    device: "macos".to_owned(),
                }),
            });
            for time in [10, 95] {
                runtime.dispatch(RuntimeAction {
                    field: None,
                    action: Action::Player(ActionPlayer::TimeChanged {
                        time,
                        duration: 100,
                        device: "macos".to_owned(),
                    }),
                });
            }
            runtime.dispatch(RuntimeAction {
                field: None,
                action: Action::Unload,
            });
        });
    };

    pull_notifications();
    assert_eq!(badge_count(), 1, "Episode 6 should produce a +1 badge");

    // Replaying older episode 5 must keep episode 6's notification and cutoff intact.
    play("tt1:1:5");
    assert_eq!(
        badge_count(),
        1,
        "Opening episode 5 keeps the episode 6 alert"
    );
    finish();
    assert_eq!(
        badge_count(),
        1,
        "Finishing a rewatch of episode 5 keeps the episode 6 alert"
    );
    assert_eq!(
        runtime.model().unwrap().ctx.library.items["tt1"]
            .state
            .last_watched,
        Some(ep5_watched_at),
        "Rewatching episode 5 preserves the last_watched cutoff"
    );

    // A later pull (and any synced device reading last_watched) must keep episode 6 notified.
    *NOW.write().unwrap() = Utc.with_ymd_and_hms(2020, 1, 10, 18, 0, 0).unwrap();
    pull_notifications();
    assert_eq!(
        badge_count(),
        1,
        "Episode 6 remains notified after pulling notifications again"
    );

    // Playing episode 6 clears the alert and advances last_watched.
    play("tt1:1:6");
    assert_eq!(badge_count(), 0, "Opening episode 6 clears its alert");
    finish();
    assert_eq!(
        runtime.model().unwrap().ctx.library.items["tt1"]
            .state
            .last_watched,
        Some(TestEnv::now()),
        "Watching episode 6 advances last_watched"
    );

    // Episode 7 releases later and produces a fresh alert; explicit dismissal updates last_watched.
    *NOW.write().unwrap() = Utc.with_ymd_and_hms(2020, 1, 16, 0, 0, 0).unwrap();
    pull_notifications();
    assert_eq!(badge_count(), 1, "Episode 7 counts after it releases");

    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::DismissNotificationItem("tt1".to_owned())),
        });
    });
    assert_eq!(badge_count(), 0);
    assert_eq!(
        runtime.model().unwrap().ctx.library.items["tt1"]
            .state
            .last_watched,
        Some(TestEnv::now()),
        "Explicit dismissal advances last_watched so it survives sync"
    );

    *NOW.write().unwrap() = Utc.with_ymd_and_hms(2020, 1, 17, 0, 0, 0).unwrap();
    pull_notifications();
    assert_eq!(
        badge_count(),
        0,
        "Dismissed alert stays dismissed after refresh"
    );

    // Episode 8 releases later; disabling and re-enabling notifications keeps it dismissed.
    *NOW.write().unwrap() = Utc.with_ymd_and_hms(2020, 1, 21, 0, 0, 0).unwrap();
    pull_notifications();
    assert_eq!(badge_count(), 1, "Episode 8 counts after it releases");

    let set_notifications_disabled = |disabled| {
        TestEnv::run(|| {
            runtime.dispatch(RuntimeAction {
                field: None,
                action: Action::Ctx(ActionCtx::ToggleLibraryItemNotifications(
                    "tt1".to_owned(),
                    disabled,
                )),
            });
        });
    };
    set_notifications_disabled(true);
    assert_eq!(badge_count(), 0, "Disabling notifications clears the alert");
    assert_eq!(
        runtime.model().unwrap().ctx.library.items["tt1"]
            .state
            .last_watched,
        Some(TestEnv::now())
    );

    set_notifications_disabled(false);
    assert_eq!(
        badge_count(),
        0,
        "Re-enabling notifications keeps the alert dismissed"
    );
}

#[test]
fn test_mark_series_and_video_as_watched_dismisses_notifications_and_keeps_old_dismissals() {
    #[derive(Model, Clone, Debug)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
        meta_details: MetaDetails,
        continue_watching_preview: ContinueWatchingPreview,
    }

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(series_fetch_handler);
    *NOW.write().unwrap() = Utc.with_ymd_and_hms(2020, 1, 18, 0, 0, 0).unwrap();

    // Episode 5 is the last watched episode in the bitfield, while last_watched was
    // previously bumped to Jan 8 (e.g. from an earlier dismissal of episode 6).
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx::new(
                Profile {
                    addons: vec![series_addon()],
                    ..Default::default()
                },
                LibraryBucket::new(
                    None,
                    vec![LibraryItem {
                        id: "tt1".to_owned(),
                        name: "Show".to_owned(),
                        r#type: "series".to_owned(),
                        poster: None,
                        poster_shape: PosterShape::Poster,
                        removed: false,
                        temp: false,
                        ctime: Some(Utc.with_ymd_and_hms(2019, 12, 21, 0, 0, 0).unwrap()),
                        mtime: Utc.with_ymd_and_hms(2020, 1, 8, 0, 0, 0).unwrap(),
                        state: LibraryItemState {
                            watched: Some("tt1:1:5:2:eJxjAgAAAwAD".parse().unwrap()),
                            time_watched: 1000,
                            overall_time_watched: 15 * 60 * 1000 + 1,
                            last_watched: Some(Utc.with_ymd_and_hms(2020, 1, 8, 0, 0, 0).unwrap()),
                            times_watched: 5,
                            flagged_watched: 1,
                            time_offset: 0,
                            duration: 101,
                            video_id: Some("tt1:1:5".to_owned()),
                            no_notif: false,
                        },
                        behavior_hints: Default::default(),
                    }],
                ),
                StreamsBucket::default(),
                ContentSettingsBucket::default(),
                StreamPresetsBucket::default(),
                ServerUrlsBucket::new::<TestEnv>(None),
                NotificationsBucket::new::<TestEnv>(None, vec![]),
                SearchHistoryBucket::default(),
                DismissedEventsBucket::default(),
            ),
            meta_details: Default::default(),
            continue_watching_preview: Default::default(),
        },
        vec![],
        1000,
    );

    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::PullNotifications),
        });
    });
    let notifs = runtime
        .model()
        .unwrap()
        .ctx
        .notifications
        .items
        .get("tt1")
        .cloned()
        .unwrap();
    assert_eq!(
        notifs.len(),
        1,
        "Previously dismissed episode 6 must not resurrect"
    );
    assert!(notifs.contains_key("tt1:1:7"));

    // Advance to Jan 21 so episode 8 is also released (ep7 + ep8 = 2 notifications).
    *NOW.write().unwrap() = Utc.with_ymd_and_hms(2020, 1, 21, 0, 0, 0).unwrap();
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::PullNotifications),
        });
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Load(ActionLoad::MetaDetails(MetaDetailsSelected {
                meta_path: ResourcePath {
                    resource: "meta".to_owned(),
                    r#type: "series".to_owned(),
                    id: "tt1".to_owned(),
                    extra: vec![],
                },
                stream_path: None,
                guess_stream: false,
            })),
        });
    });
    assert_eq!(
        runtime.model().unwrap().ctx.notifications.items["tt1"].len(),
        2
    );

    // Marking episode 7 as watched clears episode 7 immediately and keeps episode 8.
    let ep7 = series_meta_item()
        .videos
        .into_iter()
        .find(|v| v.id == "tt1:1:7")
        .unwrap();
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::MetaDetails(ActionMetaDetails::MarkVideoAsWatched(ep7, true)),
        });
    });
    let notifs = runtime.model().unwrap().ctx.notifications.items["tt1"].clone();
    assert_eq!(notifs.len(), 1);
    assert!(notifs.contains_key("tt1:1:8"));

    // Marking the whole series as watched clears remaining notifications immediately and persistently.
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::LibraryItemMarkAsWatched {
                id: "tt1".to_owned(),
                is_watched: true,
            }),
        });
    });
    assert!(
        !runtime
            .model()
            .unwrap()
            .ctx
            .notifications
            .items
            .contains_key("tt1"),
        "Marking the series watched must dismiss its notifications"
    );

    *NOW.write().unwrap() = Utc.with_ymd_and_hms(2020, 1, 22, 0, 0, 0).unwrap();
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::PullNotifications),
        });
    });
    assert!(
        !runtime
            .model()
            .unwrap()
            .ctx
            .notifications
            .items
            .contains_key("tt1"),
        "Series-watched dismissal must stay dismissed on refresh"
    );
}

#[test]
fn test_rewatching_older_episode_before_pull_notifications_preserves_cutoff() {
    #[derive(Model, Clone, Debug)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
        player: Player,
    }

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(series_fetch_handler);
    *NOW.write().unwrap() = Utc.with_ymd_and_hms(2020, 1, 10, 10, 30, 0).unwrap();

    let ep5_watched_at = Utc.with_ymd_and_hms(2020, 1, 1, 20, 0, 0).unwrap();
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx::new(
                Profile {
                    addons: vec![series_addon()],
                    ..Default::default()
                },
                LibraryBucket::new(
                    None,
                    vec![LibraryItem {
                        id: "tt1".to_owned(),
                        name: "Show".to_owned(),
                        r#type: "series".to_owned(),
                        poster: None,
                        poster_shape: PosterShape::Poster,
                        removed: false,
                        temp: false,
                        ctime: Some(Utc.with_ymd_and_hms(2019, 12, 21, 0, 0, 0).unwrap()),
                        mtime: ep5_watched_at,
                        state: LibraryItemState {
                            watched: Some("tt1:1:5:2:eJxjAgAAAwAD".parse().unwrap()),
                            time_watched: 1000,
                            overall_time_watched: 15 * 60 * 1000 + 1,
                            last_watched: Some(ep5_watched_at),
                            times_watched: 5,
                            flagged_watched: 1,
                            time_offset: 0,
                            duration: 101,
                            video_id: Some("tt1:1:5".to_owned()),
                            no_notif: false,
                        },
                        behavior_hints: Default::default(),
                    }],
                ),
                StreamsBucket::default(),
                ContentSettingsBucket::default(),
                StreamPresetsBucket::default(),
                ServerUrlsBucket::new::<TestEnv>(None),
                NotificationsBucket::new::<TestEnv>(None, vec![]),
                SearchHistoryBucket::default(),
                DismissedEventsBucket::default(),
            ),
            player: Default::default(),
        },
        vec![],
        1000,
    );

    // Replay episode 5 before PullNotifications has ever run.
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Load(ActionLoad::Player(Box::new(PlayerSelected {
                stream: Stream {
                    source: StreamSource::Url {
                        url: Url::parse("https://example.com/stream.mp4").unwrap(),
                    },
                    name: None,
                    description: None,
                    thumbnail: None,
                    subtitles: vec![],
                    behavior_hints: Default::default(),
                },
                meta_request: Some(ResourceRequest {
                    base: Url::parse("https://addon_1.com/manifest.json").unwrap(),
                    path: ResourcePath {
                        id: "tt1".to_owned(),
                        resource: "meta".to_owned(),
                        r#type: "series".to_owned(),
                        extra: vec![],
                    },
                }),
                stream_request: Some(ResourceRequest {
                    base: Url::parse("https://addon_1.com/manifest.json").unwrap(),
                    path: ResourcePath {
                        resource: "stream".to_owned(),
                        r#type: "series".to_owned(),
                        id: "tt1:1:5".to_owned(),
                        extra: vec![],
                    },
                }),
                subtitles_path: None,
            }))),
        });
    });
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Player(ActionPlayer::TimeChanged {
                time: 50,
                duration: 100,
                device: "macos".to_owned(),
            }),
        });
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Unload,
        });
    });

    assert_eq!(
        runtime.model().unwrap().ctx.library.items["tt1"]
            .state
            .last_watched,
        Some(ep5_watched_at)
    );

    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::PullNotifications),
        });
    });
    let notifs = runtime
        .model()
        .unwrap()
        .ctx
        .notifications
        .items
        .get("tt1")
        .cloned()
        .unwrap();
    assert_eq!(notifs.len(), 1);
    assert!(notifs.contains_key("tt1:1:6"));
}

#[test]
fn test_external_player_rewatch_preserves_notification_and_new_episode_clears_it() {
    #[derive(Model, Clone, Debug)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
        meta_details: MetaDetails,
    }

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(series_fetch_handler);
    *NOW.write().unwrap() = Utc.with_ymd_and_hms(2020, 1, 10, 10, 30, 0).unwrap();

    let ep5_watched_at = Utc.with_ymd_and_hms(2020, 1, 1, 20, 0, 0).unwrap();
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx::new(
                Profile {
                    addons: vec![series_addon()],
                    ..Default::default()
                },
                LibraryBucket::new(
                    None,
                    vec![LibraryItem {
                        id: "tt1".to_owned(),
                        name: "Show".to_owned(),
                        r#type: "series".to_owned(),
                        poster: None,
                        poster_shape: PosterShape::Poster,
                        removed: false,
                        temp: false,
                        ctime: Some(Utc.with_ymd_and_hms(2019, 12, 21, 0, 0, 0).unwrap()),
                        mtime: ep5_watched_at,
                        state: LibraryItemState {
                            watched: Some("tt1:1:5:2:eJxjAgAAAwAD".parse().unwrap()),
                            time_watched: 1000,
                            overall_time_watched: 15 * 60 * 1000 + 1,
                            last_watched: Some(ep5_watched_at),
                            times_watched: 5,
                            flagged_watched: 1,
                            time_offset: 10,
                            duration: 100,
                            video_id: Some("tt1:1:5".to_owned()),
                            no_notif: false,
                        },
                        behavior_hints: Default::default(),
                    }],
                ),
                StreamsBucket::default(),
                ContentSettingsBucket::default(),
                StreamPresetsBucket::default(),
                ServerUrlsBucket::new::<TestEnv>(None),
                NotificationsBucket::new::<TestEnv>(None, vec![]),
                SearchHistoryBucket::default(),
                DismissedEventsBucket::default(),
            ),
            meta_details: Default::default(),
        },
        vec![],
        1000,
    );

    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::PullNotifications),
        });
    });
    assert!(runtime.model().unwrap().ctx.notifications.items["tt1"].contains_key("tt1:1:6"));

    // Progress on older episode 5 in an external player preserves episode 6's notification.
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Load(ActionLoad::MetaDetails(MetaDetailsSelected {
                meta_path: ResourcePath {
                    resource: "meta".to_owned(),
                    r#type: "series".to_owned(),
                    id: "tt1".to_owned(),
                    extra: vec![],
                },
                stream_path: Some(ResourcePath {
                    resource: "stream".to_owned(),
                    r#type: "series".to_owned(),
                    id: "tt1:1:5".to_owned(),
                    extra: vec![],
                }),
                guess_stream: false,
            })),
        });
    });
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::MetaDetails(ActionMetaDetails::ExternalPlayerProgressChanged {
                time: 50,
            }),
        });
    });
    assert_eq!(
        runtime.model().unwrap().ctx.library.items["tt1"]
            .state
            .last_watched,
        Some(ep5_watched_at)
    );
    assert!(runtime.model().unwrap().ctx.notifications.items["tt1"].contains_key("tt1:1:6"));

    // Progress on the newly released episode 6 clears the notification and advances last_watched.
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Load(ActionLoad::MetaDetails(MetaDetailsSelected {
                meta_path: ResourcePath {
                    resource: "meta".to_owned(),
                    r#type: "series".to_owned(),
                    id: "tt1".to_owned(),
                    extra: vec![],
                },
                stream_path: Some(ResourcePath {
                    resource: "stream".to_owned(),
                    r#type: "series".to_owned(),
                    id: "tt1:1:6".to_owned(),
                    extra: vec![],
                }),
                guess_stream: false,
            })),
        });
    });
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::MetaDetails(ActionMetaDetails::ExternalPlayerProgressChanged {
                time: 50,
            }),
        });
    });
    assert_eq!(
        runtime.model().unwrap().ctx.library.items["tt1"]
            .state
            .last_watched,
        Some(TestEnv::now())
    );
    assert!(!runtime
        .model()
        .unwrap()
        .ctx
        .notifications
        .items
        .contains_key("tt1"));
}
