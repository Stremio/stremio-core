use crate::constants::PROFILE_STORAGE_KEY;
use crate::models::ctx::Ctx;
use crate::runtime::msg::{Action, ActionCtx};
use crate::runtime::{Runtime, RuntimeAction};
use crate::types::content_settings::ContentSettingsBucket;
use crate::types::events::DismissedEventsBucket;
use crate::types::library::LibraryBucket;
use crate::types::notifications::NotificationsBucket;
use crate::types::profile::Profile;
use crate::types::resource::Stream;
use crate::types::search_history::SearchHistoryBucket;
use crate::types::server_urls::ServerUrlsBucket;
use crate::types::stream_presets::{filter_streams_by_preset, StreamPresetsBucket};
use crate::types::streams::StreamsBucket;
use crate::unit_tests::{TestEnv, STORAGE};
use stremio_derive::Model;

#[test]
fn test_create_stream_preset() {
    #[derive(Model, Clone, Default)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }

    let profile = Profile::default();
    let stream_presets = StreamPresetsBucket::default();

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    STORAGE.write().unwrap().insert(
        PROFILE_STORAGE_KEY.to_owned(),
        serde_json::to_string(&profile).unwrap(),
    );

    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx::new(
                profile,
                LibraryBucket::default(),
                StreamsBucket::default(),
                ContentSettingsBucket::default(),
                stream_presets,
                ServerUrlsBucket::default(),
                NotificationsBucket::new::<TestEnv>(None, vec![]),
                SearchHistoryBucket::default(),
                DismissedEventsBucket::default(),
            ),
        },
        vec![],
        1000,
    );

    // Test creating a preset
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::CreateStreamPreset(
                "HD".to_string(),
                vec!["1080p".to_string(), "720p".to_string()],
                vec!["cam".to_string()],
            )),
        })
    });

    let model = runtime.model().unwrap();
    assert_eq!(
        model.ctx.stream_presets.presets.len(),
        1,
        "One preset should be created"
    );
    let preset = model.ctx.stream_presets.presets.get("hd").unwrap();
    assert_eq!(preset.name, "HD", "Preset name should be HD");
    assert_eq!(
        preset.include,
        vec!["1080p", "720p"],
        "Preset should have correct include patterns"
    );
    assert_eq!(
        preset.exclude,
        vec!["cam"],
        "Preset should have correct exclude patterns"
    );
}

#[test]
fn test_delete_stream_preset() {
    #[derive(Model, Clone, Default)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }

    let profile = Profile::default();
    let mut stream_presets = StreamPresetsBucket::default();
    stream_presets.create_preset(
        "HD".to_string(),
        vec!["1080p".to_string(), "720p".to_string()],
        vec![],
    );
    let preset_id = "hd".to_string();
    stream_presets.select_preset(&preset_id);

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    STORAGE.write().unwrap().insert(
        PROFILE_STORAGE_KEY.to_owned(),
        serde_json::to_string(&profile).unwrap(),
    );

    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx::new(
                profile,
                LibraryBucket::default(),
                StreamsBucket::default(),
                ContentSettingsBucket::default(),
                stream_presets,
                ServerUrlsBucket::default(),
                NotificationsBucket::new::<TestEnv>(None, vec![]),
                SearchHistoryBucket::default(),
                DismissedEventsBucket::default(),
            ),
        },
        vec![],
        1000,
    );

    // Test deleting the preset
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::DeleteStreamPreset(preset_id)),
        })
    });

    let model = runtime.model().unwrap();
    assert_eq!(
        model.ctx.stream_presets.presets.len(),
        0,
        "Preset should be deleted"
    );
}

#[test]
fn test_select_stream_preset() {
    #[derive(Model, Clone, Default)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }

    let profile = Profile::default();
    let mut stream_presets = StreamPresetsBucket::default();
    stream_presets.create_preset(
        "HD".to_string(),
        vec!["1080p".to_string(), "720p".to_string()],
        vec![],
    );
    let preset_id = "hd".to_string();
    stream_presets.select_preset(&preset_id);

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    STORAGE.write().unwrap().insert(
        PROFILE_STORAGE_KEY.to_owned(),
        serde_json::to_string(&profile).unwrap(),
    );

    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx::new(
                profile,
                LibraryBucket::default(),
                StreamsBucket::default(),
                ContentSettingsBucket::default(),
                stream_presets,
                ServerUrlsBucket::default(),
                NotificationsBucket::new::<TestEnv>(None, vec![]),
                SearchHistoryBucket::default(),
                DismissedEventsBucket::default(),
            ),
        },
        vec![],
        1000,
    );

    let model = runtime.model().unwrap();
    assert!(
        model.ctx.stream_presets.has_active_preset(),
        "Preset should be selected"
    );
    assert!(
        model.ctx.stream_presets.presets.get("hd").unwrap().selected,
        "HD preset should be selected"
    );
}

#[test]
fn stream_preset_selection_survives_switch_and_restart() {
    use std::any::Any;

    use futures::future;

    use crate::{
        constants::STREAM_PRESETS_STORAGE_KEY,
        runtime::{Env, EnvError, EnvFutureExt},
        types::{
            api::{APIResult, AuthRequest, AuthResponse, AuthenticateProfileResponse},
            profile::{AuthKey, PremiumPrefs, User},
        },
        unit_tests::FETCH_HANDLER,
    };

    #[derive(Model, Clone, Default)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }

    let _env_mutex = TestEnv::reset().unwrap();
    *FETCH_HANDLER.write().unwrap() = Box::new(|request| {
        let id = if request.body.contains("\"profile_b\"") {
            "profile_b"
        } else {
            "master_a"
        };
        let mut presets = StreamPresetsBucket::default();
        presets.create_preset("HD".to_owned(), vec![id.to_owned()], vec![]);
        presets.create_preset("SD".to_owned(), vec![], vec![]);
        let user = User {
            id: id.into(),
            premium_expire: Some(TestEnv::now() + chrono::Duration::days(1)),
            premium_prefs: Some(PremiumPrefs {
                stream_presets: Some(presets.presets),
                ..Default::default()
            }),
            ..Default::default()
        };
        let key = AuthKey(format!("key_{id}"));
        let response: Box<dyn Any + Send> = if request.url.ends_with("/login") {
            Box::new(APIResult::Ok(AuthResponse { key, user }))
        } else if request.url.ends_with("/premiumPrefs/authenticateProfile") {
            Box::new(APIResult::Ok(AuthenticateProfileResponse {
                auth_key: key,
                user,
            }))
        } else if request.url.ends_with("/getUser") {
            Box::new(APIResult::Ok(user))
        } else {
            return future::err(EnvError::Fetch("not handled".to_owned())).boxed_env();
        };
        future::ok(response).boxed_env()
    });

    let dispatch = |action| {
        let ctx = {
            let storage = STORAGE.read().unwrap();
            Ctx {
                profile: storage
                    .get(PROFILE_STORAGE_KEY)
                    .map(|json| serde_json::from_str(json).unwrap())
                    .unwrap_or_default(),
                stream_presets: storage
                    .get(STREAM_PRESETS_STORAGE_KEY)
                    .map(|json| serde_json::from_str(json).unwrap())
                    .unwrap_or_default(),
                ..Default::default()
            }
        };
        let (runtime, _rx) = Runtime::<TestEnv, _>::new(TestModel { ctx }, vec![], 1000);
        TestEnv::run(|| {
            runtime.dispatch(RuntimeAction {
                field: None,
                action: Action::Ctx(action),
            })
        });
        let presets = runtime.model().unwrap().ctx.stream_presets.clone();
        assert_eq!(
            presets,
            serde_json::from_str(&STORAGE.read().unwrap()[STREAM_PRESETS_STORAGE_KEY]).unwrap()
        );
        presets
    };
    let login = || {
        dispatch(ActionCtx::Authenticate(AuthRequest::Login {
            email: "user_email".into(),
            password: "user_password".into(),
            facebook: false,
        }))
    };
    let switch = |id: &str| {
        dispatch(ActionCtx::SwitchProfile {
            profile_id: Some(id.into()),
            pin: None,
        })
    };
    let select = |id: &str| dispatch(ActionCtx::SelectStreamPreset(id.to_owned()));

    login();
    assert!(select("hd").presets["hd"].selected);
    assert!(switch("master_a").presets["hd"].selected);
    let other = switch("profile_b");
    assert!(!other.has_active_preset());
    assert_eq!(other.presets["hd"].include, ["profile_b"]);
    assert!(select("sd").presets["sd"].selected);
    assert!(switch("master_a").presets["hd"].selected);
    assert!(login().presets["hd"].selected);
    assert!(switch("profile_b").presets["sd"].selected);
    assert!(!select("sd").has_active_preset());
    let master = dispatch(ActionCtx::PullUserFromAPI {
        token: Some(AuthKey("key_master_a".to_owned())),
    });
    assert_eq!(master.uid, Some("master_a".into()));
    assert!(master.presets["hd"].selected);
    assert!(!switch("profile_b").has_active_preset());
}

#[test]
fn legacy_selection_is_forgotten_when_the_preset_is_removed() {
    let mut bucket: StreamPresetsBucket = serde_json::from_str(
        r#"{"uid":"master_a","presets":{"hd":{"name":"HD","selected":true}}}"#,
    )
    .unwrap();
    let presets = bucket.presets.clone();
    bucket.update_for_profile(Some("profile_b".into()), Some(&presets));
    assert!(!bucket.has_active_preset());
    bucket.update_for_profile(Some("master_a".into()), Some(&presets));
    assert!(bucket.presets["hd"].selected);

    bucket.update_for_profile(Some("profile_b".into()), None);
    bucket.update_for_profile(Some("master_a".into()), None);
    bucket.update_from_api(presets);
    assert!(!bucket.has_active_preset());
}

#[test]
fn test_stream_filtering_with_include() {
    use crate::types::resource::StreamSource;

    let mut streams = vec![
        Stream {
            source: StreamSource::default(),
            name: None,
            description: None,
            thumbnail: None,
            badges: vec![],
            subtitles: vec![],
            behavior_hints: crate::types::resource::StreamBehaviorHints {
                filename: Some("movie.mp4".to_owned()),
                ..Default::default()
            },
        },
        Stream {
            source: StreamSource::default(),
            name: None,
            description: None,
            thumbnail: None,
            badges: vec![],
            subtitles: vec![],
            behavior_hints: crate::types::resource::StreamBehaviorHints {
                filename: Some("movie.1080p.mkv".to_owned()),
                ..Default::default()
            },
        },
        Stream {
            source: StreamSource::default(),
            name: None,
            description: None,
            thumbnail: None,
            badges: vec![],
            subtitles: vec![],
            behavior_hints: crate::types::resource::StreamBehaviorHints {
                filename: Some("movie.720p.mkv".to_owned()),
                ..Default::default()
            },
        },
        Stream {
            source: StreamSource::default(),
            name: None,
            description: None,
            thumbnail: None,
            badges: vec![],
            subtitles: vec![],
            behavior_hints: crate::types::resource::StreamBehaviorHints {
                filename: Some("movie.4k.mkv".to_owned()),
                ..Default::default()
            },
        },
    ];

    let mut stream_presets = StreamPresetsBucket::default();
    stream_presets.create_preset(
        "HD".to_string(),
        vec!["1080p".to_string(), "4k".to_string()],
        vec![],
    );
    let preset_id = "hd".to_string();
    stream_presets.select_preset(&preset_id);

    filter_streams_by_preset(&mut streams, &stream_presets, true);

    // Should only have streams containing "1080p" or "4k" keywords
    assert_eq!(streams.len(), 2, "Should filter to 2 streams");
}

#[test]
fn test_stream_filtering_with_exclude() {
    use crate::types::resource::StreamSource;

    let mut streams = vec![
        Stream {
            source: StreamSource::default(),
            name: None,
            description: None,
            thumbnail: None,
            badges: vec![],
            subtitles: vec![],
            behavior_hints: crate::types::resource::StreamBehaviorHints {
                filename: Some("movie.1080p.cam.mkv".to_owned()),
                ..Default::default()
            },
        },
        Stream {
            source: StreamSource::default(),
            name: None,
            description: None,
            thumbnail: None,
            badges: vec![],
            subtitles: vec![],
            behavior_hints: crate::types::resource::StreamBehaviorHints {
                filename: Some("movie.1080p.bluray.mkv".to_owned()),
                ..Default::default()
            },
        },
        Stream {
            source: StreamSource::default(),
            name: None,
            description: None,
            thumbnail: None,
            badges: vec![],
            subtitles: vec![],
            behavior_hints: crate::types::resource::StreamBehaviorHints {
                filename: Some("movie.720p.hdts.mkv".to_owned()),
                ..Default::default()
            },
        },
    ];

    let mut stream_presets = StreamPresetsBucket::default();
    stream_presets.create_preset(
        "Quality".to_string(),
        vec![],
        vec!["cam".to_string(), "hdts".to_string()],
    );
    let preset_id = "quality".to_string();
    stream_presets.select_preset(&preset_id);

    filter_streams_by_preset(&mut streams, &stream_presets, true);

    // Should exclude streams with "cam" or "hdts"
    assert_eq!(streams.len(), 1, "Should filter to 1 stream");
    assert!(
        streams[0]
            .behavior_hints
            .filename
            .as_ref()
            .unwrap()
            .contains("bluray"),
        "Only bluray stream should remain"
    );
}

#[test]
fn test_stream_filtering_with_include_and_exclude() {
    use crate::types::resource::StreamSource;

    let mut streams = vec![
        Stream {
            source: StreamSource::default(),
            name: None,
            description: None,
            thumbnail: None,
            badges: vec![],
            subtitles: vec![],
            behavior_hints: crate::types::resource::StreamBehaviorHints {
                filename: Some("movie.1080p.cam.mkv".to_owned()),
                ..Default::default()
            },
        },
        Stream {
            source: StreamSource::default(),
            name: None,
            description: None,
            thumbnail: None,
            badges: vec![],
            subtitles: vec![],
            behavior_hints: crate::types::resource::StreamBehaviorHints {
                filename: Some("movie.1080p.bluray.mkv".to_owned()),
                ..Default::default()
            },
        },
        Stream {
            source: StreamSource::default(),
            name: None,
            description: None,
            thumbnail: None,
            badges: vec![],
            subtitles: vec![],
            behavior_hints: crate::types::resource::StreamBehaviorHints {
                filename: Some("movie.720p.bluray.mkv".to_owned()),
                ..Default::default()
            },
        },
    ];

    let mut stream_presets = StreamPresetsBucket::default();
    stream_presets.create_preset(
        "HD Quality".to_string(),
        vec!["1080p".to_string()],
        vec!["cam".to_string()],
    );
    let preset_id = "hd_quality".to_string();
    stream_presets.select_preset(&preset_id);

    filter_streams_by_preset(&mut streams, &stream_presets, true);

    // Should include only 1080p streams but exclude cam
    assert_eq!(streams.len(), 1, "Should filter to 1 stream");
    assert!(
        streams[0]
            .behavior_hints
            .filename
            .as_ref()
            .unwrap()
            .contains("1080p.bluray"),
        "Only 1080p.bluray stream should remain"
    );
}
