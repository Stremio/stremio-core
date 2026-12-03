use std::any::Any;
use std::sync::atomic::{AtomicUsize, Ordering};

use futures::{channel::mpsc::Receiver, executor::block_on, future};
use semver::Version;
use stremio_derive::Model;
use url::Url;

use crate::{
    constants::{OFFICIAL_ADDONS, PROFILE_STORAGE_KEY},
    models::ctx::Ctx,
    runtime::{
        msg::{Action, ActionCtx, Msg},
        Effect, EffectFuture, Effects, Env, EnvError, EnvFuture, EnvFutureExt, Runtime,
        RuntimeAction, RuntimeEvent, TryEnvFuture, Update,
    },
    types::{
        addon::{Descriptor, Manifest},
        api::{APIResult, CollectionResponse, SuccessResponse},
        content_settings::ContentSettingsBucket,
        events::DismissedEventsBucket,
        library::LibraryBucket,
        notifications::NotificationsBucket,
        profile::{Auth, AuthKey, GDPRConsent, Profile, User},
        search_history::SearchHistoryBucket,
        server_urls::ServerUrlsBucket,
        stream_presets::StreamPresetsBucket,
        streams::StreamsBucket,
        True,
    },
    unit_tests::{default_fetch_handler, Request, TestEnv, FETCH_HANDLER, REQUESTS, STORAGE},
};

#[derive(Model, Clone, Default)]
#[model(TestEnv)]
struct PullAddonsTestModel {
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

fn test_addon() -> Descriptor {
    Descriptor {
        manifest: Manifest {
            id: "test_addon".to_owned(),
            version: Version::new(0, 0, 1),
            ..OFFICIAL_ADDONS.first().unwrap().manifest.to_owned()
        },
        transport_url: Url::parse("https://test_addon/manifest.json").unwrap(),
        flags: Default::default(),
    }
}

fn runtime_with_profile(
    profile: Profile,
) -> (
    Runtime<TestEnv, PullAddonsTestModel>,
    Receiver<RuntimeEvent<TestEnv, PullAddonsTestModel>>,
) {
    Runtime::<TestEnv, _>::new(
        PullAddonsTestModel {
            ctx: Ctx {
                profile,
                ..Ctx::default()
            },
        },
        vec![],
        1000,
    )
}

fn pull_future(effects: Effects) -> EnvFuture<'static, Msg> {
    effects
        .into_iter()
        .find_map(|effect| match effect {
            Effect::Future(EffectFuture::Concurrent(future)) => Some(future),
            _ => None,
        })
        .expect("expected a pull request")
}

#[test]
fn actionctx_pulladdonsfromapi() {
    #[derive(Model, Clone, Default)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }
    let official_addon = OFFICIAL_ADDONS.first().unwrap();
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx::new(
                Profile {
                    addons: vec![Descriptor {
                        manifest: Manifest {
                            version: Version::new(0, 0, 1),
                            ..official_addon.manifest.to_owned()
                        },
                        transport_url: Url::parse("https://transport_url").unwrap(),
                        flags: official_addon.flags.to_owned(),
                    }],
                    ..Default::default()
                },
                LibraryBucket::default(),
                StreamsBucket::default(),
                ContentSettingsBucket::default(),
                StreamPresetsBucket::default(),
                ServerUrlsBucket::new::<TestEnv>(None),
                NotificationsBucket::new::<TestEnv>(None, vec![]),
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
            action: Action::Ctx(ActionCtx::PullAddonsFromAPI),
        })
    });
    assert_eq!(
        runtime.model().unwrap().ctx.profile.addons,
        vec![official_addon.to_owned()],
        "addons updated successfully in memory"
    );
    assert!(
        STORAGE
            .read()
            .unwrap()
            .get(PROFILE_STORAGE_KEY)
            .is_some_and(|data| {
                serde_json::from_str::<Profile>(data).unwrap().addons
                    == vec![official_addon.to_owned()]
            }),
        "addons updated successfully in storage"
    );
    assert!(
        REQUESTS.read().unwrap().is_empty(),
        "No requests have been sent"
    );
}

#[test]
fn actionctx_pulladdonsfromapi_with_user() {
    #[derive(Model, Clone, Default)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }
    fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        match request {
            Request {
                url, method, body, ..
            } if url == "https://api.strem.io/api/addonCollectionGet"
                && method == "POST"
                && body == "{\"type\":\"AddonCollectionGet\",\"authKey\":\"auth_key\",\"update\":true}" =>
            {
                future::ok(Box::new(APIResult::Ok(CollectionResponse {
                        addons: OFFICIAL_ADDONS.to_owned(),
                        last_modified: TestEnv::now(),
                    },
                )) as Box<dyn Any + Send>).boxed_env()
            }
            _ => default_fetch_handler(request),
        }
    }
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx::new(
                Profile {
                    auth: Some(Auth {
                        key: AuthKey("auth_key".to_owned()),
                        user: User {
                            id: "user_id".into(),
                            email: "user_email".to_owned(),
                            fb_id: None,
                            apple_id: None,
                            avatar: None,
                            last_modified: TestEnv::now(),
                            date_registered: TestEnv::now(),
                            trakt: None,
                            premium_expire: None,
                            gdpr_consent: GDPRConsent {
                                tos: true,
                                privacy: true,
                                marketing: true,
                                from: Some("tests".to_owned()),
                            },
                            ..Default::default()
                        },
                    }),
                    addons: vec![Descriptor {
                        manifest: Manifest {
                            id: "id".into(),
                            version: Version::new(0, 0, 1),
                            name: "name".to_owned(),
                            contact_email: None,
                            description: None,
                            logo: None,
                            background: None,
                            types: vec![],
                            resources: vec![],
                            id_prefixes: None,
                            catalogs: vec![],
                            addon_catalogs: vec![],
                            behavior_hints: Default::default(),
                        },
                        transport_url: Url::parse("https://transport_url").unwrap(),
                        flags: Default::default(),
                    }],
                    ..Default::default()
                },
                LibraryBucket::default(),
                StreamsBucket::default(),
                ContentSettingsBucket::default(),
                StreamPresetsBucket::default(),
                ServerUrlsBucket::new::<TestEnv>(None),
                NotificationsBucket::new::<TestEnv>(None, vec![]),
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
            action: Action::Ctx(ActionCtx::PullAddonsFromAPI),
        })
    });
    assert_eq!(
        runtime.model().unwrap().ctx.profile.addons,
        OFFICIAL_ADDONS.to_owned(),
        "addons updated successfully in memory"
    );
    assert!(
        STORAGE
            .read()
            .unwrap()
            .get(PROFILE_STORAGE_KEY)
            .is_some_and(|data| {
                serde_json::from_str::<Profile>(data).unwrap().addons == OFFICIAL_ADDONS.to_owned()
            }),
        "addons updated successfully in storage"
    );
    assert_eq!(
        REQUESTS.read().unwrap().len(),
        1,
        "One request has been sent"
    );
    assert_eq!(
        REQUESTS.read().unwrap().first().unwrap().url,
        "https://api.strem.io/api/addonCollectionGet".to_owned(),
        "addonCollectionGet request has been sent"
    );
}

#[test]
fn delayed_pull_does_not_override_a_local_install() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(|request: Request| match request.url.as_str() {
        "https://api.strem.io/api/addonCollectionGet" => future::lazy(|_| {
            let result: Result<Box<dyn Any + Send>, EnvError> =
                Ok(Box::new(APIResult::Ok(CollectionResponse {
                    addons: vec![],
                    last_modified: TestEnv::now(),
                })));
            result
        })
        .boxed_env(),
        "https://api.strem.io/api/addonCollectionSet" => {
            let result: Result<Box<dyn Any + Send>, EnvError> =
                Ok(Box::new(APIResult::Ok(SuccessResponse { success: True })));
            future::ready(result).boxed_env()
        }
        _ => default_fetch_handler(request),
    });
    let addon = test_addon();
    let (runtime, _rx) = runtime_with_profile(Profile {
        auth: Some(test_auth()),
        addons: vec![],
        ..Default::default()
    });

    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::PullAddonsFromAPI),
        });
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::InstallAddon(addon.to_owned())),
        });
    });

    assert_eq!(
        runtime.model().unwrap().ctx.profile.addons,
        vec![addon.to_owned()],
        "a delayed collection pull must not remove an addon installed while it was in flight"
    );
    assert!(
        STORAGE
            .read()
            .unwrap()
            .get(PROFILE_STORAGE_KEY)
            .is_some_and(|data| {
                serde_json::from_str::<Profile>(data).unwrap().addons == vec![addon.to_owned()]
            }),
        "the installed addon stays in storage"
    );
}

#[test]
fn delayed_pull_does_not_restore_an_addon_uninstalled_while_it_was_in_flight() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let addon = test_addon();
    let pulled_addons = vec![addon.to_owned()];
    *FETCH_HANDLER.write().unwrap() =
        Box::new(move |request: Request| match request.url.as_str() {
            "https://api.strem.io/api/addonCollectionGet" => {
                let addons = pulled_addons.clone();
                future::lazy(move |_| {
                    let result: Result<Box<dyn Any + Send>, EnvError> =
                        Ok(Box::new(APIResult::Ok(CollectionResponse {
                            addons,
                            last_modified: TestEnv::now(),
                        })));
                    result
                })
                .boxed_env()
            }
            "https://api.strem.io/api/addonCollectionSet" => {
                let result: Result<Box<dyn Any + Send>, EnvError> =
                    Ok(Box::new(APIResult::Ok(SuccessResponse { success: True })));
                future::ready(result).boxed_env()
            }
            _ => default_fetch_handler(request),
        });
    let (runtime, _rx) = runtime_with_profile(Profile {
        auth: Some(test_auth()),
        addons: vec![addon.to_owned()],
        ..Default::default()
    });

    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::PullAddonsFromAPI),
        });
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::UninstallAddon(addon.to_owned())),
        });
    });

    assert!(
        runtime.model().unwrap().ctx.profile.addons.is_empty(),
        "a delayed collection pull must not restore an addon uninstalled while it was in flight"
    );
    assert!(
        STORAGE
            .read()
            .unwrap()
            .get(PROFILE_STORAGE_KEY)
            .is_some_and(|data| {
                serde_json::from_str::<Profile>(data)
                    .unwrap()
                    .addons
                    .is_empty()
            }),
        "the uninstalled addon stays removed in storage"
    );
}

#[test]
fn delayed_pull_failure_does_not_lock_addons_after_a_local_install() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(|request: Request| match request.url.as_str() {
        "https://api.strem.io/api/addonCollectionGet" => {
            let result: Result<Box<dyn Any + Send>, EnvError> =
                Err(EnvError::Fetch("offline".to_owned()));
            future::lazy(move |_| result).boxed_env()
        }
        "https://api.strem.io/api/addonCollectionSet" => {
            let result: Result<Box<dyn Any + Send>, EnvError> =
                Ok(Box::new(APIResult::Ok(SuccessResponse { success: True })));
            future::ready(result).boxed_env()
        }
        _ => default_fetch_handler(request),
    });
    let addon = test_addon();
    let (runtime, _rx) = runtime_with_profile(Profile {
        auth: Some(test_auth()),
        addons: vec![],
        ..Default::default()
    });

    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::PullAddonsFromAPI),
        });
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::InstallAddon(addon.to_owned())),
        });
    });

    let model = runtime.model().unwrap();
    assert_eq!(
        model.ctx.profile.addons,
        vec![addon.to_owned()],
        "the installed addon survives a delayed pull failure"
    );
    assert!(
        !model.ctx.profile.addons_locked,
        "a failure for a superseded pull must not lock addon management"
    );
}

#[test]
fn older_pull_does_not_override_a_newer_pull() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let older_addon = test_addon();
    let newer_addon = Descriptor {
        transport_url: Url::parse("https://newer_addon/manifest.json").unwrap(),
        ..test_addon()
    };
    let calls = AtomicUsize::new(0);
    let older_for_response = older_addon.clone();
    let newer_for_response = newer_addon.clone();
    *FETCH_HANDLER.write().unwrap() =
        Box::new(move |request: Request| match request.url.as_str() {
            "https://api.strem.io/api/addonCollectionGet" => {
                let addons = if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    vec![older_for_response.clone()]
                } else {
                    vec![newer_for_response.clone()]
                };
                future::lazy(move |_| {
                    let result: Result<Box<dyn Any + Send>, EnvError> =
                        Ok(Box::new(APIResult::Ok(CollectionResponse {
                            addons,
                            last_modified: TestEnv::now(),
                        })));
                    result
                })
                .boxed_env()
            }
            _ => default_fetch_handler(request),
        });
    let mut ctx = Ctx {
        profile: Profile {
            auth: Some(test_auth()),
            addons: vec![],
            ..Default::default()
        },
        ..Ctx::default()
    };

    let older_pull = pull_future(<Ctx as Update<TestEnv>>::update(
        &mut ctx,
        &Msg::Action(Action::Ctx(ActionCtx::PullAddonsFromAPI)),
    ));
    let newer_pull = pull_future(<Ctx as Update<TestEnv>>::update(
        &mut ctx,
        &Msg::Action(Action::Ctx(ActionCtx::PullAddonsFromAPI)),
    ));
    let newer_result = block_on(newer_pull);
    <Ctx as Update<TestEnv>>::update(&mut ctx, &newer_result);
    let older_result = block_on(older_pull);
    <Ctx as Update<TestEnv>>::update(&mut ctx, &older_result);

    assert_eq!(
        ctx.profile.addons,
        vec![newer_addon],
        "an older pull resolving after a newer one must not overwrite it"
    );
}
