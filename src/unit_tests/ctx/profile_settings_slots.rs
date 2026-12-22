use crate::constants::{PROFILE_STORAGE_KEY, STREAMING_SERVER_URL};
use crate::models::ctx::Ctx;
use crate::runtime::msg::{Action, ActionCtx};
use crate::runtime::{EnvError, EnvFutureExt, Runtime, RuntimeAction, RuntimeEvent, TryEnvFuture};
use crate::types::api::{APIResult, AuthRequest, AuthResponse, AuthenticateProfileResponse};
use crate::types::profile::{
    Auth, AuthKey, BoardSpotlight, PremiumPrefs, Profile, ProfileData, Settings, User, UserId,
};
use crate::unit_tests::{Request, TestEnv, FETCH_HANDLER, STORAGE};
use futures::channel::mpsc::Receiver;
use futures::future;
use std::any::Any;
use std::collections::BTreeMap;
use stremio_derive::Model;
use url::Url;

#[derive(Model, Clone, Default)]
#[model(TestEnv)]
struct TestModel {
    ctx: Ctx,
}

fn user(id: &str) -> User {
    User {
        id: id.into(),
        ..Default::default()
    }
}

fn master_with_profiles(ids: &[&str]) -> User {
    User {
        premium_prefs: Some(PremiumPrefs {
            user_profiles: Some(
                ids.iter()
                    .map(|id| (id.to_string(), ProfileData::default()))
                    .collect(),
            ),
            ..Default::default()
        }),
        ..user("master_a")
    }
}

fn subtitles(language: &str) -> Settings {
    Settings {
        subtitles_language: Some(language.to_owned()),
        ..Default::default()
    }
}

fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
    if request.url.ends_with("/premiumPrefs/authenticateProfile") {
        let id = if request.body.contains("\"profile_b\"") {
            "profile_b"
        } else {
            "master_a"
        };
        return future::ok(Box::new(APIResult::Ok(AuthenticateProfileResponse {
            auth_key: AuthKey(format!("key_{id}")),
            user: user(id),
        })) as Box<dyn Any + Send>)
        .boxed_env();
    }
    if request.url.ends_with("/getUser") {
        return future::ok(
            Box::new(APIResult::Ok(master_with_profiles(&["master_a"]))) as Box<dyn Any + Send>
        )
        .boxed_env();
    }
    if request.url.ends_with("/login") {
        return future::ok(Box::new(APIResult::Ok(AuthResponse {
            key: AuthKey("key_master_a".to_owned()),
            user: user("master_a"),
        })) as Box<dyn Any + Send>)
        .boxed_env();
    }
    future::err(EnvError::Fetch("not handled".to_owned())).boxed_env()
}

fn runtime(
    profile: Profile,
) -> (
    Runtime<TestEnv, TestModel>,
    Receiver<RuntimeEvent<TestEnv, TestModel>>,
) {
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);
    let ctx = Ctx {
        profile,
        ..Default::default()
    };
    Runtime::<TestEnv, _>::new(TestModel { ctx }, vec![], 1000)
}

fn dispatch(runtime: &Runtime<TestEnv, TestModel>, action: Action) {
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action,
        })
    });
}

#[test]
fn switch_profile_restores_its_own_settings() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let (runtime, _rx) = runtime(Profile {
        auth: Some(Auth {
            key: AuthKey("key_master_a".to_owned()),
            user: user("master_a"),
        }),
        ..Default::default()
    });
    let switch_to = |profile_id: Option<&str>| {
        dispatch(
            &runtime,
            Action::Ctx(ActionCtx::SwitchProfile {
                profile_id: profile_id.map(UserId::from),
                pin: None,
            }),
        )
    };
    let update_settings =
        |settings: Settings| dispatch(&runtime, Action::Ctx(ActionCtx::UpdateSettings(settings)));

    let spotlight = BoardSpotlight {
        enabled: true,
        ..Default::default()
    };
    update_settings(Settings {
        hardware_decoding: false,
        board_spotlight: spotlight.to_owned(),
        audio_device_delays: [("Headphones".to_owned(), -300)].into(),
        ..subtitles("bul")
    });
    switch_to(Some("profile_b"));
    assert_eq!(
        runtime
            .model()
            .unwrap()
            .ctx
            .profile
            .settings
            .subtitles_language,
        Some("bul".to_owned()),
        "first use of a profile starts from the outgoing settings"
    );
    update_settings(Settings {
        hardware_decoding: true,
        board_spotlight: BoardSpotlight::default(),
        audio_device_delays: [("Speakers".to_owned(), 200)].into(),
        ..subtitles("jpn")
    });
    switch_to(None);

    let profile = runtime.model().unwrap().ctx.profile.to_owned();
    assert_eq!(profile.uid(), Some("master_a".into()));
    assert_eq!(
        profile.settings.subtitles_language,
        Some("bul".to_owned()),
        "master settings restored"
    );
    assert_eq!(
        profile.settings.board_spotlight, spotlight,
        "board spotlight kept per profile"
    );
    assert!(
        profile.settings.hardware_decoding,
        "device-wide setting kept across profiles"
    );
    assert_eq!(
        profile.settings.audio_device_delays,
        [("Speakers".to_owned(), 200)].into(),
        "audio device delays kept across profiles"
    );
    assert_eq!(
        profile.inactive_settings.keys().collect::<Vec<_>>(),
        vec!["profile_b"],
        "only inactive profiles are archived"
    );
    assert_eq!(
        profile.inactive_settings["profile_b"].subtitles_language,
        Some("jpn".to_owned())
    );
    assert_eq!(
        profile.inactive_settings["profile_b"].board_spotlight,
        BoardSpotlight::default()
    );
    let stored: Profile =
        serde_json::from_str(STORAGE.read().unwrap().get(PROFILE_STORAGE_KEY).unwrap()).unwrap();
    assert_eq!(
        (stored.settings, stored.inactive_settings),
        (profile.settings, profile.inactive_settings),
        "archive persisted in storage"
    );
}

#[test]
fn login_restores_archived_settings() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let (runtime, _rx) = runtime(Profile {
        settings: Settings {
            streaming_server_url: Url::parse("http://192.168.0.10:11470/").unwrap(),
            audio_passthrough: true,
            audio_device_delays: [("Headphones".to_owned(), -300)].into(),
            ..Default::default()
        },
        inactive_settings: [("master_a".to_owned(), subtitles("bul"))].into(),
        ..Default::default()
    });
    dispatch(
        &runtime,
        Action::Ctx(ActionCtx::Authenticate(AuthRequest::Login {
            email: "user_email".into(),
            password: "user_password".into(),
            facebook: false,
        })),
    );

    let profile = runtime.model().unwrap().ctx.profile.to_owned();
    assert_eq!(profile.uid(), Some("master_a".into()));
    assert_eq!(profile.settings.subtitles_language, Some("bul".to_owned()));
    assert!(
        profile.settings.audio_passthrough,
        "device-wide setting kept"
    );
    assert_eq!(
        profile.settings.audio_device_delays,
        [("Headphones".to_owned(), -300)].into(),
        "audio device delays kept"
    );
    assert_eq!(
        profile.settings.streaming_server_url,
        STREAMING_SERVER_URL.to_owned(),
        "streaming server url reset on login"
    );
    assert!(profile.inactive_settings.is_empty());
}

#[test]
fn token_login_keeps_current_settings_without_archive() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let (runtime, _rx) = runtime(Profile {
        settings: subtitles("bul"),
        ..Default::default()
    });
    dispatch(
        &runtime,
        Action::Ctx(ActionCtx::PullUserFromAPI {
            token: Some(AuthKey("key_master_a".to_owned())),
        }),
    );

    let profile = runtime.model().unwrap().ctx.profile.to_owned();
    assert_eq!(profile.uid(), Some("master_a".into()));
    assert_eq!(
        profile.settings,
        subtitles("bul"),
        "settings restored by the shell before the token login are kept"
    );
}

#[test]
fn profile_user_cannot_change_profile_lock_timeout() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let (runtime, _rx) = runtime(Profile {
        auth: Some(Auth {
            key: AuthKey("key_profile_b".to_owned()),
            user: User {
                parent_id: Some("master_a".into()),
                ..user("profile_b")
            },
        }),
        ..Default::default()
    });
    dispatch(
        &runtime,
        Action::Ctx(ActionCtx::UpdateSettings(Settings {
            profile_lock_timeout: None,
            ..subtitles("bul")
        })),
    );

    let settings = runtime.model().unwrap().ctx.profile.settings.to_owned();
    assert_eq!(settings.subtitles_language, Some("bul".to_owned()));
    assert_eq!(
        settings.profile_lock_timeout,
        Settings::default().profile_lock_timeout
    );
}

#[test]
fn inactive_settings_fill_missing_fields_and_drop_invalid_slots() {
    let mut profile = serde_json::to_value(Profile::default()).unwrap();
    profile["inactiveSettings"] = serde_json::json!({
        "older_app": { "subtitlesLanguage": "bul" },
        "invalid": { "subtitlesSize": "large" },
    });
    let profile: Profile = serde_json::from_value(profile).unwrap();
    assert_eq!(
        profile.inactive_settings,
        [("older_app".to_owned(), subtitles("bul"))].into()
    );
}

#[test]
fn deleted_profile_settings_are_dropped() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let (runtime, _rx) = runtime(Profile {
        auth: Some(Auth {
            key: AuthKey("key_master_a".to_owned()),
            user: master_with_profiles(&["master_a", "profile_b"]),
        }),
        inactive_settings: BTreeMap::from([
            ("profile_b".to_owned(), subtitles("jpn")),
            ("other_account".to_owned(), subtitles("bul")),
        ]),
        ..Default::default()
    });
    dispatch(
        &runtime,
        Action::Ctx(ActionCtx::PullUserFromAPI { token: None }),
    );

    assert_eq!(
        runtime
            .model()
            .unwrap()
            .ctx
            .profile
            .inactive_settings
            .keys()
            .collect::<Vec<_>>(),
        vec!["other_account"],
        "only the deleted profile is dropped"
    );
}
