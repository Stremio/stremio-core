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
