use std::any::Any;

use futures::{channel::mpsc::Receiver, future};
use serde_json::{json, Value};
use stremio_derive::Model;

use crate::{
    constants::{OFFICIAL_ADDONS, PROFILE_STORAGE_KEY},
    models::ctx::{Ctx, CtxError, OtherError},
    runtime::{
        msg::{Action, ActionCtx, Event},
        Env, EnvError, EnvFutureExt, Runtime, RuntimeAction, RuntimeEvent, TryEnvFuture,
    },
    types::{
        addon::Descriptor,
        api::{
            APIResult, AuthRequest, AuthResponse, CollectionResponse, LibraryItemsResponse,
            SuccessResponse,
        },
        library::LibraryBucket,
        profile::Profile,
        True,
    },
    unit_tests::{
        addon_fixture, auth_fixture, ctx_fixture, default_fetch_handler, Request, TestEnv,
        FETCH_HANDLER, REQUESTS, STORAGE,
    },
};

#[derive(Model, Clone, Default)]
#[model(TestEnv)]
struct TestModel {
    ctx: Ctx,
}

fn valid_addon() -> Descriptor {
    addon_fixture("https://valid.example/manifest.json")
}

fn local_addon() -> Descriptor {
    addon_fixture("https://local.example/manifest.json")
}

fn invalid_addon() -> Value {
    json!({ "transportUrl": "https://broken.example/manifest.json", "manifest": { "id": "broken" } })
}

fn mock_api(addons: Vec<Value>) {
    *FETCH_HANDLER.write().unwrap() = Box::new(
        move |request: Request| -> TryEnvFuture<Box<dyn Any + Send>> {
            let response: Result<Box<dyn Any + Send>, EnvError> = match request.url.as_str() {
                "https://api.strem.io/api/login" => {
                    let auth = auth_fixture();
                    Ok(Box::new(APIResult::Ok(AuthResponse {
                        key: auth.key,
                        user: auth.user,
                    })))
                }
                "https://api.strem.io/api/datastoreGet" => {
                    Ok(Box::new(APIResult::Ok(LibraryItemsResponse::new())))
                }
                "https://api.strem.io/api/addonCollectionGet" => {
                    serde_json::from_value::<APIResult<CollectionResponse>>(json!({
                        "result": { "addons": addons, "lastModified": TestEnv::now() }
                    }))
                    .map(|response| Box::new(response) as Box<dyn Any + Send>)
                    .map_err(EnvError::from)
                }
                "https://api.strem.io/api/addonCollectionSet" => {
                    Ok(Box::new(APIResult::Ok(SuccessResponse { success: True })))
                }
                _ => return default_fetch_handler(request),
            };
            future::ready(response).boxed_env()
        },
    );
}

type TestRuntime = (
    Runtime<TestEnv, TestModel>,
    Receiver<RuntimeEvent<TestEnv, TestModel>>,
);

fn runtime(profile: Profile) -> TestRuntime {
    let ctx = ctx_fixture(profile, LibraryBucket::default());
    Runtime::new(TestModel { ctx }, vec![], 1000)
}

fn logged_in_profile(addons: Vec<Descriptor>) -> Profile {
    Profile {
        auth: Some(auth_fixture()),
        addons,
        ..Default::default()
    }
}

// Dispatches the action and returns the events it caused
fn dispatch((runtime, rx): &mut TestRuntime, action: ActionCtx) -> Vec<Event> {
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(action),
        })
    });
    std::iter::from_fn(|| rx.try_next().ok().flatten())
        .filter_map(|event| match event {
            RuntimeEvent::CoreEvent(event) => Some(event),
            _ => None,
        })
        .collect()
}

fn addons_state((runtime, _): &TestRuntime) -> (Vec<Descriptor>, bool) {
    let profile = runtime.model().unwrap().ctx.profile.to_owned();
    (profile.addons, profile.addons_locked)
}

fn stored_addons_state() -> (Vec<Descriptor>, bool) {
    let storage = STORAGE.read().unwrap();
    let profile = storage
        .get(PROFILE_STORAGE_KEY)
        .expect("Should store the profile");
    let profile = serde_json::from_str::<Profile>(profile).unwrap();
    (profile.addons, profile.addons_locked)
}

fn collection_was_overwritten() -> bool {
    REQUESTS
        .read()
        .unwrap()
        .iter()
        .any(|request| request.url.ends_with("/addonCollectionSet"))
}

fn login() -> ActionCtx {
    ActionCtx::Authenticate(AuthRequest::Login {
        email: "user_email".into(),
        password: "user_password".into(),
        facebook: false,
    })
}

fn locked_error(source: Event) -> Event {
    Event::Error {
        error: CtxError::from(OtherError::UserAddonsAreLocked),
        source: Box::new(source),
    }
}

#[test]
fn login_loads_valid_addons_and_locks_a_partial_collection() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    mock_api(vec![invalid_addon(), json!(valid_addon())]);
    let mut runtime = runtime(Profile::default());

    let events = dispatch(&mut runtime, login());

    let expected = (vec![valid_addon()], true);
    assert_eq!(addons_state(&runtime), expected);
    assert_eq!(stored_addons_state(), expected);
    assert!(events.contains(&locked_error(Event::UserAddonsLocked {
        addons_locked: true
    })));
}

#[test]
fn login_with_only_invalid_addons_falls_back_to_locked_official_addons() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    mock_api(vec![invalid_addon()]);
    let mut runtime = runtime(Profile::default());

    dispatch(&mut runtime, login());

    assert_eq!(addons_state(&runtime), (OFFICIAL_ADDONS.to_owned(), true));
}

#[test]
fn refresh_loads_valid_addons_and_blocks_overwriting_the_collection() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    mock_api(vec![json!(valid_addon()), invalid_addon()]);
    let mut runtime = runtime(logged_in_profile(vec![local_addon()]));

    let events = dispatch(&mut runtime, ActionCtx::PullAddonsFromAPI);

    let expected = (vec![valid_addon()], true);
    assert_eq!(addons_state(&runtime), expected);
    assert_eq!(stored_addons_state(), expected);
    assert!(events.contains(&Event::UserAddonsLocked {
        addons_locked: true
    }));

    let events = dispatch(&mut runtime, ActionCtx::PushAddonsToAPI);
    assert_eq!(
        events,
        [locked_error(Event::AddonsPushedToAPI {
            transport_urls: vec![valid_addon().transport_url]
        })]
    );
    for action in [
        ActionCtx::InstallAddon(local_addon()),
        ActionCtx::UninstallAddon(valid_addon()),
        ActionCtx::UpgradeAddon(valid_addon()),
    ] {
        let events = dispatch(&mut runtime, action);
        assert!(events.iter().any(|event| matches!(
            event,
            Event::Error {
                error: CtxError::Other(OtherError::UserAddonsAreLocked),
                ..
            }
        )));
    }
    assert_eq!(addons_state(&runtime), expected);
    assert!(!collection_was_overwritten());
}

#[test]
fn refresh_stores_the_lock_when_the_loaded_addons_are_unchanged() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    mock_api(vec![json!(valid_addon()), invalid_addon()]);
    let mut runtime = runtime(logged_in_profile(vec![valid_addon()]));

    dispatch(&mut runtime, ActionCtx::PullAddonsFromAPI);
    assert_eq!(stored_addons_state(), (vec![valid_addon()], true));

    // The broken addon is gone, so the complete collection can be changed again
    mock_api(vec![json!(valid_addon())]);
    dispatch(&mut runtime, ActionCtx::PullAddonsFromAPI);
    assert_eq!(addons_state(&runtime), (vec![valid_addon()], false));
    assert_eq!(stored_addons_state(), (vec![valid_addon()], false));

    dispatch(&mut runtime, ActionCtx::InstallAddon(local_addon()));
    assert!(collection_was_overwritten());
}

#[test]
fn refresh_with_only_invalid_addons_keeps_and_locks_the_existing_addons() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    mock_api(vec![invalid_addon()]);
    let mut runtime = runtime(logged_in_profile(vec![local_addon()]));

    dispatch(&mut runtime, ActionCtx::PullAddonsFromAPI);

    assert_eq!(addons_state(&runtime), (vec![local_addon()], true));
}
