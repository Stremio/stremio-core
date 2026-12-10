use std::any::Any;
use std::sync::{Arc, RwLock};

use enclose::enclose;
use futures::future;
use stremio_derive::Model;

use crate::{
    constants::{PROFILE_PIN_STORAGE_KEY, PROFILE_STORAGE_KEY},
    models::ctx::{Ctx, CtxError},
    runtime::{
        msg::{Action, ActionCtx, Event},
        EnvError, EnvFutureExt, Runtime, RuntimeAction, RuntimeEvent, TryEnvFuture,
    },
    types::{
        api::{APIError, APIResult, AuthenticateProfileResponse},
        profile::{Auth, AuthKey, Profile, User, UserId},
    },
    unit_tests::{Request, TestEnv, EVENTS, FETCH_HANDLER, STORAGE},
};

#[derive(Model, Clone, Default)]
#[model(TestEnv)]
struct TestModel {
    ctx: Ctx,
}

fn incorrect_pin() -> APIError {
    APIError {
        message: "Incorrect PIN.".to_owned(),
        code: 54,
    }
}

fn online(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
    if request.url.ends_with("/premiumPrefs/authenticateProfile") {
        if request.body.contains("\"pin\":\"1234\"") || request.body.contains("\"pin\":\"\"") {
            let id = if request.body.contains("\"profile_b\"") {
                "profile_b"
            } else {
                "master_a"
            };
            return future::ok(Box::new(APIResult::Ok(AuthenticateProfileResponse {
                auth_key: AuthKey(format!("key_{id}")),
                user: User {
                    id: id.into(),
                    ..Default::default()
                },
            })) as Box<dyn Any + Send>)
            .boxed_env();
        }
        return api_incorrect_pin(request);
    }
    offline(request)
}

fn offline(_request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
    future::err(EnvError::Fetch("offline".to_owned())).boxed_env()
}

fn api_incorrect_pin(_request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
    future::ok(Box::new(APIResult::<AuthenticateProfileResponse>::Err(
        incorrect_pin(),
    )) as Box<dyn Any + Send>)
    .boxed_env()
}

fn master_profile() -> Profile {
    Profile {
        auth: Some(Auth {
            key: AuthKey("key_master_a".to_owned()),
            user: User {
                id: "master_a".into(),
                ..Default::default()
            },
        }),
        ..Default::default()
    }
}

fn switch_profile(profile_id: &str, pin: Option<&str>) -> Action {
    Action::Ctx(ActionCtx::SwitchProfile {
        profile_id: Some(UserId::from(profile_id)),
        pin: pin.map(ToOwned::to_owned),
    })
}

fn dispatch(profile: Profile, action: Action) -> Profile {
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile,
                ..Default::default()
            },
        },
        vec![],
        1000,
    );
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action,
        })
    });
    let profile = runtime.model().unwrap().ctx.profile.to_owned();
    profile
}

fn unlock_online(pin: &str) -> Profile {
    *FETCH_HANDLER.write().unwrap() = Box::new(online);
    dispatch(master_profile(), switch_profile("master_a", Some(pin)));
    stored_profile()
}

fn stored_profile() -> Profile {
    serde_json::from_str(STORAGE.read().unwrap().get(PROFILE_STORAGE_KEY).unwrap()).unwrap()
}

fn stored_pin() -> Option<String> {
    STORAGE
        .read()
        .unwrap()
        .get(PROFILE_PIN_STORAGE_KEY)
        .cloned()
}

fn dispatch_with_events(profile: Profile, action: Action) -> (Profile, Vec<Event>) {
    *EVENTS.write().unwrap() = vec![];
    let (runtime, rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile,
                ..Default::default()
            },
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
                action,
            })
        }),
    );
    let profile = runtime
        .read()
        .unwrap()
        .model()
        .unwrap()
        .ctx
        .profile
        .to_owned();
    let events = EVENTS
        .read()
        .unwrap()
        .iter()
        .filter_map(
            |event| match event.downcast_ref::<RuntimeEvent<TestEnv, TestModel>>() {
                Some(RuntimeEvent::CoreEvent(event)) => Some(event.to_owned()),
                _ => None,
            },
        )
        .collect();
    (profile, events)
}

fn switch_error(error: CtxError) -> Event {
    Event::Error {
        error,
        source: Box::new(Event::ProfileSwitched { uid: None }),
    }
}

#[test]
fn online_switch_with_pin_stores_verifier() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    unlock_online("1234");
    let stored = stored_pin().expect("Verifier is stored");
    let verifier: serde_json::Value = serde_json::from_str(&stored).unwrap();
    assert_eq!(
        verifier["uid"], "master_a",
        "Verifier belongs to the profile"
    );
    assert!(!stored.contains("\"1234\""), "The PIN itself is not stored");
}

#[test]
fn offline_switch_with_right_pin_unlocks_loaded_profile() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let profile = unlock_online("1234");
    *FETCH_HANDLER.write().unwrap() = Box::new(offline);
    let (next_profile, events) =
        dispatch_with_events(profile.to_owned(), switch_profile("master_a", Some("1234")));
    assert!(
        events.contains(&Event::ProfileSwitched {
            uid: Some("master_a".into())
        }),
        "ProfileSwitched is emitted"
    );
    assert_eq!(next_profile, profile, "Profile is untouched");
    assert_eq!(stored_profile(), profile, "Stored profile is untouched");
}

#[test]
fn offline_switch_with_wrong_pin_emits_incorrect_pin() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let profile = unlock_online("1234");
    *FETCH_HANDLER.write().unwrap() = Box::new(offline);
    let (next_profile, events) =
        dispatch_with_events(profile.to_owned(), switch_profile("master_a", Some("0000")));
    assert!(
        events.contains(&switch_error(CtxError::from(incorrect_pin()))),
        "Incorrect PIN error is emitted"
    );
    assert!(!events
        .iter()
        .any(|event| matches!(event, Event::ProfileSwitched { .. })));
    assert_eq!(next_profile, profile, "Profile is untouched");
}

#[test]
fn offline_switch_without_verifier_emits_network_error() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(offline);
    let (_, events) =
        dispatch_with_events(master_profile(), switch_profile("master_a", Some("1234")));
    assert!(
        events.contains(&switch_error(CtxError::from(EnvError::Fetch(
            "offline".to_owned()
        )))),
        "Network error is emitted"
    );
}

#[test]
fn api_incorrect_pin_does_not_fall_back() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let profile = unlock_online("1234");
    *FETCH_HANDLER.write().unwrap() = Box::new(api_incorrect_pin);
    let (_, events) = dispatch_with_events(profile, switch_profile("master_a", Some("1234")));
    assert!(
        events.contains(&switch_error(CtxError::from(incorrect_pin()))),
        "API error is emitted"
    );
    assert!(!events
        .iter()
        .any(|event| matches!(event, Event::ProfileSwitched { .. })));
}

#[test]
fn offline_switch_to_other_profile_fails() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(online);
    dispatch(master_profile(), switch_profile("profile_b", Some("1234")));
    let profile = master_profile();
    *FETCH_HANDLER.write().unwrap() = Box::new(offline);
    let (next_profile, events) = dispatch_with_events(
        profile.to_owned(),
        switch_profile("profile_b", Some("1234")),
    );
    assert!(
        events.contains(&switch_error(CtxError::from(EnvError::Fetch(
            "offline".to_owned()
        )))),
        "Network error is emitted"
    );
    assert!(!events
        .iter()
        .any(|event| matches!(event, Event::ProfileSwitched { .. })));
    assert_eq!(next_profile, profile, "Profile is untouched");
}

#[test]
fn switch_to_other_profile_removes_verifier() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let profile = unlock_online("1234");
    dispatch(profile, switch_profile("profile_b", None));
    assert_eq!(stored_profile().uid(), Some("profile_b".into()));
    assert_eq!(stored_pin(), None, "Verifier is removed");
}

#[test]
fn logout_removes_verifier() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let profile = unlock_online("1234");
    dispatch(profile, Action::Ctx(ActionCtx::Logout));
    assert_eq!(stored_profile().auth, None);
    assert_eq!(stored_pin(), None, "Verifier is removed");
}
