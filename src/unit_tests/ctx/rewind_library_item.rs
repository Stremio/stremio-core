use crate::constants::{LIBRARY_RECENT_STORAGE_KEY, LIBRARY_STORAGE_KEY};
use crate::models::ctx::Ctx;
use crate::runtime::msg::{Action, ActionCtx};
use crate::runtime::{EnvFutureExt, Runtime, RuntimeAction, TryEnvFuture};
use crate::types::api::{APIResult, SuccessResponse};
use crate::types::library::{LibraryBucket, LibraryItem, LibraryItemState};
use crate::types::profile::Profile;
use crate::types::True;
use crate::unit_tests::{
    auth_fixture, ctx_fixture, default_fetch_handler, Request, TestEnv, FETCH_HANDLER, NOW,
    REQUESTS, STORAGE,
};
use chrono::{TimeZone, Utc};
use futures::future;
use std::any::Any;
use stremio_derive::Model;

#[test]
fn actionctx_rewindlibraryitem() {
    #[derive(Model, Clone, Default)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }
    let _env_mutex = TestEnv::reset().expect("Should get exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);
    *NOW.write().unwrap() = Utc.with_ymd_and_hms(2020, 1, 2, 0, 0, 0).unwrap();

    fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        match request {
            Request {
                url, method, body, ..
            } if url == "https://api.strem.io/api/datastorePut"
            && method == "POST"
            && body == "{\"authKey\":\"auth_key\",\"collection\":\"libraryItem\",\"changes\":[{\"_id\":\"id\",\"name\":\"name\",\"type\":\"type\",\"poster\":null,\"posterShape\":\"poster\",\"removed\":false,\"temp\":false,\"_ctime\":\"2020-01-01T00:00:00Z\",\"_mtime\":\"2020-01-02T00:00:00Z\",\"state\":{\"lastWatched\":null,\"timeWatched\":0,\"timeOffset\":0,\"overallTimeWatched\":0,\"timesWatched\":0,\"flaggedWatched\":0,\"duration\":0,\"video_id\":null,\"watched\":null,\"noNotif\":false},\"behaviorHints\":{\"defaultVideoId\":null,\"featuredVideoId\":null,\"hasScheduledVideos\":false}}]}" =>
            {
                future::ok(Box::new(APIResult::Ok(
                    SuccessResponse { success: True {} },
                )) as Box<dyn Any + Send>).boxed_env()
            },
            _ => default_fetch_handler(request),
        }
    }
    let library_item = LibraryItem {
        id: "id".into(),
        removed: false,
        temp: false,
        ctime: Some(Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap()),
        mtime: Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
        state: LibraryItemState {
            time_offset: 10,
            ..LibraryItemState::default()
        },
        name: "name".to_owned(),
        r#type: "type".to_owned(),
        poster: None,
        poster_shape: Default::default(),
        behavior_hints: Default::default(),
    };
    let library_item_rewinded = LibraryItem {
        mtime: Utc.with_ymd_and_hms(2020, 1, 2, 0, 0, 0).unwrap(),
        state: LibraryItemState {
            time_offset: 0,
            ..LibraryItemState::default()
        },
        ..library_item.to_owned()
    };

    STORAGE.write().unwrap().insert(
        LIBRARY_RECENT_STORAGE_KEY.to_owned(),
        serde_json::to_string(&LibraryBucket::new(
            Some("id".into()),
            vec![library_item.to_owned()],
        ))
        .unwrap(),
    );
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: ctx_fixture(
                Profile {
                    auth: Some(auth_fixture()),
                    ..Default::default()
                },
                LibraryBucket {
                    uid: Some("id".into()),
                    items: vec![("id".to_owned(), library_item.to_owned())]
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
            action: Action::Ctx(ActionCtx::RewindLibraryItem(library_item.id.to_owned())),
        })
    });
    assert_eq!(
        runtime
            .model()
            .unwrap()
            .ctx
            .library
            .items
            .get(&library_item.id),
        Some(&library_item_rewinded),
        "Library updated successfully in memory"
    );
    assert!(
        STORAGE
            .read()
            .unwrap()
            .get(LIBRARY_RECENT_STORAGE_KEY)
            .is_some_and(|data| {
                serde_json::from_str::<LibraryBucket>(data).unwrap()
                    == LibraryBucket::new(Some("id".into()), vec![library_item_rewinded])
            }),
        "Library recent slot updated successfully in storage"
    );
    assert!(
        STORAGE.read().unwrap().get(LIBRARY_STORAGE_KEY).is_none(),
        "Library slot updated successfully in storage"
    );
    assert_eq!(
        REQUESTS.read().unwrap().len(),
        1,
        "One request has been sent"
    );
    assert_eq!(
        REQUESTS.read().unwrap().first().unwrap().url.to_owned(),
        "https://api.strem.io/api/datastorePut".to_owned(),
        "datastorePut request has been sent"
    );
}

#[test]
fn actionctx_rewindlibraryitem_not_added() {
    #[derive(Model, Clone, Default)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }
    let library_item = LibraryItem {
        id: "id".into(),
        removed: false,
        temp: false,
        ctime: Some(Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap()),
        mtime: Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
        state: LibraryItemState {
            time_offset: 10,
            ..LibraryItemState::default()
        },
        name: "name".to_owned(),
        r#type: "type".to_owned(),
        poster: None,
        poster_shape: Default::default(),
        behavior_hints: Default::default(),
    };
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    STORAGE.write().unwrap().insert(
        LIBRARY_RECENT_STORAGE_KEY.to_owned(),
        serde_json::to_string(&LibraryBucket::new(None, vec![library_item.to_owned()])).unwrap(),
    );
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: ctx_fixture(
                Profile::default(),
                LibraryBucket {
                    uid: None,
                    items: vec![("id".to_owned(), library_item.to_owned())]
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
            action: Action::Ctx(ActionCtx::RewindLibraryItem("id2".to_owned())),
        })
    });
    assert_eq!(
        runtime
            .model()
            .unwrap()
            .ctx
            .library
            .items
            .get(&library_item.id),
        Some(&library_item),
        "Library not updated in memory"
    );
    assert!(
        STORAGE
            .read()
            .unwrap()
            .get(LIBRARY_RECENT_STORAGE_KEY)
            .is_some_and(|data| {
                serde_json::from_str::<LibraryBucket>(data).unwrap()
                    == LibraryBucket::new(None, vec![library_item])
            }),
        "Library recent slot not updated in storage"
    );
    assert!(
        STORAGE.read().unwrap().get(LIBRARY_STORAGE_KEY).is_none(),
        "Library slot not updated in storage"
    );
    assert!(
        REQUESTS.read().unwrap().is_empty(),
        "No requests have been sent"
    );
}

#[test]
fn actionctx_rewindlibraryitem_other_type_not_pushed() {
    #[derive(Model, Clone, Default)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }
    let _env_mutex = TestEnv::reset().expect("Should get exclusive lock to TestEnv");
    *NOW.write().unwrap() = Utc.with_ymd_and_hms(2020, 1, 2, 0, 0, 0).unwrap();
    let library_item = LibraryItem {
        id: "id".into(),
        removed: false,
        temp: true,
        ctime: Some(Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap()),
        mtime: Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
        state: LibraryItemState {
            time_offset: 10,
            ..LibraryItemState::default()
        },
        name: "local file".to_owned(),
        r#type: "other".to_owned(),
        poster: None,
        poster_shape: Default::default(),
        behavior_hints: Default::default(),
    };
    let library_item_rewinded = LibraryItem {
        mtime: Utc.with_ymd_and_hms(2020, 1, 2, 0, 0, 0).unwrap(),
        state: LibraryItemState {
            time_offset: 0,
            ..LibraryItemState::default()
        },
        ..library_item.to_owned()
    };
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: ctx_fixture(
                Profile {
                    auth: Some(auth_fixture()),
                    ..Default::default()
                },
                LibraryBucket {
                    uid: Some("id".into()),
                    items: vec![("id".to_owned(), library_item.to_owned())]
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
            action: Action::Ctx(ActionCtx::RewindLibraryItem(library_item.id.to_owned())),
        })
    });
    assert_eq!(
        runtime
            .model()
            .unwrap()
            .ctx
            .library
            .items
            .get(&library_item.id),
        Some(&library_item_rewinded),
        "Library updated in memory"
    );
    assert!(
        STORAGE
            .read()
            .unwrap()
            .get(LIBRARY_RECENT_STORAGE_KEY)
            .is_some_and(|data| {
                serde_json::from_str::<LibraryBucket>(data).unwrap()
                    == LibraryBucket::new(Some("id".into()), vec![library_item_rewinded])
            }),
        "Library recent slot updated in storage"
    );
    assert!(
        REQUESTS.read().unwrap().is_empty(),
        "An item of type other is not pushed to the API"
    );
}
