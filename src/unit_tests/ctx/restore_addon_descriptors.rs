//! Pulling a collection whose descriptors are partly missing on the server
//! (API error 20002): the local addons are offered once to `addonCollectionRestore`,
//! the collection is pulled again if anything was repaired, and the local list is
//! never pushed with `addonCollectionSet`.

use std::any::Any;
use std::sync::atomic::{AtomicUsize, Ordering};

use futures::future;
use semver::Version;
use stremio_derive::Model;
use url::Url;

use crate::constants::OFFICIAL_ADDONS;
use crate::models::ctx::Ctx;
use crate::runtime::msg::{Action, ActionCtx};
use crate::runtime::{Env, EnvError, EnvFutureExt, Runtime, RuntimeAction, TryEnvFuture};
use crate::types::addon::{Descriptor, Manifest};
use crate::types::api::{APIError, APIResult, AddonCollectionRestoreResponse, CollectionResponse};
use crate::types::profile::{Auth, AuthKey, GDPRConsent, Profile, User};
use crate::unit_tests::{default_fetch_handler, Request, TestEnv, FETCH_HANDLER, REQUESTS};

const GET_URL: &str = "https://api.strem.io/api/addonCollectionGet";
const RESTORE_URL: &str = "https://api.strem.io/api/addonCollectionRestore";
const SET_URL: &str = "https://api.strem.io/api/addonCollectionSet";

#[derive(Model, Clone, Default)]
#[model(TestEnv)]
struct TestModel {
    ctx: Ctx,
}

fn test_auth() -> Auth {
    Auth {
        key: AuthKey("auth_key".to_owned()),
        user: User {
            id: "user_id".into(),
            email: "user_email".to_owned(),
            last_modified: TestEnv::now(),
            date_registered: TestEnv::now(),
            gdpr_consent: GDPRConsent {
                tos: true,
                privacy: true,
                marketing: true,
                from: Some("tests".to_owned()),
            },
            ..Default::default()
        },
    }
}

fn addon(id: &str, version: Version) -> Descriptor {
    Descriptor {
        manifest: Manifest {
            id: id.to_owned(),
            version,
            ..OFFICIAL_ADDONS.first().unwrap().manifest.to_owned()
        },
        transport_url: Url::parse(&format!("https://{id}/manifest.json")).unwrap(),
        flags: Default::default(),
    }
}

fn ok<T: Any + Send>(value: T) -> TryEnvFuture<Box<dyn Any + Send>> {
    future::ok(Box::new(value) as Box<dyn Any + Send>).boxed_env()
}

fn no_descriptor_error() -> TryEnvFuture<Box<dyn Any + Send>> {
    ok(APIResult::<CollectionResponse>::Err(APIError {
        message: "No AddonDescriptor".to_owned(),
        code: 20002,
    }))
}

fn restore_response(restored: u64, missing: u64) -> TryEnvFuture<Box<dyn Any + Send>> {
    ok(APIResult::Ok(AddonCollectionRestoreResponse {
        restored,
        missing,
    }))
}

fn locked_profile(addons: Vec<Descriptor>) -> Profile {
    Profile {
        auth: Some(test_auth()),
        addons,
        addons_locked: true,
        ..Default::default()
    }
}

fn pull(profile: Profile) -> Ctx {
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile,
                ..Ctx::default()
            },
        },
        vec![],
        1000,
    );
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::PullAddonsFromAPI),
        })
    });
    let ctx = runtime.model().unwrap().ctx.to_owned();
    ctx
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
fn restore_then_reload_unlocks_with_the_server_list() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let local = vec![
        addon("a", Version::new(1, 0, 0)),
        addon("b", Version::new(1, 0, 0)),
    ];
    // The server list is the authority: it has a newer `a` and an addon `c` added elsewhere
    let server = vec![
        addon("a", Version::new(2, 0, 0)),
        addon("b", Version::new(1, 0, 0)),
        addon("c", Version::new(1, 0, 0)),
    ];
    let gets = AtomicUsize::new(0);
    let server_for_handler = server.clone();
    *FETCH_HANDLER.write().unwrap() =
        Box::new(move |request: Request| match request.url.as_str() {
            GET_URL if gets.fetch_add(1, Ordering::SeqCst) == 0 => no_descriptor_error(),
            GET_URL => ok(APIResult::Ok(CollectionResponse {
                addons: server_for_handler.clone(),
                last_modified: TestEnv::now(),
            })),
            RESTORE_URL => restore_response(1, 0),
            _ => default_fetch_handler(request),
        });

    let ctx = pull(locked_profile(local.clone()));

    assert_eq!(
        requested_urls(),
        vec![GET_URL, RESTORE_URL, GET_URL],
        "pull, restore, pull again"
    );
    let restore_body: serde_json::Value =
        serde_json::from_str(&REQUESTS.read().unwrap()[1].body).unwrap();
    assert_eq!(
        restore_body,
        serde_json::json!({
            "type": "AddonCollectionRestore",
            "authKey": "auth_key",
            "addons": local,
        }),
        "the local addons are offered"
    );
    assert_eq!(
        ctx.profile.addons, server,
        "the server list replaces the local one"
    );
    assert!(!ctx.profile.addons_locked, "addons are unlocked");
    assert!(
        !requested_urls().iter().any(|url| url == SET_URL),
        "the local list is never pushed"
    );
}

#[test]
fn nothing_restored_keeps_local_addons_locked() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let local = vec![addon("a", Version::new(1, 0, 0))];
    *FETCH_HANDLER.write().unwrap() = Box::new(|request: Request| match request.url.as_str() {
        GET_URL => no_descriptor_error(),
        RESTORE_URL => restore_response(0, 1),
        _ => default_fetch_handler(request),
    });

    let ctx = pull(Profile {
        addons_locked: false,
        ..locked_profile(local.clone())
    });

    assert_eq!(
        requested_urls(),
        vec![GET_URL, RESTORE_URL],
        "no second pull when nothing was put back"
    );
    assert_eq!(ctx.profile.addons, local, "local addons are kept");
    assert!(ctx.profile.addons_locked, "addons are locked, as before");
}

#[test]
fn failed_restore_keeps_local_addons_locked() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let local = vec![addon("a", Version::new(1, 0, 0))];
    // e.g. an API without the restore method: the response doesn't parse
    *FETCH_HANDLER.write().unwrap() = Box::new(|request: Request| match request.url.as_str() {
        GET_URL => no_descriptor_error(),
        RESTORE_URL => future::err(EnvError::Fetch("unexpected response".to_owned())).boxed_env(),
        _ => default_fetch_handler(request),
    });

    let ctx = pull(locked_profile(local.clone()));

    assert_eq!(requested_urls(), vec![GET_URL, RESTORE_URL]);
    assert_eq!(ctx.profile.addons, local, "local addons are kept");
    assert!(ctx.profile.addons_locked, "addons stay locked");
}

#[test]
fn still_missing_after_restore_keeps_local_addons_locked() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let local = vec![
        addon("a", Version::new(1, 0, 0)),
        addon("b", Version::new(1, 0, 0)),
    ];
    // One of two missing descriptors was put back; the second pull still fails.
    // There is exactly one restore attempt per pull.
    *FETCH_HANDLER.write().unwrap() = Box::new(|request: Request| match request.url.as_str() {
        GET_URL => no_descriptor_error(),
        RESTORE_URL => restore_response(1, 1),
        _ => default_fetch_handler(request),
    });

    let ctx = pull(locked_profile(local.clone()));

    assert_eq!(requested_urls(), vec![GET_URL, RESTORE_URL, GET_URL]);
    assert_eq!(ctx.profile.addons, local, "local addons are kept");
    assert!(ctx.profile.addons_locked, "addons stay locked");
}

#[test]
fn no_restore_without_local_addons() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(|request: Request| match request.url.as_str() {
        GET_URL => no_descriptor_error(),
        _ => default_fetch_handler(request),
    });

    let ctx = pull(locked_profile(vec![]));

    assert_eq!(requested_urls(), vec![GET_URL], "nothing to offer");
    assert!(ctx.profile.addons_locked);
}

#[test]
fn no_restore_on_other_errors() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let local = vec![addon("a", Version::new(1, 0, 0))];
    *FETCH_HANDLER.write().unwrap() = Box::new(|request: Request| match request.url.as_str() {
        GET_URL => ok(APIResult::<CollectionResponse>::Err(APIError {
            message: "Something else".to_owned(),
            code: 20001,
        })),
        _ => default_fetch_handler(request),
    });

    let ctx = pull(locked_profile(local.clone()));

    assert_eq!(requested_urls(), vec![GET_URL]);
    assert_eq!(ctx.profile.addons, local);
    assert!(ctx.profile.addons_locked);
}
