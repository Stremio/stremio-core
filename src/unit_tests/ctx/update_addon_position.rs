use crate::constants::PROFILE_STORAGE_KEY;
use crate::models::ctx::Ctx;
use crate::runtime::msg::{Action, ActionCtx};
use crate::runtime::{EnvFutureExt, Runtime, RuntimeAction};
use crate::types::api::{APIRequest, APIResult, AddonAction, SuccessResponse};
use crate::types::library::LibraryBucket;
use crate::types::profile::{AuthKey, Profile};
use crate::types::True;
use crate::unit_tests::{
    addon_fixture, auth_fixture, ctx_fixture, default_fetch_handler, Request, TestEnv,
    FETCH_HANDLER, REQUESTS, STORAGE,
};
use futures::future;
use std::any::Any;
use stremio_derive::Model;

#[test]
fn actionctx_updateaddonposition_reorder() {
    #[derive(Model, Clone, Default)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }
    let addon1 = addon_fixture("https://transport_url1");
    let addon2 = addon_fixture("https://transport_url2");
    let addon3 = addon_fixture("https://transport_url3");
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: ctx_fixture(
                Profile {
                    addons: vec![addon1.to_owned(), addon2.to_owned(), addon3.to_owned()],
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
            action: Action::Ctx(ActionCtx::UpdateAddonPosition {
                transport_url: addon3.transport_url.to_owned(),
                position: 0,
            }),
        })
    });
    assert_eq!(
        runtime.model().unwrap().ctx.profile.addons,
        vec![addon3.to_owned(), addon1.to_owned(), addon2.to_owned()],
        "addon moved to the requested position"
    );
    assert!(
        STORAGE
            .read()
            .unwrap()
            .get(PROFILE_STORAGE_KEY)
            .is_some_and(|data| {
                serde_json::from_str::<Profile>(data).unwrap().addons
                    == vec![addon3.to_owned(), addon1.to_owned(), addon2.to_owned()]
            }),
        "addon order updated in storage"
    );
    assert!(
        REQUESTS.read().unwrap().is_empty(),
        "No requests have been sent"
    );
}

#[test]
fn actionctx_updateaddonposition_reorder_with_user() {
    #[derive(Model, Clone, Default)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }
    let addon1 = addon_fixture("https://transport_url1");
    let addon2 = addon_fixture("https://transport_url2");
    let addon3 = addon_fixture("https://transport_url3");
    let expected_body = serde_json::to_string(&APIRequest::AddonCollectionSet {
        auth_key: AuthKey("auth_key".to_owned()),
        action: AddonAction::SetAddons {
            addons: vec![addon1.to_owned(), addon3.to_owned(), addon2.to_owned()],
        },
    })
    .unwrap();
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new({
        let expected_body = expected_body.to_owned();
        move |request: Request| match request {
            Request {
                url, method, body, ..
            } if url == "https://api.strem.io/api/addonCollectionSet"
                && method == "POST"
                && body == expected_body =>
            {
                future::ok(
                    Box::new(APIResult::Ok(SuccessResponse { success: True {} }))
                        as Box<dyn Any + Send>,
                )
                .boxed_env()
            }
            _ => default_fetch_handler(request),
        }
    });
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: ctx_fixture(
                Profile {
                    auth: Some(auth_fixture()),
                    addons: vec![addon1.to_owned(), addon2.to_owned(), addon3.to_owned()],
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
            action: Action::Ctx(ActionCtx::UpdateAddonPosition {
                transport_url: addon3.transport_url.to_owned(),
                position: 1,
            }),
        })
    });
    assert_eq!(
        runtime.model().unwrap().ctx.profile.addons,
        vec![addon1.to_owned(), addon3.to_owned(), addon2.to_owned()],
        "addon moved to the requested position"
    );
    assert_eq!(
        REQUESTS.read().unwrap().len(),
        1,
        "One request has been sent"
    );
    assert_eq!(
        REQUESTS.read().unwrap().first().unwrap().to_owned(),
        Request {
            url: "https://api.strem.io/api/addonCollectionSet".to_owned(),
            method: "POST".to_owned(),
            body: expected_body,
            ..Default::default()
        },
        "addonCollectionSet request has been sent with the new order"
    );
}

#[test]
fn actionctx_updateaddonposition_addon_not_installed() {
    #[derive(Model, Clone, Default)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }
    let addon1 = addon_fixture("https://transport_url1");
    let addon2 = addon_fixture("https://transport_url2");
    let not_installed = addon_fixture("https://transport_url3");
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: ctx_fixture(
                Profile {
                    addons: vec![addon1.to_owned(), addon2.to_owned()],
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
            action: Action::Ctx(ActionCtx::UpdateAddonPosition {
                transport_url: not_installed.transport_url.to_owned(),
                position: 0,
            }),
        })
    });
    assert_eq!(
        runtime.model().unwrap().ctx.profile.addons,
        vec![addon1.to_owned(), addon2.to_owned()],
        "addons not changed when the addon is not installed"
    );
    assert!(
        REQUESTS.read().unwrap().is_empty(),
        "No requests have been sent"
    );
}

#[test]
fn actionctx_updateaddonposition_clamps_to_last_position() {
    #[derive(Model, Clone, Default)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }
    let addon1 = addon_fixture("https://transport_url1");
    let addon2 = addon_fixture("https://transport_url2");
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: ctx_fixture(
                Profile {
                    addons: vec![addon1.to_owned(), addon2.to_owned()],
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
            action: Action::Ctx(ActionCtx::UpdateAddonPosition {
                transport_url: addon1.transport_url.to_owned(),
                position: 99,
            }),
        })
    });
    assert_eq!(
        runtime.model().unwrap().ctx.profile.addons,
        vec![addon2.to_owned(), addon1.to_owned()],
        "position past the end moves the addon last"
    );
}

#[test]
fn actionctx_updateaddonposition_addons_locked() {
    #[derive(Model, Clone, Default)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }
    let addon1 = addon_fixture("https://transport_url1");
    let addon2 = addon_fixture("https://transport_url2");
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: ctx_fixture(
                Profile {
                    addons: vec![addon1.to_owned(), addon2.to_owned()],
                    addons_locked: true,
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
            action: Action::Ctx(ActionCtx::UpdateAddonPosition {
                transport_url: addon2.transport_url.to_owned(),
                position: 0,
            }),
        })
    });
    assert_eq!(
        runtime.model().unwrap().ctx.profile.addons,
        vec![addon1.to_owned(), addon2.to_owned()],
        "addons not changed when the addons are locked"
    );
    assert!(
        REQUESTS.read().unwrap().is_empty(),
        "No requests have been sent"
    );
}
