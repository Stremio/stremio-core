use std::any::Any;

use chrono::Duration;
use futures::future;
use serde_json::{json, Value};
use stremio_derive::Model;

use crate::{
    constants::{OPEN_SUBTITLES_ADDON_ID, SUBTITLES_RESOURCE_NAME},
    models::{
        common::Loadable,
        ctx::{Ctx, CtxError, OtherError},
        player::{Player, Selected, SupporterSubtitlesAutoSyncSummary},
    },
    runtime::{
        msg::{Action, ActionLoad, ActionPlayer},
        Env, EnvError, EnvFutureExt, Runtime, RuntimeAction, TryEnvFuture,
    },
    types::{
        addon::{
            Descriptor, DescriptorFlags, Manifest, ManifestResource, ResourcePath, ResourceResponse,
        },
        api::{APIResult, SupporterTokenResponse},
        player::VideoParams,
        profile::{Auth, AuthKey, User},
        resource::{Stream, StreamBehaviorHints, StreamSource, Subtitles},
    },
    unit_tests::{default_fetch_handler, TestEnv, FETCH_HANDLER, REQUESTS},
};

type Response = TryEnvFuture<Box<dyn Any + Send>>;

#[derive(Model, Default, Clone, Debug)]
#[model(TestEnv)]
struct TestModel {
    ctx: Ctx,
    player: Player,
}

fn subtitle(id: &str, sub_group: Option<u32>, sub_group_offset: Option<i64>) -> Subtitles {
    Subtitles {
        id: id.to_owned(),
        lang: "eng".to_owned(),
        url: format!("https://subtitles.example/{id}.srt")
            .parse()
            .unwrap(),
        sub_group,
        sub_group_offset,
        ..Default::default()
    }
}

fn respond<T: Send + 'static>(response: T) -> Response {
    future::ok(Box::new(response) as Box<dyn Any + Send>).boxed_env()
}

fn evidence() -> Response {
    respond(ResourceResponse::Subtitles {
        subtitles: vec![
            subtitle("1", Some(0), Some(0)),
            subtitle("2", Some(1), Some(1_500)),
            subtitle("3", Some(2), Some(-250)),
            subtitle("4", Some(3), Some(313)),
        ],
    })
}

fn rejection() -> Response {
    future::err(EnvError::Fetch(
        "Unexpected HTTP status code 401".to_owned(),
    ))
    .boxed_env()
}

fn runtime(premium: bool, subsync: fn() -> Response) -> (Runtime<TestEnv, TestModel>, impl Sized) {
    *FETCH_HANDLER.write().unwrap() = Box::new(move |request| match request.url.as_str() {
        "https://opensubtitles.example/subsync" => subsync(),
        url if url.ends_with("/supporterToken") => respond(APIResult::Ok(SupporterTokenResponse {
            token: "token".to_owned(),
            expires_in: 600,
        })),
        url if url.starts_with("https://opensubtitles.example/subtitles/") => {
            respond(ResourceResponse::Subtitles {
                subtitles: vec![subtitle("1", None, None), subtitle("2", None, None)],
            })
        }
        _ => default_fetch_handler(request),
    });

    let mut model = TestModel::default();
    model.ctx.profile.auth = Some(Auth {
        key: AuthKey("auth-key".to_owned()),
        user: User {
            premium_expire: premium.then(|| TestEnv::now() + Duration::days(1)),
            ..Default::default()
        },
    });
    model.ctx.profile.addons = vec![Descriptor {
        transport_url: "https://opensubtitles.example/manifest.json"
            .parse()
            .unwrap(),
        manifest: Manifest {
            id: OPEN_SUBTITLES_ADDON_ID.to_owned(),
            types: vec!["movie".to_owned()],
            resources: vec![ManifestResource::Short(SUBTITLES_RESOURCE_NAME.to_owned())],
            ..Default::default()
        },
        flags: DescriptorFlags {
            official: true,
            ..Default::default()
        },
    }];
    let (runtime, rx) = Runtime::<TestEnv, _>::new(model, vec![], 1000);
    dispatch(
        &runtime,
        Action::Load(ActionLoad::Player(Box::new(Selected {
            stream: Stream {
                source: StreamSource::Url {
                    url: "https://media.example/film.mp4".parse().unwrap(),
                },
                name: None,
                description: None,
                thumbnail: None,
                subtitles: vec![],
                behavior_hints: StreamBehaviorHints {
                    filename: Some("film.mp4".to_owned()),
                    ..Default::default()
                },
            },
            stream_request: None,
            meta_request: None,
            subtitles_path: Some(ResourcePath::without_extra(
                SUBTITLES_RESOURCE_NAME,
                "movie",
                "tt1234567",
            )),
        }))),
    );

    (runtime, rx)
}

fn dispatch(runtime: &Runtime<TestEnv, TestModel>, action: Action) {
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action,
        })
    });
}

fn change_video_params(runtime: &Runtime<TestEnv, TestModel>, hash: &str) {
    dispatch(
        runtime,
        Action::Player(ActionPlayer::VideoParamsChanged {
            video_params: Some(VideoParams {
                hash: Some(hash.to_owned()),
                size: Some(1024),
                filename: Some("film.mp4".to_owned()),
                fps_milli: Some(23_976),
                embedded_subtitle_signature: Some("v1.Abc_-01".to_owned()),
            }),
        }),
    );
}

fn press_auto_sync(runtime: &Runtime<TestEnv, TestModel>, args: Option<Value>) {
    let mut action = json!({ "action": "SupporterSubtitlesAutoSync" });
    if let Some(args) = args {
        action["args"] = args;
    }
    let action = json!({ "action": "Player", "args": action });
    dispatch(runtime, serde_json::from_value(action).unwrap());
}

fn request_bodies(url_suffix: &str) -> Vec<Value> {
    REQUESTS
        .read()
        .unwrap()
        .iter()
        .filter(|request| request.url.ends_with(url_suffix))
        .map(|request| serde_json::from_str(&request.body).unwrap())
        .collect()
}

#[test]
fn auto_sync_sends_a_supporter_token_to_the_official_addon_and_merges_its_evidence() {
    let _guard = TestEnv::reset().unwrap();
    let (runtime, _rx) = runtime(true, evidence);
    change_video_params(&runtime, "0123456789abcdef");
    {
        let model = runtime.model().unwrap();
        assert!(model.player.auto_sync_ready(&model.ctx.profile));
    }

    press_auto_sync(&runtime, Some(json!({ "subtitlesLanguage": "eng" })));

    let token_requests = request_bodies("/supporterToken");
    assert_eq!(token_requests.len(), 1);
    assert_eq!(token_requests[0]["authKey"], "auth-key");
    assert_eq!(token_requests[0]["audience"], "subsync");
    assert_eq!(
        request_bodies("/subsync"),
        [json!({
            "type": "movie",
            "id": "tt1234567",
            "extra": {
                "videoHash": "0123456789abcdef",
                "videoSize": "1024",
                "filename": "film.mp4",
                "autoSync": "true",
                "populateGroupsUpToSeconds": "5",
                "videoFpsMilli": "23976",
                "embeddedSubtitleSignature": "v1.Abc_-01",
                "supporterToken": "token",
            },
        })]
    );
    {
        let model = runtime.model().unwrap();
        let player = &model.player;
        assert_eq!(
            player
                .supporter_subtitles
                .auto_sync
                .as_ref()
                .unwrap()
                .result,
            Loadable::Ready(SupporterSubtitlesAutoSyncSummary {
                matched_count: 3,
                offset_count: 2,
                matched_offset_ms: None,
            })
        );
        assert_eq!(
            player.subtitles[0].content,
            Some(Loadable::Ready(vec![
                subtitle("1", Some(0), Some(0)),
                subtitle("2", Some(1), Some(1_500)),
                subtitle("3", Some(2), Some(-250)),
            ]))
        );
    }

    press_auto_sync(&runtime, None);

    assert_eq!(request_bodies("/supporterToken").len(), 1);
    assert_eq!(request_bodies("/subsync").len(), 2);
}

#[test]
fn auto_sync_is_refused_without_supporter_access() {
    let _guard = TestEnv::reset().unwrap();
    let (runtime, _rx) = runtime(false, evidence);
    change_video_params(&runtime, "0123456789abcdef");

    press_auto_sync(&runtime, None);

    assert!(request_bodies("/supporterToken").is_empty());
    assert!(request_bodies("/subsync").is_empty());
    let model = runtime.model().unwrap();
    assert_eq!(
        model
            .player
            .supporter_subtitles
            .auto_sync
            .as_ref()
            .unwrap()
            .result,
        Loadable::Err(CtxError::from(OtherError::PremiumAccessRequired))
    );
}

#[test]
fn a_rejected_supporter_token_is_refetched_only_once() {
    let _guard = TestEnv::reset().unwrap();
    let (runtime, _rx) = runtime(true, rejection);
    change_video_params(&runtime, "0123456789abcdef");

    press_auto_sync(&runtime, None);

    assert_eq!(request_bodies("/supporterToken").len(), 2);
    assert_eq!(request_bodies("/subsync").len(), 2);
    let model = runtime.model().unwrap();
    assert_eq!(
        model
            .player
            .supporter_subtitles
            .auto_sync
            .as_ref()
            .unwrap()
            .result,
        Loadable::Err(CtxError::from(EnvError::Fetch(
            "Unexpected HTTP status code 401".to_owned()
        )))
    );
}

#[test]
fn auto_sync_waits_for_video_params_and_reruns_when_they_change() {
    let _guard = TestEnv::reset().unwrap();
    let (runtime, _rx) = runtime(true, evidence);

    press_auto_sync(&runtime, None);
    assert!(request_bodies("/subsync").is_empty());

    change_video_params(&runtime, "0123456789abcdef");
    change_video_params(&runtime, "fedcba9876543210");

    let video_hashes = request_bodies("/subsync")
        .iter()
        .map(|body| body["extra"]["videoHash"].clone())
        .collect::<Vec<_>>();
    assert_eq!(video_hashes, ["0123456789abcdef", "fedcba9876543210"]);
}
