use stremio_derive::Model;
use url::Url;

use crate::{
    constants::{
        CATALOG_RESOURCE_NAME, CONTENT_SETTINGS_STORAGE_KEY, META_RESOURCE_NAME, SEARCH_EXTRA_NAME,
        STREAM_RESOURCE_NAME,
    },
    models::ctx::Ctx,
    runtime::msg::{Action, ActionCtx},
    runtime::{Env, EnvFutureExt, Runtime, RuntimeAction, TryEnvFuture},
    types::{
        addon::{Descriptor, Manifest, ManifestCatalog, ManifestExtra, ManifestResource},
        api::{APIResult, SuccessResponse},
        content_settings::{
            ContentSettings, ContentSettingsBucket, ContentSettingsGroup, ContentSettingsKey,
        },
        profile::{Auth, AuthKey, Profile, User, UserId},
        True,
    },
    unit_tests::{default_fetch_handler, TestEnv, FETCH_HANDLER, STORAGE},
};
use futures::future;
use std::any::Any;

fn create_board_addon() -> Descriptor {
    Descriptor {
        manifest: Manifest {
            id: "board_addon".into(),
            version: semver::Version::new(1, 0, 0),
            name: "Board Addon".to_owned(),
            contact_email: None,
            description: None,
            logo: None,
            background: None,
            types: vec!["movie".to_string()],
            resources: vec![
                ManifestResource::Short(CATALOG_RESOURCE_NAME.to_string()),
                ManifestResource::Short(META_RESOURCE_NAME.to_string()),
            ],
            id_prefixes: None,
            catalogs: vec![ManifestCatalog {
                id: "movies".to_string(),
                r#type: "movie".to_string(),
                name: None,
                extra: ManifestExtra::Short {
                    required: vec![],
                    supported: vec![],
                },
            }],
            addon_catalogs: vec![],
            behavior_hints: Default::default(),
        },
        transport_url: Url::parse("https://board-addon.com/manifest.json").unwrap(),
        flags: Default::default(),
    }
}

fn create_search_addon() -> Descriptor {
    Descriptor {
        manifest: Manifest {
            id: "search_addon".into(),
            version: semver::Version::new(1, 0, 0),
            name: "Search Addon".to_owned(),
            contact_email: None,
            description: None,
            logo: None,
            background: None,
            types: vec!["movie".to_string()],
            resources: vec![
                ManifestResource::Short(CATALOG_RESOURCE_NAME.to_string()),
                ManifestResource::Short(META_RESOURCE_NAME.to_string()),
            ],
            id_prefixes: None,
            catalogs: vec![ManifestCatalog {
                id: "search".to_string(),
                r#type: "movie".to_string(),
                name: None,
                extra: ManifestExtra::Short {
                    required: vec![SEARCH_EXTRA_NAME.to_string()],
                    supported: vec![SEARCH_EXTRA_NAME.to_string()],
                },
            }],
            addon_catalogs: vec![],
            behavior_hints: Default::default(),
        },
        transport_url: Url::parse("https://search-addon.com/manifest.json").unwrap(),
        flags: Default::default(),
    }
}

fn create_streams_addon() -> Descriptor {
    Descriptor {
        manifest: Manifest {
            id: "streams_addon".into(),
            version: semver::Version::new(1, 0, 0),
            name: "Streams Addon".to_owned(),
            contact_email: None,
            description: None,
            logo: None,
            background: None,
            types: vec!["movie".to_string()],
            resources: vec![ManifestResource::Short(STREAM_RESOURCE_NAME.to_string())],
            id_prefixes: None,
            catalogs: vec![],
            addon_catalogs: vec![],
            behavior_hints: Default::default(),
        },
        transport_url: Url::parse("https://streams-addon.com/manifest.json").unwrap(),
        flags: Default::default(),
    }
}

fn create_premium_user() -> User {
    User {
        id: "premium_user".into(),
        email: "premium@example.com".to_owned(),
        fb_id: None,
        apple_id: None,
        avatar: None,
        last_modified: TestEnv::now(),
        date_registered: TestEnv::now(),
        trakt: None,
        premium_expire: Some(TestEnv::now() + chrono::Duration::days(365)),
        gdpr_consent: Default::default(),
        ..Default::default()
    }
}

fn create_non_premium_user() -> User {
    User {
        id: "non_premium_user".into(),
        email: "non-premium@example.com".to_owned(),
        fb_id: None,
        apple_id: None,
        avatar: None,
        last_modified: TestEnv::now(),
        date_registered: TestEnv::now(),
        trakt: None,
        premium_expire: Some(TestEnv::now() - chrono::Duration::days(1)),
        gdpr_consent: Default::default(),
        ..Default::default()
    }
}

fn create_premium_profile() -> Profile {
    Profile {
        auth: Some(Auth {
            key: AuthKey("premium_auth_key".to_owned()),
            user: create_premium_user(),
        }),
        addons: vec![
            create_board_addon(),
            create_search_addon(),
            create_streams_addon(),
        ],
        ..Default::default()
    }
}

fn create_non_premium_profile() -> Profile {
    Profile {
        auth: Some(Auth {
            key: AuthKey("non_premium_auth_key".to_owned()),
            user: create_non_premium_user(),
        }),
        addons: vec![
            create_board_addon(),
            create_search_addon(),
            create_streams_addon(),
        ],
        ..Default::default()
    }
}

#[test]
fn test_update_content_position_premium_user() {
    #[derive(Model, Clone, Debug)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");

    fn fetch_handler(request: crate::unit_tests::Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        match request {
            crate::unit_tests::Request {
                url, method, body, ..
            } if url == "https://api.strem.io/api/premiumPrefs"
                && method == "POST"
                && body.contains("saveCatalogWeights") =>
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
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);

    let mut content_settings = ContentSettingsBucket::new(Some(UserId("premium_user".to_string())));

    let board_key1 = ContentSettingsKey::from((
        &ContentSettingsGroup::Board,
        &create_board_addon(),
        &create_board_addon().manifest.catalogs[0],
    ));

    let mut board_addon2 = create_board_addon();
    board_addon2.manifest.id = "board_addon2".into();
    board_addon2.transport_url = Url::parse("https://board-addon2.com/manifest.json").unwrap();

    let board_key2 = ContentSettingsKey::from((
        &ContentSettingsGroup::Board,
        &board_addon2,
        &board_addon2.manifest.catalogs[0],
    ));

    content_settings.add(
        board_key1.clone(),
        ContentSettings {
            group: ContentSettingsGroup::Board,
            position: 0,
            hidden: false,
            title: None,
        },
    );
    content_settings.add(
        board_key2.clone(),
        ContentSettings {
            group: ContentSettingsGroup::Board,
            position: 1,
            hidden: false,
            title: None,
        },
    );

    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile: create_premium_profile(),
                content_settings,
                ..Ctx::default()
            },
        },
        vec![],
        1000,
    );

    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::UpdateContentPosition {
                key: board_key1.clone(),
                position: 1,
            }),
        })
    });

    let updated_content_settings = &runtime.model().unwrap().ctx.content_settings;

    assert_eq!(
        updated_content_settings
            .get(board_key1.clone())
            .unwrap()
            .position,
        1,
        "Board catalog position should be updated to 1"
    );

    assert_eq!(
        updated_content_settings
            .get(board_key2.clone())
            .unwrap()
            .position,
        0,
        "Second board catalog position should be updated to 0"
    );
}

#[test]
fn test_update_content_position_non_premium_user() {
    #[derive(Model, Clone, Debug)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");

    let mut content_settings =
        ContentSettingsBucket::new(Some(UserId("non_premium_user".to_string())));

    let board_key = ContentSettingsKey::from((
        &ContentSettingsGroup::Board,
        &create_board_addon(),
        &create_board_addon().manifest.catalogs[0],
    ));

    content_settings.add(
        board_key.clone(),
        ContentSettings {
            group: ContentSettingsGroup::Board,
            position: 0,
            hidden: false,
            title: None,
        },
    );

    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile: create_non_premium_profile(),
                content_settings,
                ..Ctx::default()
            },
        },
        vec![],
        1000,
    );

    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::UpdateContentPosition {
                key: board_key.clone(),
                position: 1,
            }),
        })
    });

    let updated_content_settings = &runtime.model().unwrap().ctx.content_settings;

    assert_eq!(
        updated_content_settings
            .get(board_key.clone())
            .unwrap()
            .position,
        0,
        "Board catalog position should NOT be updated for non-premium user"
    );
}

#[test]
fn test_update_content_visibility_premium_user() {
    #[derive(Model, Clone, Debug)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");

    fn fetch_handler(request: crate::unit_tests::Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        match request {
            crate::unit_tests::Request {
                url, method, body, ..
            } if url == "https://api.strem.io/api/premiumPrefs"
                && method == "POST"
                && body.contains("saveCatalogWeights") =>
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
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);

    let mut content_settings = ContentSettingsBucket::new(Some(UserId("premium_user".to_string())));

    let board_key = ContentSettingsKey::from((
        &ContentSettingsGroup::Board,
        &create_board_addon(),
        &create_board_addon().manifest.catalogs[0],
    ));

    content_settings.add(
        board_key.clone(),
        ContentSettings {
            group: ContentSettingsGroup::Board,
            position: 0,
            hidden: false,
            title: None,
        },
    );

    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile: create_premium_profile(),
                content_settings,
                ..Ctx::default()
            },
        },
        vec![],
        1000,
    );

    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::UpdateContentVisibility {
                key: board_key.clone(),
                state: false, // false means hidden
            }),
        })
    });

    let updated_content_settings = &runtime.model().unwrap().ctx.content_settings;

    assert!(
        updated_content_settings
            .get(board_key.clone())
            .unwrap()
            .hidden,
        "Board catalog should be hidden"
    );

    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::UpdateContentVisibility {
                key: board_key.clone(),
                state: true, // true means visible
            }),
        })
    });

    let updated_content_settings = &runtime.model().unwrap().ctx.content_settings;

    assert!(
        !updated_content_settings
            .get(board_key.clone())
            .unwrap()
            .hidden,
        "Board catalog should be visible"
    );
}

#[test]
fn test_update_content_visibility_non_premium_user() {
    #[derive(Model, Clone, Debug)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");

    let mut content_settings =
        ContentSettingsBucket::new(Some(UserId("non_premium_user".to_string())));

    let board_key = ContentSettingsKey::from((
        &ContentSettingsGroup::Board,
        &create_board_addon(),
        &create_board_addon().manifest.catalogs[0],
    ));

    content_settings.add(
        board_key.clone(),
        ContentSettings {
            group: ContentSettingsGroup::Board,
            position: 0,
            hidden: false,
            title: None,
        },
    );

    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile: create_non_premium_profile(),
                content_settings,
                ..Ctx::default()
            },
        },
        vec![],
        1000,
    );

    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::UpdateContentVisibility {
                key: board_key.clone(),
                state: false,
            }),
        })
    });

    let updated_content_settings = &runtime.model().unwrap().ctx.content_settings;

    assert!(
        !updated_content_settings
            .get(board_key.clone())
            .unwrap()
            .hidden,
        "Board catalog visibility should NOT be updated for non-premium user"
    );
}

#[test]
fn test_update_content_title_premium_user() {
    #[derive(Model, Clone, Debug)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");

    fn fetch_handler(request: crate::unit_tests::Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        match request {
            crate::unit_tests::Request {
                url, method, body, ..
            } if url == "https://api.strem.io/api/premiumPrefs"
                && method == "POST"
                && body.contains("saveCatalogWeights") =>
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
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);

    let mut content_settings = ContentSettingsBucket::new(Some(UserId("premium_user".to_string())));

    let board_key = ContentSettingsKey::from((
        &ContentSettingsGroup::Board,
        &create_board_addon(),
        &create_board_addon().manifest.catalogs[0],
    ));

    content_settings.add(
        board_key.clone(),
        ContentSettings {
            group: ContentSettingsGroup::Board,
            position: 0,
            hidden: false,
            title: None,
        },
    );

    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile: create_premium_profile(),
                content_settings,
                ..Ctx::default()
            },
        },
        vec![],
        1000,
    );

    let new_title = "My Custom Title";
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::UpdateContentTitle {
                key: board_key.clone(),
                name: Some(new_title.to_string()),
            }),
        })
    });

    let updated_content_settings = &runtime.model().unwrap().ctx.content_settings;

    assert_eq!(
        updated_content_settings
            .get(board_key.clone())
            .unwrap()
            .title,
        Some(new_title.to_string()),
        "Board catalog title should be updated"
    );

    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::UpdateContentTitle {
                key: board_key.clone(),
                name: None,
            }),
        })
    });

    let updated_content_settings = &runtime.model().unwrap().ctx.content_settings;

    assert_eq!(
        updated_content_settings
            .get(board_key.clone())
            .unwrap()
            .title,
        None,
        "Board catalog title should be updated to None"
    );
}

#[test]
fn test_update_content_title_non_premium_user() {
    #[derive(Model, Clone, Debug)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");

    let mut content_settings =
        ContentSettingsBucket::new(Some(UserId("non_premium_user".to_string())));

    let board_key = ContentSettingsKey::from((
        &ContentSettingsGroup::Board,
        &create_board_addon(),
        &create_board_addon().manifest.catalogs[0],
    ));

    content_settings.add(
        board_key.clone(),
        ContentSettings {
            group: ContentSettingsGroup::Board,
            position: 0,
            hidden: false,
            title: None,
        },
    );

    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile: create_non_premium_profile(),
                content_settings,
                ..Ctx::default()
            },
        },
        vec![],
        1000,
    );

    let new_title = "My Custom Title";
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::UpdateContentTitle {
                key: board_key.clone(),
                name: Some(new_title.to_string()),
            }),
        })
    });

    let updated_content_settings = &runtime.model().unwrap().ctx.content_settings;

    assert_eq!(
        updated_content_settings
            .get(board_key.clone())
            .unwrap()
            .title,
        None,
        "Board catalog title should NOT be updated for non-premium user"
    );
}

#[test]
fn test_content_settings_storage_sync() {
    #[derive(Model, Clone, Debug)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");

    fn fetch_handler(request: crate::unit_tests::Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        match request {
            crate::unit_tests::Request {
                url, method, body, ..
            } if url == "https://api.strem.io/api/premiumPrefs"
                && method == "POST"
                && body.contains("saveCatalogWeights") =>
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
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);

    let mut content_settings = ContentSettingsBucket::new(Some(UserId("premium_user".to_string())));

    let board_key = ContentSettingsKey::from((
        &ContentSettingsGroup::Board,
        &create_board_addon(),
        &create_board_addon().manifest.catalogs[0],
    ));

    content_settings.add(
        board_key.clone(),
        ContentSettings {
            group: ContentSettingsGroup::Board,
            position: 0,
            hidden: false,
            title: Some("Original Title".to_string()),
        },
    );

    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile: create_premium_profile(),
                content_settings,
                ..Ctx::default()
            },
        },
        vec![],
        1000,
    );

    let new_title = "Updated Title";
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::UpdateContentTitle {
                key: board_key.clone(),
                name: Some(new_title.to_string()),
            }),
        })
    });

    let storage_guard = STORAGE.read().unwrap();
    let storage_content = storage_guard
        .get(CONTENT_SETTINGS_STORAGE_KEY)
        .expect("Content settings should be saved to storage");

    let saved_content_settings: ContentSettingsBucket =
        serde_json::from_str(storage_content).unwrap();

    assert_eq!(
        saved_content_settings.items.get(&board_key).unwrap().title,
        Some(new_title.to_string()),
        "Content settings should be saved to storage with updated title"
    );
}

#[test]
fn test_logout_clears_content_settings() {
    #[derive(Model, Clone, Debug)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");

    let mut content_settings = ContentSettingsBucket::new(Some(UserId("premium_user".to_string())));

    let board_key = ContentSettingsKey::from((
        &ContentSettingsGroup::Board,
        &create_board_addon(),
        &create_board_addon().manifest.catalogs[0],
    ));

    content_settings.add(
        board_key.clone(),
        ContentSettings {
            group: ContentSettingsGroup::Board,
            position: 0,
            hidden: false,
            title: Some("Test Title".to_string()),
        },
    );

    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile: create_premium_profile(),
                content_settings,
                ..Ctx::default()
            },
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

    let updated_content_settings = &runtime.model().unwrap().ctx.content_settings;

    assert_eq!(
        updated_content_settings.items.len(),
        0,
        "Content settings should be cleared on logout"
    );
    assert_eq!(
        updated_content_settings.uid, None,
        "Content settings UID should be cleared on logout"
    );
}

#[test]
fn test_profile_change_updates_content_settings() {
    #[derive(Model, Clone, Debug)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");

    let content_settings = ContentSettingsBucket::new(Some(UserId("premium_user".to_string())));

    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile: create_premium_profile(),
                content_settings,
                ..Ctx::default()
            },
        },
        vec![],
        1000,
    );

    let initial_content_settings = runtime.model().unwrap().ctx.content_settings.clone();

    assert!(
        !initial_content_settings.items.is_empty(),
        "Content settings should be populated from profile addons"
    );

    let groups: std::collections::HashSet<_> = initial_content_settings
        .items
        .values()
        .map(|settings| &settings.group)
        .collect();

    assert!(
        groups.contains(&ContentSettingsGroup::Board),
        "Should have Board group content settings"
    );
    assert!(
        groups.contains(&ContentSettingsGroup::Search),
        "Should have Search group content settings"
    );
    assert!(
        groups.contains(&ContentSettingsGroup::Streams),
        "Should have Streams group content settings"
    );
}
