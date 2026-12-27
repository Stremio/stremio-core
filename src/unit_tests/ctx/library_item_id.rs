use std::marker::PhantomData;

use chrono::Duration;
use futures::{channel::mpsc::Receiver, future};
use serde_json::json;
use stremio_derive::Model;

use crate::{
    models::{
        ctx::Ctx,
        meta_details::{MetaDetails, Selected as MetaDetailsSelected},
        player::{Player, Selected as PlayerSelected},
    },
    runtime::{
        msg::{Action, ActionLoad, ActionMetaDetails, ActionPlayer},
        Env, EnvError, EnvFutureExt, Runtime, RuntimeAction, RuntimeEvent,
    },
    types::{
        addon::{ResourcePath, ResourceRequest, ResourceResponse},
        library::{LibraryBucket, LibraryItem},
        player::VideoParams,
        profile::Profile,
        resource::{MetaItem, MetaItemPreview, SeriesInfo, Video},
    },
    unit_tests::{auth_fixture, TestEnv, FETCH_HANDLER, REQUESTS},
};

const REQUESTED_ID: &str = "tmdb:63926";
const ADDON_ID: &str = "tt4508902";
const EPISODE: &str = "tt4508902:1:1";
const DURATION: u64 = 3_600_000;

#[derive(Model, Clone, Default)]
#[model(TestEnv)]
struct TestModel {
    ctx: Ctx,
    meta_details: MetaDetails,
    player: Player,
}

fn meta_item() -> MetaItem {
    MetaItem {
        preview: MetaItemPreview {
            id: ADDON_ID.to_owned(),
            r#type: "series".to_owned(),
            ..Default::default()
        },
        videos: vec![Video {
            id: EPISODE.to_owned(),
            series_info: Some(SeriesInfo {
                season: 1,
                episode: 1,
            }),
            ..Default::default()
        }],
    }
}

type TestRuntime = (
    Runtime<TestEnv, TestModel>,
    Receiver<RuntimeEvent<TestEnv, TestModel>>,
);

// The addon answers requests for `REQUESTED_ID` with `ADDON_ID`
fn runtime_with_library_item(id: &str, premium: bool) -> TestRuntime {
    *FETCH_HANDLER.write().unwrap() = Box::new(|request| match request.url.as_str() {
        url if url.contains("/meta/series/") => {
            future::ok(Box::new(ResourceResponse::Meta { meta: meta_item() }) as _).boxed_env()
        }
        _ => future::err(EnvError::Fetch("ignored".to_owned())).boxed_env(),
    });
    let mut item = LibraryItem::from((&meta_item().preview, PhantomData::<TestEnv>));
    item.id = id.to_owned();
    (item.removed, item.temp) = (false, false);
    item.state.times_watched = 3;
    item.state.video_id = Some(EPISODE.to_owned());
    (item.state.time_offset, item.state.duration) = (1_000, DURATION);
    let addon = json!({
        "transportUrl": "https://addon.example/manifest.json",
        "manifest": {
            "id": "addon", "name": "addon", "version": "1.0.0", "types": ["series"],
            "resources": ["meta", { "name": "library", "types": ["series"], "idPrefixes": ["tt"] }],
            "catalogs": []
        }
    });
    let mut auth = auth_fixture();
    auth.user.premium_expire = premium.then(|| TestEnv::now() + Duration::days(1));
    let mut model = TestModel::default();
    model.player.collect_seek_logs = true;
    model.ctx.profile = Profile {
        auth: Some(auth),
        addons: vec![serde_json::from_value(addon).unwrap()],
        ..Default::default()
    };
    model.ctx.library = LibraryBucket::new(model.ctx.profile.uid(), vec![item]);
    Runtime::new(model, vec![], 1000)
}

fn dispatch(runtime: &Runtime<TestEnv, TestModel>, action: Action) {
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action,
        })
    });
}

fn load_details(runtime: &Runtime<TestEnv, TestModel>) {
    dispatch(
        runtime,
        Action::Load(ActionLoad::MetaDetails(MetaDetailsSelected {
            meta_path: ResourcePath::without_extra("meta", "series", REQUESTED_ID),
            stream_path: None,
            guess_stream: false,
        })),
    );
}

fn load_player(runtime: &Runtime<TestEnv, TestModel>) {
    let request = |resource, id| ResourceRequest {
        base: "https://addon.example/manifest.json".parse().unwrap(),
        path: ResourcePath::without_extra(resource, "series", id),
    };
    dispatch(
        runtime,
        Action::Load(ActionLoad::Player(Box::new(PlayerSelected {
            stream: serde_json::from_value(json!({ "url": "https://source_url" })).unwrap(),
            stream_request: Some(request("stream", EPISODE)),
            meta_request: Some(request("meta", REQUESTED_ID)),
            subtitles_path: None,
        }))),
    );
    dispatch(
        runtime,
        Action::Player(ActionPlayer::VideoParamsChanged {
            video_params: Some(VideoParams {
                hash: Some("hash".to_owned()),
                size: None,
                filename: Some("episode.mkv".to_owned()),
                fps_milli: None,
                embedded_subtitle_signature: None,
            }),
        }),
    );
}

fn time_changed(time: u64) -> Action {
    Action::Player(ActionPlayer::TimeChanged {
        time,
        duration: DURATION,
        device: "device".to_owned(),
    })
}

fn library_ids(runtime: &Runtime<TestEnv, TestModel>) -> Vec<String> {
    let model = runtime.model().unwrap();
    model.ctx.library.items.keys().cloned().collect()
}

// The `itemId` of the requests sent to the API endpoint
fn api_item_ids(endpoint: &str) -> Vec<String> {
    REQUESTS
        .read()
        .unwrap()
        .iter()
        .filter(|request| request.url.ends_with(endpoint))
        .map(|request| {
            let body = serde_json::from_str::<serde_json::Value>(&request.body).unwrap();
            body["itemId"].as_str().unwrap().to_owned()
        })
        .collect()
}

#[test]
fn playback_updates_the_saved_item_when_the_addon_returns_another_id() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    for saved_id in [REQUESTED_ID, ADDON_ID] {
        let (runtime, _rx) = runtime_with_library_item(saved_id, true);
        load_player(&runtime);
        dispatch(&runtime, time_changed(2_000));
        dispatch(&runtime, Action::Unload);

        assert_eq!(library_ids(&runtime), [saved_id]);
        let model = runtime.model().unwrap();
        let state = &model.ctx.library.items[saved_id].state;
        assert_eq!((state.time_offset, state.times_watched), (2_000, 3));
    }
}

#[test]
fn details_mark_the_saved_item_as_watched_and_notify_addons_with_their_id() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    for saved_id in [REQUESTED_ID, ADDON_ID] {
        let (runtime, _rx) = runtime_with_library_item(saved_id, true);
        load_details(&runtime);
        dispatch(
            &runtime,
            Action::MetaDetails(ActionMetaDetails::MarkAsWatched(true)),
        );
        let video = meta_item().videos.remove(0);
        dispatch(
            &runtime,
            Action::MetaDetails(ActionMetaDetails::MarkVideoAsWatched(video, true)),
        );

        assert_eq!(library_ids(&runtime), [saved_id]);
        let model = runtime.model().unwrap();
        assert_eq!(model.ctx.library.items[saved_id].state.times_watched, 4);
        assert_eq!(
            model.meta_details.library_item.as_ref().unwrap().id,
            saved_id
        );
        let event_urls = REQUESTS
            .write()
            .unwrap()
            .drain(..)
            .map(|request| request.url)
            .filter(|url| url.contains("/library/"))
            .collect::<Vec<_>>();
        assert_eq!(event_urls.len(), 2);
        assert!(event_urls
            .iter()
            .all(|url| url.starts_with("https://addon.example/library/series/tt4508902/")));
    }
}

#[test]
fn skip_gaps_and_seek_logs_use_the_id_from_the_metadata() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let (runtime, _rx) = runtime_with_library_item(REQUESTED_ID, true);
    load_player(&runtime);
    dispatch(&runtime, time_changed(2_000));
    assert_eq!(api_item_ids("/getSkipGaps"), [ADDON_ID]);

    let (runtime, _rx) = runtime_with_library_item(REQUESTED_ID, false);
    load_player(&runtime);
    dispatch(&runtime, time_changed(2_000));
    dispatch(
        &runtime,
        Action::Player(ActionPlayer::Seek {
            time: 60_000,
            duration: DURATION,
            device: "device".to_owned(),
        }),
    );
    dispatch(&runtime, Action::Unload);
    assert_eq!(api_item_ids("/seekLog"), [ADDON_ID]);
}
