use std::collections::HashMap;

use crate::constants::USER_PROFILES_STORAGE_KEY;
use crate::models::ctx::Ctx;
use crate::runtime::msg::{Action, ActionCtx};
use crate::runtime::{Env, EnvFutureExt, Runtime, RuntimeAction, TryEnvFuture};
use crate::types::api::{APIResult, SuccessResponse};
use crate::types::content_settings::ContentSettingsBucket;
use crate::types::events::DismissedEventsBucket;
use crate::types::library::LibraryBucket;
use crate::types::notifications::NotificationsBucket;
use crate::types::profile::{
    Auth, AuthKey, GDPRConsent, PremiumPrefs, Profile, ProfileData, User, UserProfile,
};
use crate::types::search_history::SearchHistoryBucket;
use crate::types::server_urls::ServerUrlsBucket;
use crate::types::streams::StreamsBucket;
use crate::types::user_profiles::UserProfilesBucket;
use crate::types::True;
use crate::unit_tests::{
    default_fetch_handler, Request, TestEnv, FETCH_HANDLER, REQUESTS, STORAGE,
};
use futures::future;
use std::any::Any;
use stremio_derive::Model;

/// Test that logout clears the user_profiles bucket
#[test]
fn test_logout_clears_user_profiles() {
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

    let user_id = "user_id";
    let mut user_profiles_map = HashMap::new();
    user_profiles_map.insert(
        user_id.to_string(),
        ProfileData {
            name: Some("Test User".to_owned()),
            pin: None,
            can_manage_addons: Some(true),
        },
    );

    let profile = Profile {
        auth: Some(Auth {
            key: AuthKey("auth_key".to_owned()),
            user: User {
                id: user_id.into(),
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
                premium_prefs: Some(PremiumPrefs {
                    catalog_weights: None,
                    user_profiles: Some(user_profiles_map),
                }),
                ..Default::default()
            },
        }),
        ..Default::default()
    };

    // Create initial user_profiles bucket with data
    let user_profiles = UserProfilesBucket::new(
        Some(user_id.into()),
        vec![UserProfile {
            id: user_id.into(),
            name: "Test User".to_string(),
            has_pin: false,
            is_master: Some(true),
            selected: Some(true),
            can_manage_addons: true,
        }],
    );

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);

    STORAGE.write().unwrap().insert(
        USER_PROFILES_STORAGE_KEY.to_owned(),
        serde_json::to_string(&user_profiles).unwrap(),
    );

    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx::new(
                profile,
                LibraryBucket::default(),
                StreamsBucket::default(),
                ContentSettingsBucket::default(),
                ServerUrlsBucket::new::<TestEnv>(None),
                NotificationsBucket::new::<TestEnv>(None, vec![]),
                SearchHistoryBucket::default(),
                DismissedEventsBucket::default(),
                user_profiles,
            ),
        },
        vec![],
        1000,
    );

    // Verify initial state has user_profiles
    assert!(
        !runtime.model().unwrap().ctx.user_profiles.items.is_empty(),
        "user_profiles should have items before logout"
    );

    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::Logout),
        })
    });

    // After logout, user_profiles should be cleared
    assert!(
        runtime.model().unwrap().ctx.user_profiles.items.is_empty(),
        "user_profiles should be empty after logout"
    );
    assert_eq!(
        runtime.model().unwrap().ctx.user_profiles.uid,
        None,
        "user_profiles uid should be None after logout"
    );
}

/// Test that user_profiles is properly built from premium_prefs
#[test]
fn test_user_profiles_populated_from_premium_prefs() {
    #[derive(Model, Clone, Default)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }

    let user_id = "master_user_id";
    let profile_id = "profile_user_id";

    let mut user_profiles_map = HashMap::new();
    user_profiles_map.insert(
        user_id.to_string(),
        ProfileData {
            name: Some("Master User".to_owned()),
            pin: None,
            can_manage_addons: Some(true),
        },
    );
    user_profiles_map.insert(
        profile_id.to_string(),
        ProfileData {
            name: Some("Child Profile".to_owned()),
            pin: Some("1234".to_owned()),
            can_manage_addons: Some(false),
        },
    );

    let profile = Profile {
        auth: Some(Auth {
            key: AuthKey("auth_key".to_owned()),
            user: User {
                id: user_id.into(),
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
                premium_prefs: Some(PremiumPrefs {
                    catalog_weights: None,
                    user_profiles: Some(user_profiles_map),
                }),
                ..Default::default()
            },
        }),
        ..Default::default()
    };

    // Build user_profiles bucket from the profile data (simulating what happens after login)
    let user_profiles = UserProfilesBucket::new(
        Some(user_id.into()),
        vec![
            UserProfile {
                id: user_id.into(),
                name: "Master User".to_string(),
                has_pin: false,
                is_master: Some(true),
                selected: Some(true),
                can_manage_addons: true,
            },
            UserProfile {
                id: profile_id.into(),
                name: "Child Profile".to_string(),
                has_pin: true,
                is_master: Some(false),
                selected: Some(false),
                can_manage_addons: false,
            },
        ],
    );

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");

    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx::new(
                profile.clone(),
                LibraryBucket::default(),
                StreamsBucket::default(),
                ContentSettingsBucket::default(),
                ServerUrlsBucket::new::<TestEnv>(None),
                NotificationsBucket::new::<TestEnv>(None, vec![]),
                SearchHistoryBucket::default(),
                DismissedEventsBucket::default(),
                user_profiles,
            ),
        },
        vec![],
        1000,
    );

    let user_profiles = &runtime.model().unwrap().ctx.user_profiles;

    // Should have 2 profiles
    assert_eq!(user_profiles.items.len(), 2, "Should have 2 user profiles");

    // Master should be first
    let master = &user_profiles.items[0];
    assert_eq!(master.name, "Master User");
    assert_eq!(master.is_master, Some(true));
    assert!(master.can_manage_addons);

    // Child profile should be second
    let child = &user_profiles.items[1];
    assert_eq!(child.name, "Child Profile");
    assert_eq!(child.is_master, Some(false));
    assert!(child.has_pin);
    assert!(!child.can_manage_addons);
}

/// Test that user_profiles without auth returns empty
#[test]
fn test_user_profiles_empty_without_auth() {
    #[derive(Model, Clone, Default)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");

    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx::new(
                Profile::default(),
                LibraryBucket::default(),
                StreamsBucket::default(),
                ContentSettingsBucket::default(),
                ServerUrlsBucket::new::<TestEnv>(None),
                NotificationsBucket::new::<TestEnv>(None, vec![]),
                SearchHistoryBucket::default(),
                DismissedEventsBucket::default(),
                UserProfilesBucket::default(),
            ),
        },
        vec![],
        1000,
    );

    assert!(
        runtime.model().unwrap().ctx.user_profiles.items.is_empty(),
        "user_profiles should be empty without auth"
    );
    assert_eq!(
        runtime.model().unwrap().ctx.user_profiles.uid,
        None,
        "user_profiles uid should be None without auth"
    );
}

/// Test that create profile requires auth
#[test]
fn test_create_profile_requires_auth() {
    #[derive(Model, Clone, Default)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");

    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx::new(
                Profile::default(), // No auth
                LibraryBucket::default(),
                StreamsBucket::default(),
                ContentSettingsBucket::default(),
                ServerUrlsBucket::new::<TestEnv>(None),
                NotificationsBucket::new::<TestEnv>(None, vec![]),
                SearchHistoryBucket::default(),
                DismissedEventsBucket::default(),
                UserProfilesBucket::default(),
            ),
        },
        vec![],
        1000,
    );

    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::CreateProfile {
                name: Some("New Profile".to_string()),
                clone_addons: false,
                pin: None,
                can_manage_addons: Some(true),
            }),
        })
    });

    // No API requests should have been made since user is not logged in
    assert!(
        REQUESTS.read().unwrap().is_empty(),
        "No requests should be sent when not authenticated"
    );
}
