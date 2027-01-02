use std::any::Any;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::constants::LIBRARY_RECENT_STORAGE_KEY;
use crate::models::ctx::Ctx;
use crate::models::profiles_manager::ProfilesManager;
use crate::runtime::msg::{Action, ActionCtx, ActionProfilesManager, ImportAccountTarget};
use crate::runtime::{EnvError, EnvFutureExt, Runtime, RuntimeAction, TryEnvFuture};
use crate::types::api::{
    APIResult, AuthRequest, AuthResponse, AuthenticateProfileResponse, ImportAccountCounts,
    ImportAccountResponse, LibraryItemModified, LibraryItemsResponse, SuccessResponse,
};
use crate::types::library::{LibraryBucket, LibraryItem};
use crate::types::profile::{Auth, AuthKey, Profile, User};
use crate::types::True;
use crate::unit_tests::{
    auth_fixture, ctx_fixture, default_fetch_handler, Request, TestEnv, FETCH_HANDLER, REQUESTS,
    STORAGE,
};

use chrono::prelude::TimeZone;
use chrono::{Duration, Utc};
use futures::future;
use once_cell::sync::Lazy;
use serde::Deserialize;
use stremio_derive::Model;

#[test]
fn actionctx_synclibrarywithapi() {
    #[derive(Model, Clone, Default)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let ctx = ctx_fixture(Profile::default(), LibraryBucket::default());
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(TestModel { ctx }, vec![], 1000);
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::SyncLibraryWithAPI),
        })
    });
    assert!(
        REQUESTS.read().unwrap().is_empty(),
        "No requests have been sent"
    );
}

#[test]
fn actionctx_synclibrarywithapi_with_user() {
    #[derive(Model, Clone, Default)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }
    static REMOTE_ONLY_ITEM: Lazy<LibraryItem> = Lazy::new(|| LibraryItem {
        id: "id1".to_owned(),
        r#type: "type".to_owned(),
        name: "name".to_owned(),
        poster: None,
        poster_shape: Default::default(),
        removed: false,
        temp: false,
        ctime: Some(Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap()),
        mtime: Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
        state: Default::default(),
        behavior_hints: Default::default(),
    });
    static LOCAL_NEWER_ITEM: Lazy<LibraryItem> = Lazy::new(|| LibraryItem {
        id: "id2".to_owned(),
        r#type: "type".to_owned(),
        name: "name".to_owned(),
        poster: None,
        poster_shape: Default::default(),
        removed: false,
        temp: false,
        ctime: Some(Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap()),
        mtime: Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
        state: Default::default(),
        behavior_hints: Default::default(),
    });
    static REMOTE_NEWER_ITEM: Lazy<LibraryItem> = Lazy::new(|| LibraryItem {
        id: "id3".to_owned(),
        r#type: "type".to_owned(),
        name: "name".to_owned(),
        poster: None,
        poster_shape: Default::default(),
        removed: false,
        temp: false,
        ctime: Some(Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap()),
        mtime: Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
        state: Default::default(),
        behavior_hints: Default::default(),
    });
    static LOCAL_ONLY_ITEM: Lazy<LibraryItem> = Lazy::new(|| LibraryItem {
        id: "id4".to_owned(),
        r#type: "type".to_owned(),
        name: "name".to_owned(),
        poster: None,
        poster_shape: Default::default(),
        removed: false,
        temp: false,
        ctime: Some(Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap()),
        mtime: Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
        state: Default::default(),
        behavior_hints: Default::default(),
    });
    static LOCAL_OLD_REMOVED_ITEM: Lazy<LibraryItem> = Lazy::new(|| LibraryItem {
        id: "id5".to_owned(),
        r#type: "type".to_owned(),
        name: "name".to_owned(),
        poster: None,
        poster_shape: Default::default(),
        removed: true,
        temp: false,
        ctime: Some(Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap()),
        mtime: Utc::now() - Duration::days(367),
        state: Default::default(),
        behavior_hints: Default::default(),
    });
    static LOCAL_NEW_REMOVED_ITEM: Lazy<LibraryItem> = Lazy::new(|| LibraryItem {
        id: "id6".to_owned(),
        r#type: "type".to_owned(),
        name: "name".to_owned(),
        poster: None,
        poster_shape: Default::default(),
        removed: true,
        temp: false,
        ctime: Some(Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap()),
        mtime: Utc::now() - Duration::days(3),
        state: Default::default(),
        behavior_hints: Default::default(),
    });
    static LOCAL_OTHER_TYPE_ITEM: Lazy<LibraryItem> = Lazy::new(|| LibraryItem {
        id: "id7".to_owned(),
        r#type: "other".to_owned(),
        name: "name".to_owned(),
        poster: None,
        poster_shape: Default::default(),
        removed: false,
        temp: false,
        ctime: Some(Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap()),
        mtime: Utc::now(),
        state: Default::default(),
        behavior_hints: Default::default(),
    });

    fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        match &request {
            Request {
                url, method, body, ..
            } if url == "https://api.strem.io/api/datastoreMeta"
                && method == "POST"
                && body == "{\"authKey\":\"auth_key\",\"collection\":\"libraryItem\"}" =>
            {
                future::ok(Box::new(APIResult::Ok(vec![
                    LibraryItemModified(
                        REMOTE_ONLY_ITEM.id.to_owned(),
                        REMOTE_ONLY_ITEM.mtime.to_owned(),
                    ),
                    LibraryItemModified(
                        LOCAL_NEWER_ITEM.id.to_owned(),
                        LOCAL_NEWER_ITEM.mtime - Duration::days(1),
                    ),
                    LibraryItemModified(
                        REMOTE_NEWER_ITEM.id.to_owned(),
                        REMOTE_NEWER_ITEM.mtime.to_owned(),
                    ),
                ])) as Box<dyn Any + Send>)
                .boxed_env()
            }
            Request {
                url, method, body, ..
            } if url == "https://api.strem.io/api/datastorePut" && method == "POST" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Body {
                    auth_key: AuthKey,
                    collection: String,
                    changes: Vec<LibraryItem>,
                }
                match serde_json::from_str::<Body>(body) {
                    Result::Ok(body)
                        if body.auth_key == AuthKey("auth_key".to_owned())
                            && body.collection == "libraryItem"
                            && body.changes.len() == 3
                            && body.changes.contains(&LOCAL_NEWER_ITEM)
                            && body.changes.contains(&LOCAL_ONLY_ITEM)
                            && body.changes.contains(&LOCAL_NEW_REMOVED_ITEM) =>
                    {
                        future::ok(
                            Box::new(APIResult::Ok(SuccessResponse { success: True {} }))
                                as Box<dyn Any + Send>,
                        )
                        .boxed_env()
                    }
                    _ => default_fetch_handler(request),
                }
            }
            Request {
                url, method, body, ..
            } if url == "https://api.strem.io/api/datastoreGet" && method == "POST" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Body {
                    auth_key: AuthKey,
                    collection: String,
                    all: bool,
                    ids: Vec<String>,
                }
                match serde_json::from_str::<Body>(body) {
                    Result::Ok(body)
                        if body.auth_key == AuthKey("auth_key".to_owned())
                            && body.collection == "libraryItem"
                            && !body.all
                            && body.ids.len() == 2
                            && body.ids.contains(&REMOTE_ONLY_ITEM.id)
                            && body.ids.contains(&REMOTE_NEWER_ITEM.id) =>
                    {
                        future::ok(Box::new(APIResult::Ok(LibraryItemsResponse(vec![
                            REMOTE_ONLY_ITEM.to_owned(),
                            REMOTE_NEWER_ITEM.to_owned(),
                        ]))) as Box<dyn Any + Send>)
                        .boxed_env()
                    }
                    _ => default_fetch_handler(request),
                }
            }
            _ => default_fetch_handler(request),
        }
    }
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: ctx_fixture(
                Profile {
                    auth: Some(auth_fixture()),
                    ..Default::default()
                },
                LibraryBucket {
                    uid: Some("user_id".into()),
                    items: vec![
                        (LOCAL_ONLY_ITEM.id.to_owned(), LOCAL_ONLY_ITEM.to_owned()),
                        (LOCAL_NEWER_ITEM.id.to_owned(), LOCAL_NEWER_ITEM.to_owned()),
                        (
                            REMOTE_NEWER_ITEM.id.to_owned(),
                            LibraryItem {
                                mtime: REMOTE_NEWER_ITEM.mtime - Duration::days(1),
                                ..REMOTE_NEWER_ITEM.to_owned()
                            },
                        ),
                        (
                            LOCAL_OLD_REMOVED_ITEM.id.to_owned(),
                            LOCAL_OLD_REMOVED_ITEM.to_owned(),
                        ),
                        (
                            LOCAL_NEW_REMOVED_ITEM.id.to_owned(),
                            LOCAL_NEW_REMOVED_ITEM.to_owned(),
                        ),
                        (
                            LOCAL_OTHER_TYPE_ITEM.id.to_owned(),
                            LOCAL_OTHER_TYPE_ITEM.to_owned(),
                        ),
                    ]
                    .into_iter()
                    .collect(),
                },
            ),
        },
        vec![],
        1000,
    );
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::SyncLibraryWithAPI),
        })
    });
    assert_eq!(
        runtime.model().unwrap().ctx.library,
        LibraryBucket {
            uid: Some("user_id".into()),
            items: vec![
                (LOCAL_ONLY_ITEM.id.to_owned(), LOCAL_ONLY_ITEM.to_owned()),
                (LOCAL_NEWER_ITEM.id.to_owned(), LOCAL_NEWER_ITEM.to_owned()),
                (
                    REMOTE_NEWER_ITEM.id.to_owned(),
                    REMOTE_NEWER_ITEM.to_owned()
                ),
                (REMOTE_ONLY_ITEM.id.to_owned(), REMOTE_ONLY_ITEM.to_owned()),
                (
                    LOCAL_OLD_REMOVED_ITEM.id.to_owned(),
                    LOCAL_OLD_REMOVED_ITEM.to_owned()
                ),
                (
                    LOCAL_NEW_REMOVED_ITEM.id.to_owned(),
                    LOCAL_NEW_REMOVED_ITEM.to_owned()
                ),
                (
                    LOCAL_OTHER_TYPE_ITEM.id.to_owned(),
                    LOCAL_OTHER_TYPE_ITEM.to_owned(),
                ),
            ]
            .into_iter()
            .collect(),
        },
        "library updated successfully in memory"
    );
    assert_eq!(
        STORAGE
            .read()
            .unwrap()
            .get(LIBRARY_RECENT_STORAGE_KEY)
            .map(|data| serde_json::from_str::<LibraryBucket>(data).unwrap()),
        Some(LibraryBucket::new(
            Some("user_id".into()),
            vec![
                REMOTE_ONLY_ITEM.to_owned(),
                LOCAL_ONLY_ITEM.to_owned(),
                REMOTE_NEWER_ITEM.to_owned(),
                LOCAL_NEWER_ITEM.to_owned(),
                LOCAL_OLD_REMOVED_ITEM.to_owned(),
                LOCAL_NEW_REMOVED_ITEM.to_owned(),
                LOCAL_OTHER_TYPE_ITEM.to_owned(),
            ]
        )),
        "Library recent slot updated successfully in storage"
    );
    assert_eq!(
        REQUESTS.read().unwrap().len(),
        3,
        "Three requests have been sent"
    );
    assert_eq!(
        REQUESTS.read().unwrap().first().unwrap().url,
        "https://api.strem.io/api/datastoreMeta".to_owned(),
        "datastoreMeta request has been sent"
    );
    assert_eq!(
        REQUESTS.read().unwrap().get(1).unwrap().url,
        "https://api.strem.io/api/datastorePut".to_owned(),
        "datastorePut request has been sent"
    );
    assert_eq!(
        REQUESTS.read().unwrap().get(2).unwrap().url,
        "https://api.strem.io/api/datastoreGet".to_owned(),
        "datastoreGet request has been sent"
    );
}

#[test]
fn actionctx_synclibrarywithapi_with_user_empty_library() {
    #[derive(Model, Clone, Default)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }
    fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        match &request {
            Request {
                url, method, body, ..
            } if url == "https://api.strem.io/api/datastoreMeta"
                && method == "POST"
                && body == "{\"authKey\":\"auth_key\",\"collection\":\"libraryItem\"}" =>
            {
                future::ok(Box::new(APIResult::Ok(Vec::<LibraryItemModified>::new()))
                    as Box<dyn Any + Send>)
                .boxed_env()
            }
            _ => default_fetch_handler(request),
        }
    }
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: ctx_fixture(
                Profile {
                    auth: Some(auth_fixture()),
                    ..Default::default()
                },
                LibraryBucket::default(),
            ),
        },
        vec![],
        1000,
    );
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::SyncLibraryWithAPI),
        })
    });
    assert_eq!(
        REQUESTS.read().unwrap().len(),
        1,
        "One request has been sent"
    );
    assert_eq!(
        REQUESTS.read().unwrap().first().unwrap().url,
        "https://api.strem.io/api/datastoreMeta".to_owned(),
        "datastoreMeta request has been sent"
    );
}

fn sync_item(id: &str, mtime: chrono::DateTime<Utc>) -> LibraryItem {
    LibraryItem {
        id: id.to_owned(),
        r#type: "movie".to_owned(),
        name: "name".to_owned(),
        poster: None,
        poster_shape: Default::default(),
        removed: false,
        temp: false,
        ctime: Some(Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap()),
        mtime,
        state: Default::default(),
        behavior_hints: Default::default(),
    }
}

static SINCE_NOW: Lazy<chrono::DateTime<Utc>> =
    Lazy::new(|| Utc.with_ymd_and_hms(2026, 12, 27, 12, 0, 0).unwrap());
// In sync, modified long before the watermark: must never be listed or pushed again
static SINCE_OLD_ITEM: Lazy<LibraryItem> =
    Lazy::new(|| sync_item("old", Utc.with_ymd_and_hms(2024, 1, 1, 0, 0, 0).unwrap()));
// Changed on another device after the first sync
static SINCE_REMOTE_CHANGED: Lazy<LibraryItem> =
    Lazy::new(|| sync_item("remote_changed", *SINCE_NOW + Duration::hours(1)));
// Changed on this device after the first sync (its mtime is set by the change)
static SINCE_LOCAL_CHANGED: Lazy<LibraryItem> =
    Lazy::new(|| sync_item("local_changed", *SINCE_NOW - Duration::days(30)));

fn since_meta_body(body: &str) -> Option<Option<i64>> {
    let body = serde_json::from_str::<serde_json::Value>(body).ok()?;
    if body.get("authKey")? != "auth_key" || body.get("collection")? != "libraryItem" {
        return None;
    }
    Some(
        body.get("since")
            .map(|since| since.as_i64().expect("since is a number")),
    )
}

fn since_put_ids(body: &str) -> Vec<String> {
    #[derive(Deserialize)]
    struct Body {
        changes: Vec<LibraryItem>,
    }
    let mut ids = serde_json::from_str::<Body>(body)
        .unwrap()
        .changes
        .into_iter()
        .map(|item| item.id)
        .collect::<Vec<_>>();
    ids.sort();
    ids
}

fn since_get_response(body: &str) -> TryEnvFuture<Box<dyn Any + Send>> {
    #[derive(Deserialize)]
    struct Body {
        ids: Vec<String>,
    }
    let ids = serde_json::from_str::<Body>(body).unwrap().ids;
    assert_eq!(
        ids,
        vec![SINCE_REMOTE_CHANGED.id.to_owned()],
        "only the remote change is pulled"
    );
    future::ok(Box::new(APIResult::Ok(LibraryItemsResponse(vec![
        SINCE_REMOTE_CHANGED.to_owned(),
    ]))) as Box<dyn Any + Send>)
    .boxed_env()
}

fn since_put_response() -> TryEnvFuture<Box<dyn Any + Send>> {
    future::ok(Box::new(APIResult::Ok(SuccessResponse { success: True {} })) as Box<dyn Any + Send>)
        .boxed_env()
}

fn modified(items: &[&LibraryItem]) -> Vec<LibraryItemModified> {
    items
        .iter()
        .map(|item| LibraryItemModified(item.id.to_owned(), item.mtime))
        .collect()
}

/// Runs a full sync, then an incremental one after changes on both sides.
/// `server_knows_since`: false emulates an API that ignores `since` and lists everything.
fn run_incremental_sync(server_knows_since: bool) {
    #[derive(Model, Clone, Default)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }
    fn fetch_handler_new_server(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        fetch_handler(request, true)
    }
    fn fetch_handler_old_server(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        fetch_handler(request, false)
    }
    fn fetch_handler(
        request: Request,
        server_knows_since: bool,
    ) -> TryEnvFuture<Box<dyn Any + Send>> {
        let remote_changed_before = LibraryItem {
            mtime: *SINCE_NOW - Duration::days(30),
            ..SINCE_REMOTE_CHANGED.to_owned()
        };
        let local_changed_before = SINCE_LOCAL_CHANGED.to_owned();
        match request.url.as_str() {
            "https://api.strem.io/api/datastoreMeta" => {
                let since = since_meta_body(&request.body).expect("valid datastoreMeta body");
                let remote = match since {
                    // Full listing: the first sync, before any change
                    None => modified(&[
                        &SINCE_OLD_ITEM,
                        &remote_changed_before,
                        &local_changed_before,
                    ]),
                    Some(since) => {
                        let all = modified(&[
                            &SINCE_OLD_ITEM,
                            &SINCE_REMOTE_CHANGED,
                            &local_changed_before,
                        ]);
                        if server_knows_since {
                            all.into_iter()
                                .filter(|LibraryItemModified(_, mtime)| {
                                    mtime.timestamp_millis() > since
                                })
                                .collect()
                        } else {
                            all
                        }
                    }
                };
                future::ok(Box::new(APIResult::Ok(remote)) as Box<dyn Any + Send>).boxed_env()
            }
            "https://api.strem.io/api/datastorePut" => {
                assert_eq!(
                    since_put_ids(&request.body),
                    vec![SINCE_LOCAL_CHANGED.id.to_owned()],
                    "only the local change is pushed, not the old library"
                );
                since_put_response()
            }
            "https://api.strem.io/api/datastoreGet" => since_get_response(&request.body),
            _ => default_fetch_handler(request),
        }
    }
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = if server_knows_since {
        Box::new(fetch_handler_new_server)
    } else {
        Box::new(fetch_handler_old_server)
    };
    *crate::unit_tests::NOW.write().unwrap() = *SINCE_NOW;
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: ctx_fixture(
                Profile {
                    auth: Some(auth_fixture()),
                    ..Default::default()
                },
                LibraryBucket::new(
                    Some("user_id".into()),
                    vec![
                        SINCE_OLD_ITEM.to_owned(),
                        LibraryItem {
                            mtime: *SINCE_NOW - Duration::days(30),
                            ..SINCE_REMOTE_CHANGED.to_owned()
                        },
                        SINCE_LOCAL_CHANGED.to_owned(),
                    ],
                ),
            ),
        },
        vec![],
        1000,
    );
    let sync = || {
        TestEnv::run(|| {
            runtime.dispatch(RuntimeAction {
                field: None,
                action: Action::Ctx(ActionCtx::SyncLibraryWithAPI),
            })
        })
    };

    // 1. Full sync, nothing to do: sets the watermark
    sync();
    assert_eq!(REQUESTS.read().unwrap().len(), 1, "only datastoreMeta");
    assert_eq!(
        since_meta_body(&REQUESTS.read().unwrap()[0].body),
        Some(None),
        "the first sync lists the whole library"
    );

    // 2. Changes on both sides, then an incremental sync
    *crate::unit_tests::NOW.write().unwrap() = *SINCE_NOW + Duration::hours(3);
    // A local change: the app pushes it right away (the handler accepts that push, but the
    // remote listing below still shows the old version, as if it had not landed)
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::LibraryItemMarkAsWatched {
                id: SINCE_LOCAL_CHANGED.id.to_owned(),
                is_watched: true,
            }),
        })
    });
    let requests_before_sync = REQUESTS.read().unwrap().len();
    assert_eq!(
        REQUESTS
            .read()
            .unwrap()
            .last()
            .map(|request| request.url.as_str()),
        Some("https://api.strem.io/api/datastorePut"),
        "the local change was pushed right away"
    );
    sync();
    let requests = REQUESTS.read().unwrap().clone();
    let meta = &requests[requests_before_sync];
    assert_eq!(meta.url, "https://api.strem.io/api/datastoreMeta");
    assert_eq!(
        since_meta_body(&meta.body),
        Some(Some(
            (*SINCE_NOW - Duration::days(crate::constants::LIBRARY_SYNC_SINCE_MARGIN_DAYS))
                .timestamp_millis()
        )),
        "the second sync asks only for changes since the watermark minus the margin"
    );
    let urls = requests[requests_before_sync..]
        .iter()
        .map(|request| request.url.as_str())
        .collect::<Vec<_>>();
    assert!(
        urls.contains(&"https://api.strem.io/api/datastoreGet"),
        "the remote change is pulled: {urls:?}"
    );
    // Counted after the immediate push, so this is the sync's own push (the handler checks
    // that it carries only the local change)
    assert_eq!(
        urls.iter()
            .filter(|url| **url == "https://api.strem.io/api/datastorePut")
            .count(),
        1,
        "the sync pushes the local change: {urls:?}"
    );
    assert_eq!(
        runtime
            .model()
            .unwrap()
            .ctx
            .library
            .items
            .get(&SINCE_REMOTE_CHANGED.id),
        Some(&*SINCE_REMOTE_CHANGED),
        "the remote change is in the library"
    );
    assert_eq!(
        runtime
            .model()
            .unwrap()
            .ctx
            .library
            .items
            .get(&SINCE_OLD_ITEM.id),
        Some(&*SINCE_OLD_ITEM),
        "the old item is untouched"
    );
}

#[test]
fn actionctx_synclibrarywithapi_incremental() {
    run_incremental_sync(true);
}

#[test]
fn actionctx_synclibrarywithapi_incremental_old_server() {
    run_incremental_sync(false);
}

#[test]
fn actionctx_synclibrarywithapi_periodic_full_sync() {
    #[derive(Model, Clone, Default)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }
    fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        match request.url.as_str() {
            "https://api.strem.io/api/datastoreMeta" => {
                let since = since_meta_body(&request.body).expect("valid datastoreMeta body");
                let remote = modified(&[&SINCE_OLD_ITEM])
                    .into_iter()
                    .filter(|LibraryItemModified(_, mtime)| {
                        since.is_none_or(|since| mtime.timestamp_millis() > since)
                    })
                    .collect::<Vec<_>>();
                future::ok(Box::new(APIResult::Ok(remote)) as Box<dyn Any + Send>).boxed_env()
            }
            _ => default_fetch_handler(request),
        }
    }
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);
    *crate::unit_tests::NOW.write().unwrap() = *SINCE_NOW;
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: ctx_fixture(
                Profile {
                    auth: Some(auth_fixture()),
                    ..Default::default()
                },
                LibraryBucket::new(Some("user_id".into()), vec![SINCE_OLD_ITEM.to_owned()]),
            ),
        },
        vec![],
        1000,
    );
    let sync_since = |hours_later: i64| {
        *crate::unit_tests::NOW.write().unwrap() = *SINCE_NOW + Duration::hours(hours_later);
        TestEnv::run(|| {
            runtime.dispatch(RuntimeAction {
                field: None,
                action: Action::Ctx(ActionCtx::SyncLibraryWithAPI),
            })
        });
        let requests = REQUESTS.read().unwrap();
        let last = requests.last().unwrap();
        assert_eq!(last.url, "https://api.strem.io/api/datastoreMeta");
        since_meta_body(&last.body).unwrap()
    };
    assert_eq!(sync_since(0), None, "first sync is full");
    assert!(sync_since(1).is_some(), "then incremental");
    assert!(sync_since(23).is_some(), "still incremental within a day");
    assert_eq!(sync_since(25), None, "full again after a day");
    assert!(sync_since(26).is_some(), "and incremental after that");
    assert_eq!(
        REQUESTS.read().unwrap().len(),
        5,
        "only datastoreMeta requests"
    );
}

fn request_auth_key(body: &str) -> String {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|body| body.get("authKey")?.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// A datastoreMeta listing of `items`, filtered by the request's `since` like the API does
fn meta_response(body: &str, items: &[&LibraryItem]) -> TryEnvFuture<Box<dyn Any + Send>> {
    let since = serde_json::from_str::<serde_json::Value>(body)
        .unwrap()
        .get("since")
        .map(|since| since.as_i64().expect("since is a number"));
    let remote = modified(items)
        .into_iter()
        .filter(|LibraryItemModified(_, mtime)| {
            since.is_none_or(|since| mtime.timestamp_millis() > since)
        })
        .collect::<Vec<_>>();
    future::ok(Box::new(APIResult::Ok(remote)) as Box<dyn Any + Send>).boxed_env()
}

/// A datastoreGet response with the requested ones of `items`
fn get_response(body: &str, items: &[&LibraryItem]) -> TryEnvFuture<Box<dyn Any + Send>> {
    #[derive(Deserialize)]
    struct Body {
        ids: Vec<String>,
    }
    let ids = serde_json::from_str::<Body>(body).unwrap().ids;
    let items = items
        .iter()
        .filter(|item| ids.contains(&item.id))
        .map(|item| (*item).to_owned())
        .collect::<Vec<_>>();
    future::ok(Box::new(APIResult::Ok(LibraryItemsResponse(items))) as Box<dyn Any + Send>)
        .boxed_env()
}

/// The `since` of every datastoreMeta request made with `auth_key` from `from` on
fn meta_sinces(auth_key: &str, from: usize) -> Vec<Option<i64>> {
    REQUESTS.read().unwrap()[from..]
        .iter()
        .filter(|request| {
            request.url == "https://api.strem.io/api/datastoreMeta"
                && request_auth_key(&request.body) == auth_key
        })
        .map(|request| {
            serde_json::from_str::<serde_json::Value>(&request.body)
                .unwrap()
                .get("since")
                .map(|since| since.as_i64().unwrap())
        })
        .collect()
}

// Profile B's only item: B's first sync pulls it, so it is not a clean sync and keeps A's
// watermark
static PROFILE_B_ITEM: Lazy<LibraryItem> =
    Lazy::new(|| sync_item("profile_b_item", *SINCE_NOW - Duration::days(30)));

#[test]
fn actionctx_synclibrarywithapi_full_after_switching_back_to_a_profile() {
    #[derive(Model, Clone, Default)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }
    fn user(id: &str) -> User {
        User {
            id: id.into(),
            ..Default::default()
        }
    }
    fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        let is_profile_b = request_auth_key(&request.body) == "key_profile_b";
        match request.url.as_str() {
            "https://api.strem.io/api/premiumPrefs/authenticateProfile" => {
                let id = if request.body.contains("\"profile_b\"") {
                    "profile_b"
                } else {
                    "master_a"
                };
                future::ok(Box::new(APIResult::Ok(AuthenticateProfileResponse {
                    auth_key: AuthKey(format!("key_{id}")),
                    user: user(id),
                })) as Box<dyn Any + Send>)
                .boxed_env()
            }
            "https://api.strem.io/api/getUser" => {
                future::ok(Box::new(APIResult::Ok(user("master_a"))) as Box<dyn Any + Send>)
                    .boxed_env()
            }
            "https://api.strem.io/api/datastoreMeta" if is_profile_b => {
                meta_response(&request.body, &[&PROFILE_B_ITEM])
            }
            "https://api.strem.io/api/datastoreMeta" => {
                meta_response(&request.body, &[&SINCE_OLD_ITEM])
            }
            "https://api.strem.io/api/datastoreGet" if is_profile_b => {
                get_response(&request.body, &[&PROFILE_B_ITEM])
            }
            "https://api.strem.io/api/datastoreGet" => {
                get_response(&request.body, &[&SINCE_OLD_ITEM])
            }
            // Addons, notifications etc. of the switched profile
            _ => future::err(EnvError::Fetch("not handled".to_owned())).boxed_env(),
        }
    }
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);
    *crate::unit_tests::NOW.write().unwrap() = *SINCE_NOW;
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: ctx_fixture(
                Profile {
                    auth: Some(Auth {
                        key: AuthKey("key_master_a".to_owned()),
                        user: user("master_a"),
                    }),
                    ..Default::default()
                },
                LibraryBucket::new(Some("master_a".into()), vec![SINCE_OLD_ITEM.to_owned()]),
            ),
        },
        vec![],
        1000,
    );
    let dispatch = |action: ActionCtx| {
        TestEnv::run(|| {
            runtime.dispatch(RuntimeAction {
                field: None,
                action: Action::Ctx(action),
            })
        })
    };
    let library = || runtime.model().unwrap().ctx.library.to_owned();

    // 1. A syncs cleanly: A's watermark is set
    dispatch(ActionCtx::SyncLibraryWithAPI);
    assert_eq!(meta_sinces("key_master_a", 0), vec![None], "full sync");
    *crate::unit_tests::NOW.write().unwrap() = *SINCE_NOW + Duration::hours(1);
    dispatch(ActionCtx::SyncLibraryWithAPI);
    assert!(
        meta_sinces("key_master_a", 0)[1].is_some(),
        "A's watermark is set"
    );

    // 2. Switch to B: its first sync pulls B's item
    dispatch(ActionCtx::SwitchProfile {
        profile_id: Some("profile_b".into()),
        pin: None,
    });
    assert_eq!(library().uid, Some("profile_b".into()));
    assert_eq!(meta_sinces("key_profile_b", 0), vec![None]);
    assert!(
        library().items.contains_key(&PROFILE_B_ITEM.id),
        "B's first sync pulled its item"
    );

    // 3. Back to A: the library was emptied, so this must be a full sync again
    let requests_before_switch = REQUESTS.read().unwrap().len();
    dispatch(ActionCtx::SwitchProfile {
        profile_id: None,
        pin: None,
    });
    assert_eq!(library().uid, Some("master_a".into()));
    assert_eq!(
        meta_sinces("key_master_a", requests_before_switch),
        vec![None],
        "switching back to A lists A's whole library"
    );
    assert_eq!(
        library().items.get(&SINCE_OLD_ITEM.id),
        Some(&*SINCE_OLD_ITEM),
        "A's older item is back in the library"
    );
}

#[test]
fn actionctx_synclibrarywithapi_full_after_import_into_active_profile() {
    #[derive(Model, Clone, Default)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
        profiles_manager: ProfilesManager,
    }
    // Imported from another account: the import keeps its mtime, long before the watermark
    static IMPORTED_ITEM: Lazy<LibraryItem> = Lazy::new(|| {
        sync_item(
            "imported",
            Utc.with_ymd_and_hms(2023, 1, 1, 0, 0, 0).unwrap(),
        )
    });
    static IMPORTED: AtomicBool = AtomicBool::new(false);
    fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        let items = if IMPORTED.load(Ordering::SeqCst) {
            vec![&*SINCE_OLD_ITEM, &*IMPORTED_ITEM]
        } else {
            vec![&*SINCE_OLD_ITEM]
        };
        match request.url.as_str() {
            "https://api.strem.io/api/login" => future::ok(Box::new(APIResult::Ok(AuthResponse {
                key: AuthKey("source_key".to_owned()),
                user: User::default(),
            })) as Box<dyn Any + Send>)
            .boxed_env(),
            "https://api.strem.io/api/premiumPrefs/importAccount" => {
                IMPORTED.store(true, Ordering::SeqCst);
                future::ok(Box::new(APIResult::Ok(ImportAccountResponse {
                    profile_id: "user_id".into(),
                    imported: ImportAccountCounts {
                        library_items: 1,
                        addons: 0,
                    },
                    skipped: ImportAccountCounts {
                        library_items: 0,
                        addons: 0,
                    },
                })) as Box<dyn Any + Send>)
                .boxed_env()
            }
            "https://api.strem.io/api/datastoreMeta" => meta_response(&request.body, &items),
            "https://api.strem.io/api/datastoreGet" => get_response(&request.body, &items),
            // The user refresh and addons after the import
            _ => future::err(EnvError::Fetch("not handled".to_owned())).boxed_env(),
        }
    }
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    IMPORTED.store(false, Ordering::SeqCst);
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);
    *crate::unit_tests::NOW.write().unwrap() = *SINCE_NOW;
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: ctx_fixture(
                Profile {
                    auth: Some(auth_fixture()),
                    ..Default::default()
                },
                LibraryBucket::new(Some("user_id".into()), vec![SINCE_OLD_ITEM.to_owned()]),
            ),
            profiles_manager: Default::default(),
        },
        vec![],
        1000,
    );
    let dispatch = |action: Action| {
        TestEnv::run(|| {
            runtime.dispatch(RuntimeAction {
                field: None,
                action,
            })
        })
    };

    // 1. A clean sync, then an incremental one: the watermark is set
    dispatch(Action::Ctx(ActionCtx::SyncLibraryWithAPI));
    *crate::unit_tests::NOW.write().unwrap() = *SINCE_NOW + Duration::hours(1);
    dispatch(Action::Ctx(ActionCtx::SyncLibraryWithAPI));
    let sinces = meta_sinces("auth_key", 0);
    assert_eq!(sinces.len(), 2);
    assert!(sinces[1].is_some(), "the watermark is set");

    // 2. Import another account into the active profile
    let requests_before_import = REQUESTS.read().unwrap().len();
    dispatch(Action::ProfilesManager(
        ActionProfilesManager::ImportAccount {
            source: AuthRequest::Login {
                email: "source@example.com".to_owned(),
                password: "password".to_owned(),
                facebook: false,
            },
            target: ImportAccountTarget::Existing {
                profile_id: "user_id".into(),
            },
        },
    ));
    assert_eq!(
        meta_sinces("auth_key", requests_before_import),
        vec![None],
        "the sync after the import lists the whole library"
    );
    assert_eq!(
        runtime
            .model()
            .unwrap()
            .ctx
            .library
            .items
            .get(&IMPORTED_ITEM.id),
        Some(&*IMPORTED_ITEM),
        "the imported item is in the library"
    );
}
