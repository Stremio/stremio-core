use std::marker::PhantomData;

use futures::future;
use serde_json::{json, Value};

use crate::{
    constants::STREAM_RESOURCE_NAME,
    models::{
        ctx::Ctx,
        player::{AnalyticsContext, Player, Selected},
    },
    runtime::{
        msg::{Action, ActionLoad, ActionPlayer, Msg},
        EnvFutureExt, UpdateWithCtx,
    },
    types::{
        addon::{ResourcePath, ResourceRequest},
        api::SeekLog,
        library::LibraryItem,
        player::VideoParams,
        profile::{Auth, AuthKey, User},
        resource::{MetaItemPreview, SeriesInfo, Stream, StreamBehaviorHints, StreamSource},
    },
    unit_tests::{TestEnv, FETCH_HANDLER, REQUESTS},
};

fn ctx() -> Ctx {
    let mut ctx = Ctx::default();
    ctx.profile.auth = Some(Auth {
        key: AuthKey("test-key".to_owned()),
        user: User::default(),
    });
    ctx
}

fn selected(episode: u32) -> Selected {
    Selected {
        stream: Stream {
            source: StreamSource::Url {
                url: "https://source_url".parse().unwrap(),
            },
            name: Some("stream".to_owned()),
            description: None,
            thumbnail: None,
            subtitles: vec![],
            behavior_hints: StreamBehaviorHints::default(),
        },
        stream_request: Some(ResourceRequest {
            base: "https://addon/manifest.json".parse().unwrap(),
            path: ResourcePath {
                resource: STREAM_RESOURCE_NAME.to_owned(),
                r#type: "series".to_owned(),
                id: format!("tt123456:1:{episode}"),
                extra: vec![],
            },
        }),
        meta_request: None,
        subtitles_path: None,
    }
}

fn player() -> Player {
    *FETCH_HANDLER.write().unwrap() = Box::new(|_| future::pending().boxed_env());
    Player {
        selected: Some(selected(1)),
        video_params: Some(VideoParams {
            hash: Some("file-1".to_owned()),
            size: None,
            filename: Some("episode-1.mkv".to_owned()),
            fps_milli: None,
            embedded_subtitle_signature: None,
        }),
        series_info: Some(SeriesInfo {
            season: 1,
            episode: 1,
        }),
        library_item: Some(LibraryItem::from((
            &MetaItemPreview {
                id: "tt123456".to_owned(),
                r#type: "series".to_owned(),
                ..MetaItemPreview::default()
            },
            PhantomData::<TestEnv>,
        ))),
        analytics_context: Some(AnalyticsContext::default()),
        collect_seek_logs: true,
        ..Default::default()
    }
}

fn seek(time: u64) -> Msg {
    Msg::Action(Action::Player(ActionPlayer::Seek {
        time,
        duration: 3_600_000,
        device: "device".to_owned(),
    }))
}

fn seek_log_requests() -> Vec<Value> {
    REQUESTS
        .read()
        .unwrap()
        .iter()
        .filter(|request| request.url.ends_with("/seekLog"))
        .map(|request| serde_json::from_str(&request.body).unwrap())
        .collect()
}

#[test]
fn loading_next_episode_flushes_previous_episode_seeks() {
    let _guard = TestEnv::reset().unwrap();
    let ctx = ctx();
    let mut player = player();

    <Player as UpdateWithCtx<TestEnv>>::update(&mut player, &seek(90_000), &ctx);
    <Player as UpdateWithCtx<TestEnv>>::update(
        &mut player,
        &Msg::Action(Action::Load(ActionLoad::Player(Box::new(selected(2))))),
        &ctx,
    );

    let requests = seek_log_requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["osId"], "file-1");
    assert_eq!(requests[0]["season"], 1);
    assert_eq!(requests[0]["episode"], 1);
    assert_eq!(
        requests[0]["seekHistory"],
        json!([{ "seekFrom": 0, "seekTo": 90_000 }])
    );
    assert!(player.seek_history.is_empty());
}

#[test]
fn seeks_up_to_24_minutes_are_collected() {
    let _guard = TestEnv::reset().unwrap();
    let ctx = ctx();
    let mut player = player();

    <Player as UpdateWithCtx<TestEnv>>::update(&mut player, &seek(1_200_000), &ctx);
    <Player as UpdateWithCtx<TestEnv>>::update(&mut player, &seek(1_500_000), &ctx);

    assert_eq!(
        player.seek_history,
        vec![SeekLog {
            from: 0,
            to: 1_200_000,
        }]
    );
}

#[test]
fn next_video_after_ended_does_not_log_skip_outro() {
    let _guard = TestEnv::reset().unwrap();
    let ctx = ctx();
    let next_video = Msg::Action(Action::Player(ActionPlayer::NextVideo));

    let mut ended_player = player();
    <Player as UpdateWithCtx<TestEnv>>::update(&mut ended_player, &seek(60_000), &ctx);
    <Player as UpdateWithCtx<TestEnv>>::update(
        &mut ended_player,
        &Msg::Action(Action::Player(ActionPlayer::Ended)),
        &ctx,
    );
    <Player as UpdateWithCtx<TestEnv>>::update(&mut ended_player, &next_video, &ctx);

    let mut manual_player = player();
    if let Some(library_item) = &mut manual_player.library_item {
        library_item.state.time_offset = 3_300_000;
    }
    <Player as UpdateWithCtx<TestEnv>>::update(&mut manual_player, &next_video, &ctx);

    let requests = seek_log_requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0]["skipOutro"], json!([]));
    assert_eq!(requests[1]["skipOutro"], json!([3_300_000]));
}
