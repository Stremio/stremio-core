use std::any::Any;

use chrono::{Duration, FixedOffset, TimeZone, Utc};
use futures::future;
use stremio_derive::Model;
use url::Url;

use crate::{
    constants::{CALENDAR_IDS_EXTRA_PROP, CATALOG_RESOURCE_NAME},
    models::{
        calendar::{Calendar, YearMonthDate},
        ctx::Ctx,
    },
    runtime::{
        msg::{Action, ActionCtx, ActionLoad},
        Env, EnvFutureExt, Runtime, RuntimeAction, TryEnvFuture,
    },
    types::{
        addon::{
            Descriptor, ExtraProp, Manifest, ManifestCatalog, ManifestExtra, OptionsLimit,
            ResourceResponse,
        },
        library::{LibraryBucket, LibraryItem},
        profile::Profile,
        resource::{MetaItem, MetaItemPreview, SeriesInfo, Video},
    },
    unit_tests::{
        default_fetch_handler, Request, TestEnv, FETCH_HANDLER, LOCAL_TIMEZONE_OFFSET, NOW,
        REQUESTS,
    },
};

fn library_item(id: &str, r#type: &str) -> LibraryItem {
    LibraryItem {
        id: id.to_string(),
        r#type: r#type.to_string(),
        removed: false,
        temp: false,
        name: Default::default(),
        poster: Default::default(),
        poster_shape: Default::default(),
        ctime: Some(TestEnv::now()),
        mtime: TestEnv::now(),
        state: Default::default(),
        behavior_hints: Default::default(),
    }
}

fn meta_item(id: &str, r#type: &str) -> MetaItem {
    MetaItem {
        preview: MetaItemPreview {
            id: id.to_string(),
            r#type: r#type.to_string(),
            ..MetaItemPreview::default()
        },
        videos: vec![Video {
            id: format!("{id}:1:2").to_owned(),
            released: Some(Utc.with_ymd_and_hms(2024, 1, 1, 0, 0, 0).unwrap()),
            series_info: Some(SeriesInfo {
                season: 1,
                episode: 2,
            }),
            ..Video::default()
        }],
    }
}

#[test]
fn calendar_load_and_library_changes() {
    #[derive(Model, Clone, Debug)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
        calendar: Calendar,
    }

    let addon = Descriptor {
        transport_url: Url::parse("https://addon/manifest.json").unwrap(),
        flags: Default::default(),
        manifest: Manifest {
            id: "addon".to_owned(),
            types: vec!["series".into()],
            resources: vec![CATALOG_RESOURCE_NAME.into()],
            catalogs: vec![ManifestCatalog {
                id: "calendarVideosIds".to_owned(),
                r#type: "series".to_owned(),
                name: Some("calendar-videos".to_string()),
                extra: ManifestExtra::Full {
                    props: vec![CALENDAR_IDS_EXTRA_PROP.to_owned()],
                },
            }],
            ..Default::default()
        },
    };

    fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        match request {
            Request { url, method, .. }
                if url
                    == "https://addon/catalog/series/calendarVideosIds/calendarVideosIds=tt1.json"
                    && method == "GET" =>
            {
                future::ok(Box::new(ResourceResponse::MetasDetailed {
                    metas_detailed: vec![meta_item("tt1", "series")],
                }) as Box<dyn Any + Send>)
                .boxed_env()
            }
            _ => default_fetch_handler(request),
        }
    }

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");

    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);
    *NOW.write().unwrap() = Utc.with_ymd_and_hms(2024, 2, 1, 1, 0, 0).unwrap();
    *LOCAL_TIMEZONE_OFFSET.write().unwrap() = FixedOffset::west_opt(5 * 60 * 60).unwrap();

    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile: Profile {
                    addons: vec![addon],
                    ..Default::default()
                },
                library: LibraryBucket::new(None, vec![library_item("tt1", "series")]),
                ..Default::default()
            },
            calendar: Default::default(),
        },
        vec![],
        1000,
    );

    let dispatch = |action| {
        TestEnv::run(|| {
            runtime.dispatch(RuntimeAction {
                field: None,
                action,
            });
        });
    };
    dispatch(Action::Load(ActionLoad::Calendar(None)));

    assert_eq!(
        REQUESTS.read().unwrap().len(),
        1,
        "should have sent a request"
    );

    assert_eq!(
        runtime.model().unwrap().calendar.selected,
        Some(YearMonthDate {
            month: 1,
            year: 2024,
        }),
        "should select the local month"
    );

    assert_eq!(
        runtime.model().unwrap().calendar.month_info.today,
        Some(31),
        "should use the local day"
    );

    assert_eq!(
        runtime.model().unwrap().calendar.items[0].items.len(),
        1,
        "should have a calendar item"
    );

    dispatch(Action::Ctx(ActionCtx::RemoveFromLibrary("tt1".to_owned())));
    assert!(
        runtime.model().unwrap().calendar.items[0].items.is_empty(),
        "removing a show should clear its episodes from the open calendar"
    );
    assert_eq!(REQUESTS.read().unwrap().len(), 1);

    dispatch(Action::Ctx(ActionCtx::AddToLibrary(
        meta_item("tt1", "series").preview,
    )));
    assert_eq!(runtime.model().unwrap().calendar.items[0].items.len(), 1);
    assert_eq!(REQUESTS.read().unwrap().len(), 2);

    dispatch(Action::Load(ActionLoad::Calendar(None)));
    assert_eq!(REQUESTS.read().unwrap().len(), 2);
}

#[test]
fn calendar_requests_all_series() {
    #[derive(Model, Clone, Debug)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
        calendar: Calendar,
    }

    fn addon(name: &str, options_limit: usize) -> Descriptor {
        Descriptor {
            transport_url: Url::parse(&format!("https://{name}/manifest.json")).unwrap(),
            flags: Default::default(),
            manifest: Manifest {
                id: name.to_owned(),
                types: vec!["movie".into(), "series".into()],
                resources: vec![CATALOG_RESOURCE_NAME.into()],
                catalogs: vec![ManifestCatalog {
                    id: "calendar-videos".to_owned(),
                    r#type: "series".to_owned(),
                    name: None,
                    extra: ManifestExtra::Full {
                        props: vec![ExtraProp {
                            options_limit: OptionsLimit(options_limit),
                            ..CALENDAR_IDS_EXTRA_PROP.to_owned()
                        }],
                    },
                }],
                ..Default::default()
            },
        }
    }

    fn url_ids(url: &str) -> Vec<String> {
        let (_, ids) = url.split_once("calendarVideosIds=").unwrap();
        ids.trim_end_matches(".json")
            .split("%2C")
            .map(ToOwned::to_owned)
            .collect()
    }

    fn requested_ids(addon: &str) -> Vec<Vec<String>> {
        REQUESTS
            .read()
            .unwrap()
            .iter()
            .filter(|request| request.url.starts_with(&format!("https://{addon}/")))
            .map(|request| url_ids(&request.url))
            .collect()
    }

    fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        let metas_detailed = url_ids(&request.url)
            .iter()
            .map(|id| meta_item(id, "series"))
            .collect();
        future::ok(
            Box::new(ResourceResponse::MetasDetailed { metas_detailed }) as Box<dyn Any + Send>
        )
        .boxed_env()
    }

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");

    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);
    *NOW.write().unwrap() = Utc.with_ymd_and_hms(2024, 1, 15, 0, 0, 0).unwrap();

    // `tt249` is the last watched series
    let series = (0..250)
        .map(|index| LibraryItem {
            mtime: TestEnv::now() - Duration::days(250 - index),
            ..library_item(&format!("tt{index:03}"), "series")
        })
        .collect::<Vec<_>>();
    let series_ids = series
        .iter()
        .map(|library_item| library_item.id.to_owned())
        .collect::<Vec<_>>();
    let movies = (250..400).map(|index| library_item(&format!("tt{index}"), "movie"));

    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile: Profile {
                    addons: vec![addon("addon", 100), addon("limited-addon", 20)],
                    ..Default::default()
                },
                library: LibraryBucket::new(None, series.into_iter().chain(movies).collect()),
                ..Default::default()
            },
            calendar: Default::default(),
        },
        vec![],
        1000,
    );

    let dispatch = |action| {
        TestEnv::run(|| {
            runtime.dispatch(RuntimeAction {
                field: None,
                action,
            });
        });
    };
    dispatch(Action::Load(ActionLoad::Calendar(None)));

    let requested = requested_ids("addon");
    assert_eq!(
        requested.iter().map(Vec::len).collect::<Vec<_>>(),
        vec![100, 100, 50],
        "should split the series by the limit"
    );
    assert_eq!(
        requested.concat(),
        series_ids,
        "should request every series once"
    );

    let limited = requested_ids("limited-addon");
    assert!(
        limited.iter().all(|ids| ids.len() == 20),
        "should respect the limit of the addon"
    );
    assert!(
        series_ids[230..]
            .iter()
            .all(|id| limited.concat().contains(id)),
        "should request the last watched series"
    );
    assert_eq!(
        runtime.model().unwrap().calendar.items[0].items.len(),
        requested.concat().len() + limited.concat().len(),
        "should have the calendar items of all requests"
    );

    dispatch(Action::Ctx(ActionCtx::LibraryItemMarkAsWatched {
        id: "tt000".to_owned(),
        is_watched: true,
    }));
    assert_eq!(
        requested_ids("addon").len(),
        3,
        "updating an item should not send the requests again"
    );
}
