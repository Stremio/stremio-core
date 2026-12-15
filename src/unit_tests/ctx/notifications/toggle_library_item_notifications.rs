use std::{
    any::Any,
    sync::{Arc, RwLock},
};

use chrono::Duration;
use futures::future;
use serde_json::Value;
use stremio_derive::Model;

use crate::{
    constants::{LIBRARY_RECENT_STORAGE_KEY, NOTIFICATIONS_STORAGE_KEY},
    models::ctx::{Ctx, OtherError},
    runtime::{
        msg::{Action, ActionCtx, Event},
        Env, EnvFutureExt, Runtime, RuntimeAction, RuntimeEvent,
    },
    types::{
        api::{APIResult, SuccessResponse},
        library::{LibraryBucket, LibraryItem},
        notifications::{NotificationItem, NotificationsBucket},
        profile::{Auth, AuthKey, Profile, User},
        True,
    },
    unit_tests::{default_fetch_handler, TestEnv, EVENTS, FETCH_HANDLER, REQUESTS, STORAGE},
};

#[derive(Model, Clone)]
#[model(TestEnv)]
struct TestModel {
    ctx: Ctx,
}

fn series(id: &str) -> LibraryItem {
    LibraryItem {
        id: id.to_owned(),
        name: id.to_owned(),
        r#type: "series".to_owned(),
        poster: None,
        poster_shape: Default::default(),
        removed: false,
        temp: false,
        ctime: None,
        mtime: TestEnv::now() - Duration::days(1),
        state: Default::default(),
        behavior_hints: Default::default(),
        folders: vec![],
    }
}

fn notification(id: &str) -> NotificationItem {
    NotificationItem {
        meta_id: id.to_owned(),
        video_id: format!("{id}:1:1"),
        video_released: TestEnv::now() - Duration::days(1),
    }
}

fn run_toggles(
    ctx: Ctx,
    steps: &[(&'static str, bool)],
    mut check: impl FnMut(&Ctx, bool),
) -> Vec<Event> {
    let (runtime, rx) = Runtime::<TestEnv, _>::new(TestModel { ctx }, vec![], 1000);
    let runtime = Arc::new(RwLock::new(runtime));
    let dispatch = |rt: &RwLock<Runtime<TestEnv, TestModel>>, id: &str, no_notif| {
        let action = Action::Ctx(ActionCtx::ToggleLibraryItemNotifications(
            id.to_owned(),
            no_notif,
        ));
        rt.read().unwrap().dispatch(RuntimeAction {
            field: None,
            action,
        });
    };
    let (&(last_id, last_no_notif), init) = steps.split_last().unwrap();
    for &(id, no_notif) in init {
        TestEnv::run(|| dispatch(&runtime, id, no_notif));
        check(&runtime.read().unwrap().model().unwrap().ctx, no_notif);
    }
    let rt = runtime.clone();
    TestEnv::run_with_runtime(rx, runtime.clone(), move || {
        dispatch(&rt, last_id, last_no_notif)
    });
    check(&runtime.read().unwrap().model().unwrap().ctx, last_no_notif);
    let events = EVENTS.read().unwrap();
    events
        .iter()
        .filter_map(
            |e| match e.downcast_ref::<RuntimeEvent<TestEnv, TestModel>>() {
                Some(RuntimeEvent::CoreEvent(event)) => Some(event.clone()),
                _ => None,
            },
        )
        .collect()
}

#[test]
fn toggling_library_item_notifications_persists_the_preference_and_dismissal() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let now = TestEnv::now();
    let library = LibraryBucket::new(None, vec![series("tt1"), series("tt2")]);
    let notifications =
        NotificationsBucket::new::<TestEnv>(None, vec![notification("tt1"), notification("tt2")]);
    let mut expected_notifications = notifications.clone();
    expected_notifications.items.remove("tt1").unwrap();

    let events = run_toggles(
        Ctx {
            library,
            notifications,
            ..Default::default()
        },
        &[("tt1", true), ("tt1", false)],
        |ctx, no_notif| {
            assert_eq!(ctx.library.items["tt1"].state.no_notif, no_notif);
            assert_eq!(ctx.library.items["tt1"].state.last_watched, Some(now));
            assert!(!ctx.library.items["tt2"].state.no_notif);
            assert_eq!(ctx.library.items["tt2"].state.last_watched, None);
            assert_eq!(ctx.notifications, expected_notifications);
            let storage = STORAGE.read().unwrap();
            let stored_library: LibraryBucket =
                serde_json::from_str(&storage[LIBRARY_RECENT_STORAGE_KEY]).unwrap();
            let stored_notifications: NotificationsBucket =
                serde_json::from_str(&storage[NOTIFICATIONS_STORAGE_KEY]).unwrap();
            assert_eq!(stored_library, ctx.library);
            assert_eq!(stored_notifications, expected_notifications);
        },
    );

    let count = |e: Event| events.iter().filter(|ev| **ev == e).count();
    let id = "tt1".to_owned();
    assert_eq!(
        count(Event::LibraryItemNotificationsToggled { id: id.clone() }),
        2
    );
    assert_eq!(count(Event::NotificationsDismissed { id }), 1);
}

#[test]
fn toggling_notifications_for_missing_library_item_emits_not_found_error() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let library = LibraryBucket::new(None, vec![series("tt1")]);
    let notifications = NotificationsBucket::new::<TestEnv>(None, vec![notification("tt1")]);
    let lib_json = serde_json::to_string(&library).unwrap();
    let notif_json = serde_json::to_string(&notifications).unwrap();
    STORAGE.write().unwrap().extend([
        (LIBRARY_RECENT_STORAGE_KEY.to_owned(), lib_json),
        (NOTIFICATIONS_STORAGE_KEY.to_owned(), notif_json),
    ]);
    let initial_storage = STORAGE.read().unwrap().clone();

    let events = run_toggles(
        Ctx {
            library: library.clone(),
            notifications: notifications.clone(),
            ..Default::default()
        },
        &[("tt2", true)],
        |ctx, _| {
            assert_eq!(ctx.library, library);
            assert_eq!(ctx.notifications, notifications);
        },
    );

    assert_eq!(*STORAGE.read().unwrap(), initial_storage);
    assert!(REQUESTS.read().unwrap().is_empty());
    let source = Box::new(Event::LibraryItemNotificationsToggled {
        id: "tt2".to_owned(),
    });
    let expected = Event::Error {
        error: OtherError::LibraryItemNotFound.into(),
        source,
    };
    assert_eq!(events, vec![expected]);
}

#[test]
fn toggling_library_item_notifications_syncs_with_api_when_authenticated() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(|req| {
        if req.method == "POST" && req.url == "https://api.strem.io/api/datastorePut" {
            let resp = APIResult::Ok(SuccessResponse { success: True {} });
            future::ok(Box::new(resp) as Box<dyn Any + Send>).boxed_env()
        } else {
            default_fetch_handler(req)
        }
    });

    let events = run_toggles(
        Ctx {
            profile: Profile {
                auth: Some(Auth {
                    key: AuthKey("auth_key".to_owned()),
                    user: User {
                        id: "user_id".into(),
                        ..Default::default()
                    },
                }),
                ..Default::default()
            },
            library: LibraryBucket::new(Some("user_id".into()), vec![series("tt1")]),
            ..Default::default()
        },
        &[("tt1", true)],
        |ctx, _| assert!(ctx.library.items["tt1"].state.no_notif),
    );

    let requests = REQUESTS.read().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].url, "https://api.strem.io/api/datastorePut");
    let body: Value = serde_json::from_str(&requests[0].body).unwrap();
    assert_eq!(body["authKey"], "auth_key");
    assert_eq!(body["collection"], "libraryItem");
    assert_eq!(body["changes"][0]["_id"], "tt1");
    assert_eq!(body["changes"][0]["state"]["noNotif"], true);
    assert!(events.contains(&Event::LibraryItemsPushedToAPI {
        ids: vec!["tt1".to_owned()],
    }));
}
