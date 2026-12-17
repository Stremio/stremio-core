use crate::constants::{LIBRARY_RECENT_STORAGE_KEY, LIBRARY_STORAGE_KEY, PROFILE_STORAGE_KEY};
use crate::models::ctx::Ctx;
use crate::runtime::msg::{Action, ActionCtx};
use crate::runtime::{EnvFutureExt, Runtime, RuntimeAction, TryEnvFuture};
use crate::types::api::{APIResult, SuccessResponse};
use crate::types::library::LibraryBucket;
use crate::types::profile::{Profile, Settings};
use crate::types::True;
use crate::unit_tests::{
    auth_fixture, ctx_fixture, default_fetch_handler, Request, TestEnv, FETCH_HANDLER, REQUESTS,
    STORAGE,
};
use futures::future;
use std::any::Any;
use stremio_derive::Model;

#[test]
fn actionctx_logout() {
    #[derive(Model, Clone, Default)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }
    fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        match request {
            Request {
                url, method, body, ..
            } if url == "https://api.strem.io/api/logout"
                && method == "POST"
                && body == "{\"type\":\"Logout\",\"authKey\":\"auth_key\"}" =>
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
    let profile = Profile {
        auth: Some(auth_fixture()),
        ..Default::default()
    };
    let library = LibraryBucket {
        uid: profile.uid(),
        ..Default::default()
    };
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);
    STORAGE.write().unwrap().insert(
        PROFILE_STORAGE_KEY.to_owned(),
        serde_json::to_string(&profile).unwrap(),
    );
    STORAGE.write().unwrap().insert(
        LIBRARY_RECENT_STORAGE_KEY.to_owned(),
        serde_json::to_string(&LibraryBucket::new(profile.uid(), vec![])).unwrap(),
    );
    STORAGE.write().unwrap().insert(
        LIBRARY_STORAGE_KEY.to_owned(),
        serde_json::to_string(&LibraryBucket::new(profile.uid(), vec![])).unwrap(),
    );
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: ctx_fixture(profile, library),
        },
        vec![],
        1000,
    );
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::Logout),
        })
    });
    let logged_out_profile = Profile {
        inactive_settings: [("user_id".to_owned(), Settings::default())].into(),
        ..Default::default()
    };
    assert_eq!(
        runtime.model().unwrap().ctx.profile,
        logged_out_profile,
        "profile updated successfully in memory"
    );
    assert_eq!(
        runtime.model().unwrap().ctx.library,
        Default::default(),
        "library updated successfully in memory"
    );
    assert!(
        STORAGE
            .read()
            .unwrap()
            .get(PROFILE_STORAGE_KEY)
            .is_some_and(|data| {
                serde_json::from_str::<Profile>(data).unwrap() == logged_out_profile
            }),
        "profile updated successfully in storage"
    );
    assert!(
        STORAGE
            .read()
            .unwrap()
            .get(LIBRARY_RECENT_STORAGE_KEY)
            .is_some_and(|data| {
                serde_json::from_str::<LibraryBucket>(data).unwrap() == Default::default()
            }),
        "recent library updated successfully in storage"
    );
    assert!(
        STORAGE
            .read()
            .unwrap()
            .get(LIBRARY_STORAGE_KEY)
            .is_some_and(|data| {
                serde_json::from_str::<LibraryBucket>(data).unwrap() == Default::default()
            }),
        "library updated successfully in storage"
    );
    assert_eq!(
        REQUESTS.read().unwrap().len(),
        1,
        "One request has been sent"
    );
    assert_eq!(
        REQUESTS.read().unwrap().first().unwrap().to_owned(),
        Request {
            url: "https://api.strem.io/api/logout".to_owned(),
            method: "POST".to_owned(),
            body: "{\"type\":\"Logout\",\"authKey\":\"auth_key\"}".to_owned(),
            ..Default::default()
        },
        "Logout request has been sent"
    );
}
