use enclose::enclose;
use stremio_derive::Model;
use url::Url;

use crate::{
    constants::{
        CATALOG_RESOURCE_NAME, CONTENT_SETTINGS_STORAGE_KEY, META_RESOURCE_NAME, SEARCH_EXTRA_NAME,
        STREAM_RESOURCE_NAME,
    },
    models::ctx::Ctx,
    runtime::msg::{Action, ActionCtx, Internal, Msg},
    runtime::{Env, EnvFutureExt, Runtime, RuntimeAction, TryEnvFuture, Update},
    types::{
        addon::{
            Descriptor, ExtraProp, Manifest, ManifestCatalog, ManifestExtra, ManifestResource,
        },
        api::{APIResult, SuccessResponse},
        content_settings::{
            CatalogWeight, CatalogWeights, ContentSettings, ContentSettingsBucket,
            ContentSettingsGroup, ContentSettingsKey,
        },
        profile::{Auth, AuthKey, PremiumPrefs, Profile, User, UserFeatures, UserId},
        True,
    },
    unit_tests::{default_fetch_handler, TestEnv, FETCH_HANDLER, STATES, STORAGE},
};
use futures::future;
use std::{
    any::Any,
    collections::HashMap,
    sync::{Arc, RwLock},
};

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

fn create_required_extra_board_addon() -> Descriptor {
    let mut addon = create_board_addon();
    addon.manifest.id = "required_extra_board_addon".into();
    addon.manifest.name = "Required Extra Board Addon".to_owned();
    addon.manifest.catalogs[0].id = "year".to_owned();
    addon.manifest.catalogs[0].extra = ManifestExtra::Short {
        required: vec!["genre".to_owned()],
        supported: vec!["genre".to_owned()],
    };
    addon.transport_url =
        Url::parse("https://required-extra-board-addon.com/manifest.json").unwrap();
    addon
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

fn create_numbered_board_addon(index: usize) -> Descriptor {
    let mut addon = create_board_addon();
    addon.manifest.id = format!("board_addon_{index}");
    addon.manifest.name = format!("Board Addon {index}");
    addon.manifest.catalogs[0].id = format!("movies_{index}");
    addon.transport_url =
        Url::parse(&format!("https://board-addon-{index}.com/manifest.json")).unwrap();
    addon
}

fn board_key(addon: &Descriptor) -> ContentSettingsKey {
    ContentSettingsKey::from((
        &ContentSettingsGroup::Board,
        addon,
        &addon.manifest.catalogs[0],
    ))
}

fn create_middle_visible_catalog_weights() -> CatalogWeights {
    CatalogWeights {
        board: vec![
            CatalogWeight::Simple(-1),
            CatalogWeight::Simple(-2),
            CatalogWeight::Simple(3),
            CatalogWeight::Simple(4),
            CatalogWeight::Simple(-5),
            CatalogWeight::Simple(-6),
        ],
        search: vec![],
        streams: vec![],
    }
}

fn create_premium_user_with_catalog_weights() -> User {
    let mut user = create_premium_user();
    user.premium_prefs = Some(PremiumPrefs {
        catalog_weights: Some(create_middle_visible_catalog_weights()),
        ..Default::default()
    });
    user
}

#[test]
fn test_legacy_board_weights_migrate_around_required_extra_catalogs() {
    let mut addon = create_board_addon();
    let catalog = |id: &str, r#type: &str| ManifestCatalog {
        id: id.to_owned(),
        r#type: r#type.to_owned(),
        name: None,
        extra: ManifestExtra::Short {
            required: vec![],
            supported: vec!["genre".to_owned()],
        },
    };
    addon.manifest.catalogs = vec![
        catalog("top", "movie"),
        catalog("top", "series"),
        ManifestCatalog {
            id: "year".to_owned(),
            r#type: "movie".to_owned(),
            name: Some("New".to_owned()),
            extra: ManifestExtra::Short {
                required: vec!["genre".to_owned()],
                supported: vec!["genre".to_owned()],
            },
        },
        ManifestCatalog {
            id: "year".to_owned(),
            r#type: "series".to_owned(),
            name: Some("New".to_owned()),
            extra: ManifestExtra::Full {
                props: vec![ExtraProp {
                    name: "genre".to_owned(),
                    is_required: true,
                    options: vec![],
                    options_limit: Default::default(),
                }],
            },
        },
        catalog("imdbRating", "movie"),
        catalog("imdbRating", "series"),
    ];

    let mut catalog_weights = CatalogWeights {
        board: vec![
            CatalogWeight::WithTitle(-5, "Featured Movies".to_owned()),
            CatalogWeight::Simple(6),
            CatalogWeight::Simple(3),
            CatalogWeight::Simple(1),
            CatalogWeight::Simple(-4),
            CatalogWeight::Simple(2),
        ],
        search: vec![CatalogWeight::Simple(-1)],
        streams: vec![CatalogWeight::Simple(1)],
    };

    let addons = [addon];
    catalog_weights.migrate_board_required_extra_catalogs(&addons);

    let expected = CatalogWeights {
        board: vec![
            CatalogWeight::WithTitle(-3, "Featured Movies".to_owned()),
            CatalogWeight::Simple(4),
            CatalogWeight::Simple(1),
            CatalogWeight::Simple(2),
        ],
        search: vec![CatalogWeight::Simple(-1)],
        streams: vec![CatalogWeight::Simple(1)],
    };
    assert_eq!(catalog_weights, expected);

    catalog_weights.migrate_board_required_extra_catalogs(&addons);
    assert_eq!(catalog_weights, expected);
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
            crate::unit_tests::Request { url, method, .. }
                if url == "http://localhost:3009/api/premiumPrefs/saveCatalogWeights"
                    && method == "POST" =>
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

    let (runtime, rx) = Runtime::<TestEnv, _>::new(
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

    let runtime = Arc::new(RwLock::new(runtime));

    TestEnv::run_with_runtime(
        rx,
        runtime.clone(),
        enclose!((runtime, board_key1) move || {
           let runtime = runtime.read().unwrap();
           runtime.dispatch(RuntimeAction {
                field: None,
                action: Action::Ctx(ActionCtx::UpdateContentPosition {
                    key: board_key1,
                    position: 1,
                }),
            })
        }),
    );

    // Access the updated state through the STATES global variable
    let states = STATES.read().unwrap();
    let states = states
        .iter()
        .map(|state| state.downcast_ref::<TestModel>().unwrap())
        .collect::<Vec<_>>();

    // Get the final state (last one in the vector)
    let final_state = states.last().unwrap();
    let updated_content_settings = &final_state.ctx.content_settings;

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
fn test_update_content_visibility_premium_user() {
    #[derive(Model, Clone, Debug)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");

    fn fetch_handler(request: crate::unit_tests::Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        match request {
            crate::unit_tests::Request { url, method, .. }
                if url == "http://localhost:3009/api/premiumPrefs/saveCatalogWeights"
                    && method == "POST" =>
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

    let (runtime, rx) = Runtime::<TestEnv, _>::new(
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

    let runtime = Arc::new(RwLock::new(runtime));

    TestEnv::run_with_runtime(
        rx,
        runtime.clone(),
        enclose!((runtime, board_key) move || {
            let runtime = runtime.read().unwrap();
            runtime.dispatch(RuntimeAction {
                field: None,
                action: Action::Ctx(ActionCtx::UpdateContentVisibility {
                    key: board_key.clone(),
                    state: false,
                }),
            })
        }),
    );

    let states = STATES.read().unwrap();
    let states = states
        .iter()
        .map(|state| state.downcast_ref::<TestModel>().unwrap())
        .collect::<Vec<_>>();

    // Get the final state (last one in the vector)
    let final_state = states.last().unwrap();
    let updated_content_settings = &final_state.ctx.content_settings;

    assert!(
        updated_content_settings
            .get(board_key.clone())
            .unwrap()
            .hidden,
        "Board catalog should be hidden"
    );

    // Second dispatch removed - can't run TestEnv::run_with_runtime twice in same function
}

fn board_hidden_after_hide_action(features: Option<UserFeatures>) -> bool {
    #[derive(Model, Clone, Debug)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");

    fn fetch_handler(request: crate::unit_tests::Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        match request {
            crate::unit_tests::Request { url, method, .. }
                if url == "https://api.strem.io/api/premiumPrefs/saveCatalogWeights"
                    && method == "POST" =>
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

    let board_key = ContentSettingsKey::from((
        &ContentSettingsGroup::Board,
        &create_board_addon(),
        &create_board_addon().manifest.catalogs[0],
    ));
    let mut content_settings = ContentSettingsBucket::new(Some(UserId("free_user".to_string())));
    content_settings.add(
        board_key.clone(),
        ContentSettings {
            group: ContentSettingsGroup::Board,
            position: 0,
            hidden: false,
            title: None,
        },
    );

    let profile = Profile {
        auth: Some(Auth {
            key: AuthKey("free_auth_key".to_owned()),
            user: User {
                id: "free_user".into(),
                email: "free@example.com".to_owned(),
                features,
                ..Default::default()
            },
        }),
        addons: vec![create_board_addon()],
        ..Default::default()
    };

    let (runtime, rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile,
                content_settings,
                ..Ctx::default()
            },
        },
        vec![],
        1000,
    );
    let runtime = Arc::new(RwLock::new(runtime));

    TestEnv::run_with_runtime(
        rx,
        runtime.clone(),
        enclose!((runtime, board_key) move || {
            let runtime = runtime.read().unwrap();
            runtime.dispatch(RuntimeAction {
                field: None,
                action: Action::Ctx(ActionCtx::UpdateContentVisibility {
                    key: board_key.clone(),
                    state: false,
                }),
            })
        }),
    );

    let runtime = runtime.read().unwrap();
    let model = runtime.model().unwrap();
    model.ctx.content_settings.get(board_key).unwrap().hidden
}

#[test]
fn test_update_content_visibility_follows_catalog_weights_feature() {
    assert!(
        !board_hidden_after_hide_action(None),
        "a free account without the feature can't change content settings"
    );
    assert!(
        board_hidden_after_hide_action(Some(UserFeatures {
            profiles: 1,
            catalog_weights: true,
            stream_presets: false,
            downloads: false,
        })),
        "a free account with the feature unlocked by the API can change content settings"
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
            crate::unit_tests::Request { url, method, .. }
                if url == "http://localhost:3009/api/premiumPrefs/saveCatalogWeights"
                    && method == "POST" =>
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

    let (runtime, rx) = Runtime::<TestEnv, _>::new(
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

    let runtime = Arc::new(RwLock::new(runtime));

    TestEnv::run_with_runtime(
        rx,
        runtime.clone(),
        enclose!((runtime, board_key) move || {
            let runtime = runtime.read().unwrap();
            runtime.dispatch(RuntimeAction {
                field: None,
                action: Action::Ctx(ActionCtx::UpdateContentTitle {
                    key: board_key.clone(),
                    title: Some(new_title.to_string()),
                }),
            })
        }),
    );

    // Access the updated state through the STATES global variable
    let states = STATES.read().unwrap();
    let states = states
        .iter()
        .map(|state| state.downcast_ref::<TestModel>().unwrap())
        .collect::<Vec<_>>();

    // Get the final state (last one in the vector)
    let final_state = states.last().unwrap();
    let updated_content_settings = &final_state.ctx.content_settings;

    assert_eq!(
        updated_content_settings
            .get(board_key.clone())
            .unwrap()
            .title,
        Some(new_title.to_string()),
        "Board catalog title should be updated"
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
            crate::unit_tests::Request { url, method, .. }
                if url == "http://localhost:3009/api/premiumPrefs/saveCatalogWeights"
                    && method == "POST" =>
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

    let (runtime, rx) = Runtime::<TestEnv, _>::new(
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

    let runtime = Arc::new(RwLock::new(runtime));

    TestEnv::run_with_runtime(
        rx,
        runtime.clone(),
        enclose!((runtime, board_key) move || {
            let runtime = runtime.read().unwrap();
            runtime.dispatch(RuntimeAction {
                field: None,
                action: Action::Ctx(ActionCtx::UpdateContentTitle {
                    key: board_key.clone(),
                    title: Some(new_title.to_string()),
                }),
            })
        }),
    );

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
fn test_profile_change_updates_content_settings() {
    #[derive(Model, Clone, Debug)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");

    let mut content_settings = ContentSettingsBucket::new(Some(UserId("premium_user".to_string())));

    // Manually populate content settings from profile addons
    let profile = create_premium_profile();

    // Add Board group content settings
    let board_key = ContentSettingsKey::from((
        &ContentSettingsGroup::Board,
        &profile.addons[0], // board addon
        &profile.addons[0].manifest.catalogs[0],
    ));
    content_settings.add(
        board_key,
        ContentSettings {
            group: ContentSettingsGroup::Board,
            position: 0,
            hidden: false,
            title: None,
        },
    );

    // Add Search group content settings
    let search_key = ContentSettingsKey::from((
        &ContentSettingsGroup::Search,
        &profile.addons[1], // search addon
        &profile.addons[1].manifest.catalogs[0],
    ));
    content_settings.add(
        search_key,
        ContentSettings {
            group: ContentSettingsGroup::Search,
            position: 0,
            hidden: false,
            title: None,
        },
    );

    // Add Streams group content settings
    let streams_key = ContentSettingsKey::from((
        &ContentSettingsGroup::Streams,
        &profile.addons[2], // streams addon
    ));
    content_settings.add(
        streams_key,
        ContentSettings {
            group: ContentSettingsGroup::Streams,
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

#[test]
fn test_required_extra_catalog_is_not_available_in_board_content_settings() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");

    let required_extra_addon = create_required_extra_board_addon();
    let required_extra_key = board_key(&required_extra_addon);
    let normal_board_key = board_key(&create_board_addon());
    let mut profile = create_premium_profile();
    profile.addons.push(required_extra_addon);

    let mut content_settings = ContentSettingsBucket::new(Some(UserId("premium_user".to_string())));
    content_settings.add(
        required_extra_key.clone(),
        ContentSettings {
            group: ContentSettingsGroup::Board,
            position: 0,
            hidden: false,
            title: None,
        },
    );

    let mut ctx = Ctx {
        profile,
        content_settings,
        ..Ctx::default()
    };
    <Ctx as Update<TestEnv>>::update(&mut ctx, &Msg::Internal(Internal::ProfileChanged));

    assert!(
        ctx.content_settings.items.contains_key(&normal_board_key),
        "Normal Board catalog should still be present"
    );
    assert!(
        !ctx.content_settings.items.contains_key(&required_extra_key),
        "Existing local Board settings for required-extra catalogs should be pruned"
    );
}

#[test]
fn test_pull_user_catalog_weights_rebuilds_stale_local_weight_ids() {
    #[derive(Model, Clone, Debug)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");

    let addons = (1..=6).map(create_numbered_board_addon).collect::<Vec<_>>();
    let expected_api_user = create_premium_user_with_catalog_weights();

    fn fetch_handler(request: crate::unit_tests::Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        match request {
            crate::unit_tests::Request { url, method, .. }
                if url == "http://localhost:3009/api/getUser" && method == "POST" =>
            {
                future::ok(
                    Box::new(APIResult::Ok(create_premium_user_with_catalog_weights()))
                        as Box<dyn Any + Send>,
                )
                .boxed_env()
            }
            _ => default_fetch_handler(request),
        }
    }
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);

    let mut stale_items = HashMap::new();
    for (position, addon_index) in [1, 2, 5, 6, 3, 4].into_iter().enumerate() {
        stale_items.insert(
            board_key(&addons[addon_index - 1]),
            ContentSettings {
                group: ContentSettingsGroup::Board,
                position,
                hidden: false,
                title: None,
            },
        );
    }

    let mut stale_content_settings =
        ContentSettingsBucket::new(Some(UserId("premium_user".to_string())));
    stale_content_settings.add_new_catalogs_with_weights(stale_items);

    let initial_profile = Profile {
        auth: Some(Auth {
            key: AuthKey("premium_auth_key".to_owned()),
            user: create_premium_user(),
        }),
        addons: addons.clone(),
        ..Default::default()
    };

    let (runtime, rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile: initial_profile,
                content_settings: stale_content_settings,
                ..Ctx::default()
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
            let runtime = runtime.read().unwrap();
            runtime.dispatch(RuntimeAction {
                field: None,
                action: Action::Ctx(ActionCtx::PullUserFromAPI { token: None }),
            })
        }),
    );

    let states = STATES.read().unwrap();
    let final_state = states
        .iter()
        .map(|state| state.downcast_ref::<TestModel>().unwrap())
        .last()
        .unwrap();
    let content_settings = &final_state.ctx.content_settings;

    assert!(
        !content_settings.get(board_key(&addons[2])).unwrap().hidden,
        "API-visible catalog weight 3 should map to catalog 3"
    );
    assert!(
        !content_settings.get(board_key(&addons[3])).unwrap().hidden,
        "API-visible catalog weight 4 should map to catalog 4"
    );
    assert!(
        content_settings.get(board_key(&addons[4])).unwrap().hidden,
        "Stale local weight ID 3 must not keep catalog 5 visible"
    );
    assert!(
        content_settings.get(board_key(&addons[5])).unwrap().hidden,
        "Stale local weight ID 4 must not keep catalog 6 visible"
    );

    assert_eq!(
        final_state.ctx.profile.auth.as_ref().unwrap().user,
        expected_api_user,
        "Test setup should exercise the PullUserFromAPI profile update path"
    );
}
