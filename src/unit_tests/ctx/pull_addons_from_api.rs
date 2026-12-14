use crate::constants::{OFFICIAL_ADDONS, PROFILE_STORAGE_KEY};
use crate::models::ctx::Ctx;
use crate::runtime::msg::{Action, ActionCtx, Event, Internal, Msg};
use crate::runtime::{
    Effect, EffectFuture, Effects, Env, EnvError, EnvFuture, EnvFutureExt, Runtime, RuntimeAction,
    RuntimeEvent, TryEnvFuture, Update,
};
use crate::types::addon::{Descriptor, Manifest};
use crate::types::api::{APIRequest, APIResult, CollectionResponse, SuccessResponse};
use crate::types::content_settings::ContentSettingsBucket;
use crate::types::events::DismissedEventsBucket;
use crate::types::library::LibraryBucket;
use crate::types::notifications::NotificationsBucket;
use crate::types::profile::{Auth, AuthKey, GDPRConsent, Profile, User, UserFeatures};
use crate::types::search_history::SearchHistoryBucket;
use crate::types::server_urls::ServerUrlsBucket;
use crate::types::stream_presets::StreamPresetsBucket;
use crate::types::streams::StreamsBucket;
use crate::types::True;
use crate::unit_tests::{
    default_fetch_handler, Request, TestEnv, FETCH_HANDLER, REQUESTS, STORAGE,
};
use futures::{channel::mpsc::Receiver, executor::block_on, future};
use semver::Version;
use std::any::Any;
use std::sync::atomic::{AtomicUsize, Ordering};
use stremio_derive::Model;
use url::Url;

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
            features: Some(UserFeatures {
                profiles: 2,
                catalog_weights: false,
                stream_presets: false,
                downloads: false,
            }),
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

fn mock_addons_api(pull: fn() -> Result<CollectionResponse, EnvError>) {
    *FETCH_HANDLER.write().unwrap() =
        Box::new(move |request: Request| match request.url.as_str() {
            "https://api.strem.io/api/addonCollectionGet" => future::ready(
                pull().map(|response| Box::new(APIResult::Ok(response)) as Box<dyn Any + Send>),
            )
            .boxed_env(),
            "https://api.strem.io/api/addonCollectionSet" => {
                future::ok(Box::new(APIResult::Ok(SuccessResponse { success: True }))
                    as Box<dyn Any + Send>)
                .boxed_env()
            }
            _ => default_fetch_handler(request),
        });
}

fn empty_collection() -> Result<CollectionResponse, EnvError> {
    Ok(CollectionResponse {
        addons: vec![],
        last_modified: TestEnv::now(),
    })
}

fn token_login(key: &str, user_id: &str) -> Msg {
    Msg::Internal(Internal::UserAPIResult {
        request: APIRequest::GetUser {
            auth_key: AuthKey(key.to_owned()),
        },
        result: Ok(User {
            id: user_id.into(),
            ..test_auth().user
        }),
        overwritten: true,
    })
}

fn assert_pull_is_discarded_after(msgs: Vec<Msg>) {
    let mut ctx = Ctx {
        profile: Profile {
            auth: Some(test_auth()),
            addons: vec![test_addon()],
            ..Default::default()
        },
        ..Ctx::default()
    };
    let pull = pull_future(<Ctx as Update<TestEnv>>::update(
        &mut ctx,
        &Msg::Action(Action::Ctx(ActionCtx::PullAddonsFromAPI)),
    ));
    for msg in &msgs {
        <Ctx as Update<TestEnv>>::update(&mut ctx, msg);
    }
    let effects = <Ctx as Update<TestEnv>>::update(&mut ctx, &block_on(pull));

    assert_eq!(ctx.profile.addons, vec![test_addon()], "addons are kept");
    assert!(!ctx.profile.addons_locked, "addons are not locked");
    assert!(!effects.has_changed, "the model is not changed");
    let events = effects
        .into_iter()
        .filter_map(|effect| match effect {
            Effect::Msg(msg) => match *msg {
                Msg::Event(event) => Some(event),
                _ => None,
            },
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        events,
        vec![Event::AddonsPulledFromAPI {
            transport_urls: vec![]
        }],
        "clients waiting for the pull are notified"
    );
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

#[test]
fn stale_pull_emits_an_empty_addons_pulled_event() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    for pull in [empty_collection, || {
        Err(EnvError::Fetch("offline".to_owned()))
    }] {
        mock_addons_api(pull);
        assert_pull_is_discarded_after(vec![Msg::Action(Action::Ctx(
            ActionCtx::PullAddonsFromAPI,
        ))]);
    }
}

#[test]
fn delayed_pull_is_discarded_after_an_addons_push() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    mock_addons_api(empty_collection);
    assert_pull_is_discarded_after(vec![Msg::Action(Action::Ctx(ActionCtx::PushAddonsToAPI))]);
}

#[test]
fn delayed_pull_is_discarded_after_an_all_profiles_push_without_a_local_change() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    mock_addons_api(empty_collection);
    assert_pull_is_discarded_after(vec![Msg::Internal(Internal::InstallAddon {
        addon: test_addon(),
        update_all_profiles: true,
    })]);
    assert_pull_is_discarded_after(vec![Msg::Internal(Internal::UninstallAddon {
        addon: Descriptor {
            transport_url: Url::parse("https://absent_addon/manifest.json").unwrap(),
            ..test_addon()
        },
        update_all_profiles: true,
    })]);
}

#[test]
fn delayed_pull_is_discarded_after_switching_back_to_its_session() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    mock_addons_api(empty_collection);
    for other_user_id in ["other_user_id", "user_id"] {
        assert_pull_is_discarded_after(vec![
            token_login("other_auth_key", other_user_id),
            token_login("auth_key", "user_id"),
        ]);
    }
}

#[test]
fn actionctx_pulladdonsfromapi_deduplicates_addons() {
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
                let first = OFFICIAL_ADDONS.first().unwrap();
                let second = OFFICIAL_ADDONS.get(1).unwrap();
                let mut duplicate = first.to_owned();
                duplicate.manifest.name = "Duplicate".to_owned();
                let payload = serde_json::json!({
                    "result": {
                        "addons": [first, second, duplicate],
                        "lastModified": TestEnv::now(),
                    }
                });
                let response: APIResult<CollectionResponse> =
                    serde_json::from_value(payload).unwrap();
                future::ok(Box::new(response) as Box<dyn Any + Send>).boxed_env()
            }
            _ => default_fetch_handler(request),
        }
    }
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);
    let expected = vec![
        OFFICIAL_ADDONS.first().unwrap().to_owned(),
        OFFICIAL_ADDONS.get(1).unwrap().to_owned(),
    ];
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
        expected,
        "addons deduplicated in memory"
    );
    assert!(
        STORAGE
            .read()
            .unwrap()
            .get(PROFILE_STORAGE_KEY)
            .is_some_and(|data| serde_json::from_str::<Profile>(data).unwrap().addons == expected),
        "addons deduplicated in storage"
    );
}
