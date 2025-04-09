use crate::constants::PROFILE_STORAGE_KEY;
use crate::models::ctx::Ctx;
use crate::runtime::msg::{Action, ActionCtx};
use crate::runtime::{Runtime, RuntimeAction};
use crate::types::content_settings::ContentSettingsBucket;
use crate::types::events::DismissedEventsBucket;
use crate::types::library::LibraryBucket;
use crate::types::notifications::NotificationsBucket;
use crate::types::profile::{Profile, StreamFormatPreference};
use crate::types::resource::Stream;
use crate::types::search_history::SearchHistoryBucket;
use crate::types::server_urls::ServerUrlsBucket;
use crate::types::streams::{sort_streams_by_format, StreamFormatUtils, StreamsBucket};
use crate::unit_tests::{TestEnv, STORAGE};
use stremio_derive::Model;

#[test]
fn actionctx_update_stream_format_preferences() {
    let original_preferences = vec![
        StreamFormatPreference {
            format: "mkv".to_owned(),
            priority: 2,
            enabled: true,
        },
        StreamFormatPreference {
            format: "mp4".to_owned(),
            priority: 1,
            enabled: true,
        },
    ];

    let new_preferences = vec![
        StreamFormatPreference {
            format: "mkv".to_owned(),
            priority: 1,
            enabled: true,
        },
        StreamFormatPreference {
            format: "mp4".to_owned(),
            priority: 2,
            enabled: true,
        },
        StreamFormatPreference {
            format: "avi".to_owned(),
            priority: 3,
            enabled: true,
        },
    ];

    #[derive(Model, Clone, Default)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }

    let profile = Profile {
        settings: crate::types::profile::Settings {
            stream_format_preferences: original_preferences.clone(),
            ..Default::default()
        },
        ..Default::default()
    };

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
                ServerUrlsBucket::default(),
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
            action: Action::Ctx(ActionCtx::UpdateStreamFormatPreferences(
                new_preferences.clone(),
            )),
        })
    });

    assert_eq!(
        runtime
            .model()
            .unwrap()
            .ctx
            .profile
            .settings
            .stream_format_preferences,
        new_preferences,
        "Stream format preferences have been updated"
    );
}

#[test]
fn test_stream_sorting() {
    let streams = vec![
        Stream {
            behavior_hints: crate::types::resource::StreamBehaviorHints {
                filename: Some("movie.mp4".to_owned()),
                ..Default::default()
            },
            ..Default::default()
        },
        Stream {
            behavior_hints: crate::types::resource::StreamBehaviorHints {
                filename: Some("movie.mkv".to_owned()),
                ..Default::default()
            },
            ..Default::default()
        },
        Stream {
            behavior_hints: crate::types::resource::StreamBehaviorHints {
                filename: Some("movie.avi".to_owned()),
                ..Default::default()
            },
            ..Default::default()
        },
    ];

    let preferences = vec![
        StreamFormatPreference {
            format: "mkv".to_owned(),
            priority: 1,
            enabled: true,
        },
        StreamFormatPreference {
            format: "mp4".to_owned(),
            priority: 2,
            enabled: true,
        },
        StreamFormatPreference {
            format: "avi".to_owned(),
            priority: 3,
            enabled: true,
        },
    ];

    let mut premium_streams = streams.clone();
    sort_streams_by_format(&mut premium_streams, &preferences, true);

    assert_eq!(
        premium_streams[0].get_format().unwrap(),
        "mkv",
        "MKV stream should be first with premium"
    );

    let mut non_premium_streams = streams.clone();
    sort_streams_by_format(&mut non_premium_streams, &preferences, false);

    assert_eq!(
        non_premium_streams[0].get_format().unwrap(),
        "mp4",
        "Order should remain unchanged without premium"
    );
}
