use std::any::Any;

use futures::future;
use stremio_derive::Model;

use crate::{
    models::{common::Loadable, ctx::Ctx, player::Player},
    runtime::{
        msg::{Action, ActionPlayer},
        EnvError, EnvFutureExt, Runtime, RuntimeAction, TryEnvFuture,
    },
    types::{
        api::{APIError, APIResult, GetVideoInfoResponse, SuccessResponse},
        player::{VideoInfo, VideoParams},
        profile::{Auth, AuthKey, Profile, User},
    },
    unit_tests::{default_fetch_handler, Request, TestEnv, FETCH_HANDLER, REQUESTS},
};

const AUTH_KEY: &str = "auth_key";

#[derive(Model, Default, Clone, Debug)]
#[model(TestEnv)]
struct TestModel {
    ctx: Ctx,
    player: Player,
}

fn video_params(hash: &str) -> VideoParams {
    VideoParams {
        hash: Some(hash.to_owned()),
        size: Some(1024),
        filename: Some("video.mkv".to_owned()),
        fps_milli: None,
        embedded_subtitle_signature: None,
    }
}

fn runtime(with_auth: bool) -> (Runtime<TestEnv, TestModel>, impl Sized) {
    Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile: Profile {
                    auth: with_auth.then(|| Auth {
                        key: AuthKey(AUTH_KEY.to_owned()),
                        user: User::default(),
                    }),
                    ..Default::default()
                },
                ..Default::default()
            },
            player: Player::default(),
        },
        vec![],
        1000,
    )
}

fn requests_to(suffix: &str) -> Vec<Request> {
    REQUESTS
        .read()
        .unwrap()
        .iter()
        .filter(|request| request.url.ends_with(suffix))
        .cloned()
        .collect()
}

fn dispatch(runtime: &Runtime<TestEnv, TestModel>, action: ActionPlayer) {
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Player(action),
        });
    });
}

#[test]
fn get_video_info_success() {
    fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        match request {
            Request { url, .. } if url.ends_with("/getVideoInfo") => future::ok(Box::new(
                APIResult::Ok(GetVideoInfoResponse::default()),
            )
                as Box<dyn Any + Send>)
            .boxed_env(),
            _ => default_fetch_handler(request),
        }
    }

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);
    let (runtime, _rx) = runtime(true);

    dispatch(
        &runtime,
        ActionPlayer::GetVideoInfo {
            params: Some(video_params("hash")),
        },
    );

    assert_eq!(
        requests_to("/getVideoInfo").len(),
        1,
        "one request was sent"
    );
    assert!(
        matches!(
            runtime.model().unwrap().player.video_info,
            Some(Loadable::Ready(_))
        ),
        "video_info is Ready after a successful response"
    );
}

#[test]
fn get_video_info_api_error() {
    fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        match request {
            Request { url, .. } if url.ends_with("/getVideoInfo") => {
                future::ok(Box::new(APIResult::<GetVideoInfoResponse>::Err(APIError {
                    message: "video info error".to_owned(),
                    code: 1,
                })) as Box<dyn Any + Send>)
                .boxed_env()
            }
            _ => default_fetch_handler(request),
        }
    }

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);
    let (runtime, _rx) = runtime(true);

    dispatch(
        &runtime,
        ActionPlayer::GetVideoInfo {
            params: Some(video_params("hash")),
        },
    );

    assert!(
        matches!(
            &runtime.model().unwrap().player.video_info,
            Some(Loadable::Err(EnvError::Fetch(message))) if message == "video info error"
        ),
        "API errors are mapped to Loadable::Err(EnvError::Fetch)"
    );
}

#[test]
fn put_video_info_prefers_explicit_params() {
    fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        match request {
            Request { url, .. } if url.ends_with("/putVideoInfo") => {
                future::ok(Box::new(APIResult::Ok(SuccessResponse {
                    success: Default::default(),
                })) as Box<dyn Any + Send>)
                .boxed_env()
            }
            _ => default_fetch_handler(request),
        }
    }

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);
    let (runtime, _rx) = runtime(true);

    dispatch(
        &runtime,
        ActionPlayer::VideoParamsChanged {
            video_params: Some(video_params("player_hash")),
        },
    );
    dispatch(
        &runtime,
        ActionPlayer::PutVideoInfo {
            params: Some(video_params("explicit_hash")),
            info: VideoInfo::default(),
        },
    );

    let requests = requests_to("/putVideoInfo");
    assert_eq!(requests.len(), 1, "one request was sent");
    assert!(requests[0].body.contains(AUTH_KEY), "carries the auth key");
    assert!(
        requests[0].body.contains("explicit_hash") && !requests[0].body.contains("player_hash"),
        "explicit params take precedence over the player's video_params"
    );
}

#[test]
fn video_info_requests_are_skipped_without_auth_or_params() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");

    // no auth key
    let (runtime_no_auth, _rx) = runtime(false);
    dispatch(
        &runtime_no_auth,
        ActionPlayer::GetVideoInfo {
            params: Some(video_params("hash")),
        },
    );
    dispatch(
        &runtime_no_auth,
        ActionPlayer::PutVideoInfo {
            params: Some(video_params("hash")),
            info: VideoInfo::default(),
        },
    );

    // auth key, but no params and no player video_params
    let (runtime_with_auth, _rx) = runtime(true);
    dispatch(
        &runtime_with_auth,
        ActionPlayer::GetVideoInfo { params: None },
    );
    dispatch(
        &runtime_with_auth,
        ActionPlayer::PutVideoInfo {
            params: None,
            info: VideoInfo::default(),
        },
    );

    assert!(
        requests_to("/getVideoInfo").is_empty(),
        "no get request sent"
    );
    assert!(
        requests_to("/putVideoInfo").is_empty(),
        "no put request sent"
    );
    assert!(runtime_no_auth.model().unwrap().player.video_info.is_none());
    assert!(runtime_with_auth
        .model()
        .unwrap()
        .player
        .video_info
        .is_none());
}
