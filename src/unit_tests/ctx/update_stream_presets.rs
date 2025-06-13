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
            )),
        })
    });

    let model = runtime.model().unwrap();
    assert_eq!(
        model.ctx.stream_presets.presets.len(),
        1,
        "One preset should be created"
    );
    assert_eq!(
        model.ctx.stream_presets.presets[0].name, "HD",
        "Preset name should be HD"
    );
    assert_eq!(
        model.ctx.stream_presets.presets[0].keywords,
        vec!["1080p", "720p"],
        "Preset should have correct keywords"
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
    stream_presets.create_preset("HD".to_string());
    let preset_id = stream_presets.presets[0].id.clone();
    if let Some(preset) = stream_presets.presets.last_mut() {
        preset.keywords = vec!["1080p".to_string(), "720p".to_string()];
    }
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
    stream_presets.create_preset("HD".to_string());
    let preset_id = stream_presets.presets[0].id.clone();
    if let Some(preset) = stream_presets.presets.last_mut() {
        preset.keywords = vec!["1080p".to_string(), "720p".to_string()];
    }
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
    assert_eq!(
        model.ctx.stream_presets.active_preset_id,
        Some(preset_id),
        "Preset should be selected"
    );
}

#[test]
fn test_stream_filtering_with_preset() {
    let mut streams = vec![
        Stream {
            behavior_hints: crate::types::resource::StreamBehaviorHints {
                filename: Some("movie.mp4".to_owned()),
                ..Default::default()
            },
            ..Default::default()
        },
        Stream {
            behavior_hints: crate::types::resource::StreamBehaviorHints {
                filename: Some("movie.1080p.mkv".to_owned()),
                ..Default::default()
            },
            ..Default::default()
        },
        Stream {
            behavior_hints: crate::types::resource::StreamBehaviorHints {
                filename: Some("movie.720p.mkv".to_owned()),
                ..Default::default()
            },
            ..Default::default()
        },
        Stream {
            behavior_hints: crate::types::resource::StreamBehaviorHints {
                filename: Some("movie.4k.mkv".to_owned()),
                ..Default::default()
            },
            ..Default::default()
        },
    ];

    let mut stream_presets = StreamPresetsBucket::default();
    stream_presets.create_preset("HD".to_string());
    let preset_id = stream_presets.presets[0].id.clone();
    if let Some(preset) = stream_presets.presets.last_mut() {
        preset.keywords = vec!["1080p".to_string(), "4k".to_string()];
    }
    stream_presets.select_preset(&preset_id);

    filter_streams_by_preset(&mut streams, &stream_presets, true);

    // Should only have streams containing "1080p" or "4k" keywords
    assert_eq!(streams.len(), 2, "Should filter to 2 streams");

    // Check that the remaining streams contain the keywords
    assert!(
        streams[0]
            .behavior_hints
            .filename
            .as_ref()
            .unwrap()
            .contains("1080p")
            || streams[0]
                .behavior_hints
                .filename
                .as_ref()
                .unwrap()
                .contains("4k"),
        "First stream should contain preset keyword"
    );

    assert!(
        streams[1]
            .behavior_hints
            .filename
            .as_ref()
            .unwrap()
            .contains("1080p")
            || streams[1]
                .behavior_hints
                .filename
                .as_ref()
                .unwrap()
                .contains("4k"),
        "Second stream should contain preset keyword"
    );

    // Verify that streams without keywords are filtered out
    assert!(
        !streams.iter().any(
            |s| s.behavior_hints.filename.as_ref().unwrap().contains("720p")
                || s.behavior_hints.filename.as_ref().unwrap() == "movie.mp4"
        ),
        "Streams without preset keywords should be filtered out"
    );
}
