use std::{any::Any, fmt::Write as _, io::Write};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::Duration;
use flate2::{write::DeflateEncoder, Compression};
use futures::future;
use serde_json::{json, Value};
use stremio_derive::Model;

use crate::{
    constants::{META_RESOURCE_NAME, OPEN_SUBTITLES_ADDON_ID, SUBTITLES_RESOURCE_NAME},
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
            Descriptor, DescriptorFlags, Manifest, ManifestResource, ResourcePath, ResourceRequest,
            ResourceResponse,
        },
        api::{APIResult, SupporterTokenResponse},
        player::VideoParams,
        profile::{Auth, AuthKey, User},
        resource::{
            MetaItem, MetaItemPreview, Stream, StreamBehaviorHints, StreamSource, Subtitles,
        },
        streams::{StreamItemState, SubtitleTrack},
    },
    unit_tests::{default_fetch_handler, Request, TestEnv, FETCH_HANDLER, REQUESTS},
};

type Response = TryEnvFuture<Box<dyn Any + Send>>;
type TestRuntime = Runtime<TestEnv, TestModel>;

const OS_MANIFEST: &str = "https://opensubtitles.example/manifest.json";
const COMMUNITY_MANIFEST: &str = "https://community.example/manifest.json";
const ADDON_A_MANIFEST: &str = "https://addon-a.example/manifest.json";
const ADDON_B_MANIFEST: &str = "https://addon-b.example/manifest.json";
const PROXY_C2_URL: &str =
    "http://127.0.0.1:11470/subtitles.vtt?from=https%3A%2F%2Fcommunity.example%2Fc2.srt";

#[derive(Model, Default, Clone, Debug)]
#[model(TestEnv)]
struct TestModel {
    ctx: Ctx,
    player: Player,
}

fn sub_item(id: &str, lang: &str, url: &str) -> Subtitles {
    Subtitles {
        id: id.to_owned(),
        lang: lang.to_owned(),
        url: url.parse().unwrap(),
        ..Default::default()
    }
}

fn subtitle(id: &str, sub_group: Option<u32>, sub_group_offset: Option<i64>) -> Subtitles {
    Subtitles {
        sub_group,
        sub_group_offset,
        ..sub_item(id, "eng", &format!("https://subtitles.example/{id}.srt"))
    }
}

fn host_subs(host: &str, items: &[(&str, &str)]) -> Vec<Subtitles> {
    items
        .iter()
        .map(|&(id, lang)| sub_item(id, lang, &format!("https://{host}/{id}.srt")))
        .collect()
}

fn tagged(sub: Subtitles, offset_ms: i64) -> Subtitles {
    Subtitles {
        sub_group: Some(0),
        sub_group_offset: Some(offset_ms),
        ..sub
    }
}

fn respond<T: Send + 'static>(response: T) -> Response {
    future::ok(Box::new(response) as Box<dyn Any + Send>).boxed_env()
}

fn fetch_err(message: &str) -> Response {
    future::err(EnvError::Fetch(message.to_owned())).boxed_env()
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
    fetch_err("Unexpected HTTP status code 401")
}

fn addon(id: &str, transport_url: &str, official: bool) -> Descriptor {
    Descriptor {
        transport_url: transport_url.parse().unwrap(),
        manifest: Manifest {
            id: id.to_owned(),
            types: vec!["movie".to_owned()],
            resources: vec![ManifestResource::Short(SUBTITLES_RESOURCE_NAME.to_owned())],
            ..Default::default()
        },
        flags: DescriptorFlags {
            official,
            ..Default::default()
        },
    }
}

fn runtime_with<F>(
    premium: bool,
    addons: Vec<Descriptor>,
    with_meta: bool,
    handler: F,
) -> (TestRuntime, impl Sized)
where
    F: Fn(Request) -> Response + Send + Sync + 'static,
{
    *FETCH_HANDLER.write().unwrap() = Box::new(handler);
    let mut model = TestModel::default();
    model.ctx.profile.auth = Some(Auth {
        key: AuthKey("auth-key".to_owned()),
        user: User {
            premium_expire: premium.then(|| TestEnv::now() + Duration::days(1)),
            ..Default::default()
        },
    });
    model.ctx.profile.addons = addons;
    let (runtime, rx) = Runtime::<TestEnv, _>::new(model, vec![], 1000);
    let req = |url: &str, res| {
        ResourceRequest::new(
            url.parse().unwrap(),
            ResourcePath::without_extra(res, "movie", "tt1234567"),
        )
    };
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
                badges: vec![],
                subtitles: vec![],
                behavior_hints: StreamBehaviorHints {
                    filename: Some("film.mp4".to_owned()),
                    ..Default::default()
                },
            },
            stream_request: with_meta
                .then(|| req("https://streams.example/manifest.json", "stream")),
            meta_request: with_meta
                .then(|| req("https://cinemeta.example/manifest.json", META_RESOURCE_NAME)),
            subtitles_path: Some(ResourcePath::without_extra(
                SUBTITLES_RESOURCE_NAME,
                "movie",
                "tt1234567",
            )),
        }))),
    );
    (runtime, rx)
}

fn subtitles_handler(
    lists: Vec<(&'static str, Vec<Subtitles>)>,
    texts: Vec<(&'static str, Result<String, &'static str>)>,
) -> impl Fn(Request) -> Response + Send + Sync + 'static {
    move |request| {
        if let Some((_, subtitles)) = lists.iter().find(|(p, _)| request.url.starts_with(p)) {
            return respond(ResourceResponse::Subtitles {
                subtitles: subtitles.clone(),
            });
        }
        if let Some((_, body)) = texts.iter().find(|(u, _)| request.url.starts_with(u)) {
            return match body {
                Ok(text) => respond(text.clone()),
                Err(error) => fetch_err(error),
            };
        }
        default_fetch_handler(request)
    }
}

fn community_runtime(
    premium: bool,
    subs: Vec<Subtitles>,
    texts: Vec<(&'static str, Result<String, &'static str>)>,
) -> (TestRuntime, impl Sized) {
    runtime_with(
        premium,
        vec![addon("org.community.subs", COMMUNITY_MANIFEST, false)],
        false,
        subtitles_handler(vec![("https://community.example/subtitles/", subs)], texts),
    )
}

fn runtime(premium: bool, subsync: fn() -> Response) -> (TestRuntime, impl Sized) {
    runtime_with(
        premium,
        vec![addon(OPEN_SUBTITLES_ADDON_ID, OS_MANIFEST, true)],
        false,
        move |request| match request.url.as_str() {
            "https://opensubtitles.example/subsync" => subsync(),
            url if url.ends_with("/supporterToken") => {
                respond(APIResult::Ok(SupporterTokenResponse {
                    token: "token".to_owned(),
                    expires_in: 600,
                }))
            }
            url if url.starts_with("https://opensubtitles.example/subtitles/") => {
                respond(ResourceResponse::Subtitles {
                    subtitles: vec![subtitle("1", None, None), subtitle("2", None, None)],
                })
            }
            _ => default_fetch_handler(request),
        },
    )
}

fn dispatch(runtime: &TestRuntime, action: Action) {
    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action,
        })
    });
}

fn set_video_params(runtime: &TestRuntime, hash: &str, signature: Option<String>) {
    dispatch(
        runtime,
        Action::Player(ActionPlayer::VideoParamsChanged {
            video_params: Some(VideoParams {
                hash: Some(hash.to_owned()),
                size: Some(1024),
                filename: Some("film.mp4".to_owned()),
                fps_milli: Some(23_976),
                embedded_subtitle_signature: signature,
            }),
        }),
    );
}

fn change_video_params(runtime: &TestRuntime, hash: &str) {
    set_video_params(runtime, hash, Some("v1.Abc_-01".to_owned()));
}

fn press_auto_sync(runtime: &TestRuntime, args: Option<Value>) {
    let mut action = json!({ "action": "SupporterSubtitlesAutoSync" });
    if let Some(args) = args {
        action["args"] = args;
    }
    dispatch(
        runtime,
        serde_json::from_value(json!({ "action": "Player", "args": action })).unwrap(),
    );
}

fn auto_sync_result(
    runtime: &TestRuntime,
) -> Loadable<SupporterSubtitlesAutoSyncSummary, CtxError> {
    runtime
        .model()
        .unwrap()
        .player
        .supporter_subtitles
        .auto_sync
        .as_ref()
        .unwrap()
        .result
        .clone()
}

fn ready_summary(
    matched_count: u32,
    offset_count: u32,
    matched_offset_ms: Option<i64>,
) -> Loadable<SupporterSubtitlesAutoSyncSummary, CtxError> {
    Loadable::Ready(SupporterSubtitlesAutoSyncSummary {
        matched_count,
        offset_count,
        matched_offset_ms,
    })
}

fn matched(offset_ms: i64) -> Loadable<SupporterSubtitlesAutoSyncSummary, CtxError> {
    ready_summary(1, u32::from(offset_ms != 0), Some(offset_ms))
}

fn no_match() -> Loadable<SupporterSubtitlesAutoSyncSummary, CtxError> {
    ready_summary(0, 0, None)
}

fn subs_at(
    runtime: &TestRuntime,
    index: usize,
) -> Option<Loadable<Vec<Subtitles>, crate::models::common::ResourceError>> {
    runtime.model().unwrap().player.subtitles[index]
        .content
        .clone()
}

fn request_bodies(url_suffix: &str) -> Vec<Value> {
    REQUESTS
        .read()
        .unwrap()
        .iter()
        .filter(|r| r.url.ends_with(url_suffix))
        .map(|r| serde_json::from_str(&r.body).unwrap())
        .collect()
}

fn fetched_urls(predicate: impl Fn(&str) -> bool) -> Vec<String> {
    REQUESTS
        .read()
        .unwrap()
        .iter()
        .filter(|r| predicate(&r.url))
        .map(|r| r.url.clone())
        .collect()
}

fn sample_cues() -> Vec<(u64, u64)> {
    let gaps = [
        1_750u64, 3_250, 2_500, 4_750, 1_500, 5_500, 2_250, 3_750, 1_250, 6_000,
    ];
    let durs = [1_500u64, 2_000, 1_250, 2_500, 1_750, 2_250, 1_000];
    let mut cursor = 40_000u64;
    (0..40)
        .map(|i| {
            let d = durs[i % durs.len()];
            let cue = (cursor, cursor + d);
            cursor += d + gaps[i % gaps.len()];
            cue
        })
        .collect()
}

fn shift_cues(cues: &[(u64, u64)], shift_ms: i64) -> Vec<(u64, u64)> {
    cues.iter()
        .map(|&(s, e)| ((s as i64 + shift_ms) as u64, (e as i64 + shift_ms) as u64))
        .collect()
}

fn unmatched_cues() -> Vec<(u64, u64)> {
    let mut cursor = 500_000u64;
    (0..40)
        .map(|i| {
            let d = 1_250 + ((i % 3) as u64) * 500;
            let cue = (cursor, cursor + d);
            cursor += d + 2_750 + ((i % 5) as u64) * 1_000;
            cue
        })
        .collect()
}

fn range_bins(cues: &[(u64, u64)]) -> Vec<i64> {
    let mut bins: Vec<i64> = cues
        .iter()
        .flat_map(|&(s, e)| (s / 250) as i64..=((e - 1) / 250) as i64)
        .collect();
    bins.sort_unstable();
    bins.dedup();
    bins
}

fn encode_signature(tracks: &[(u8, &[i64])]) -> String {
    let mut raw = vec![tracks.len() as u8];
    for &(mode, bins) in tracks {
        let max_bin = bins.iter().copied().max().unwrap_or(0) as usize;
        let mut bitmap = vec![0u8; max_bin / 8 + 1];
        for &bin in bins {
            bitmap[bin as usize / 8] |= 1u8 << (bin as usize % 8);
        }
        raw.push(mode);
        raw.extend_from_slice(&(bitmap.len() as u32).to_be_bytes());
        raw.extend_from_slice(&bitmap);
    }
    let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
    enc.write_all(&raw).unwrap();
    format!("v1.{}", URL_SAFE_NO_PAD.encode(enc.finish().unwrap()))
}

fn hms(ms: u64) -> (u64, u64, u64, u64) {
    (
        ms / 3_600_000,
        (ms / 60_000) % 60,
        (ms / 1_000) % 60,
        ms % 1_000,
    )
}

fn cues_to_srt(cues: &[(u64, u64)]) -> String {
    let ts = |ms| {
        let (h, m, s, rem) = hms(ms);
        format!("{h:02}:{m:02}:{s:02},{rem:03}")
    };
    let mut out = String::new();
    for (i, &(s, e)) in cues.iter().enumerate() {
        let _ = write!(
            out,
            "{}\r\n{} --> {}\r\nLine {}\r\n\r\n",
            i + 1,
            ts(s),
            ts(e),
            i + 1
        );
    }
    out
}

fn cues_to_vtt(cues: &[(u64, u64)], short: bool) -> String {
    let ts = |ms| {
        let (h, m, s, rem) = hms(ms);
        if short && h == 0 {
            format!("{m:02}:{s:02}.{rem:03}")
        } else {
            format!("{h:02}:{m:02}:{s:02}.{rem:03}")
        }
    };
    let mut out = String::from("\u{feff}WEBVTT\n\n");
    for (i, &(s, e)) in cues.iter().enumerate() {
        let _ = write!(
            out,
            "{} --> {} align:start\nLine {}\n\n",
            ts(s),
            ts(e),
            i + 1
        );
    }
    out
}

fn cues_to_ass(cues: &[(u64, u64)]) -> String {
    let ts = |ms, centis| {
        let (h, m, s, rem) = hms(ms);
        if centis {
            format!("{h}:{m:02}:{s:02}.{:02}", rem / 10)
        } else {
            format!("{h}:{m:02}:{s:02}.{rem:03}")
        }
    };
    let mut out = String::from("[Events]\n");
    for (i, &(s, e)) in cues.iter().enumerate() {
        let tag = if i % 2 == 0 { "Dialogue" } else { "dialogue" };
        let _ = writeln!(
            out,
            "{tag}: 0,{},{},Default,,0,0,0,,L{i}",
            ts(s, i % 2 == 0),
            ts(e, i % 2 == 0)
        );
    }
    out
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
                "subtitlesLanguage": "eng",
                "embeddedSubtitleSignature": "v1.Abc_-01",
                "supporterToken": "token",
            },
        })]
    );
    assert_eq!(auto_sync_result(&runtime), ready_summary(3, 2, None));
    assert_eq!(
        subs_at(&runtime, 0),
        Some(Loadable::Ready(vec![
            subtitle("1", Some(0), Some(0)),
            subtitle("2", Some(1), Some(1_500)),
            subtitle("3", Some(2), Some(-250)),
        ]))
    );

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
    assert_eq!(
        auto_sync_result(&runtime),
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
    assert_eq!(
        auto_sync_result(&runtime),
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

    let video_hashes: Vec<Value> = request_bodies("/subsync")
        .iter()
        .map(|body| body["extra"]["videoHash"].clone())
        .collect();
    assert_eq!(video_hashes, ["0123456789abcdef", "fedcba9876543210"]);
}

#[test]
fn legacy_press_stays_on_opensubtitles_with_third_party_track_and_reports_os_error() {
    let _guard = TestEnv::reset().unwrap();
    let ref_cues = sample_cues();
    let sig = encode_signature(&[(0, &range_bins(&ref_cues))]);

    let (runtime, _rx) = runtime_with(
        true,
        vec![
            addon(OPEN_SUBTITLES_ADDON_ID, OS_MANIFEST, true),
            addon("org.community.subs", COMMUNITY_MANIFEST, false),
        ],
        true,
        move |request| match request.url.as_str() {
            "https://opensubtitles.example/subsync" => evidence(),
            u if u.ends_with("/supporterToken") => respond(APIResult::Ok(SupporterTokenResponse {
                token: "token".to_owned(),
                expires_in: 600,
            })),
            u if u.starts_with("https://cinemeta.example/meta/") => {
                respond(ResourceResponse::Meta {
                    meta: MetaItem {
                        preview: MetaItemPreview {
                            id: "tt1234567".to_owned(),
                            r#type: "movie".to_owned(),
                            ..Default::default()
                        },
                        videos: vec![],
                    },
                })
            }
            u if u.starts_with("https://opensubtitles.example/subtitles/") => {
                if u.contains("videoHash=os-err") {
                    fetch_err("opensubtitles unavailable")
                } else {
                    respond(ResourceResponse::Subtitles {
                        subtitles: vec![subtitle("1", None, None)],
                    })
                }
            }
            u if u.starts_with("https://community.example/subtitles/") => {
                respond(ResourceResponse::Subtitles {
                    subtitles: host_subs("community.example", &[("c1", "eng")]),
                })
            }
            _ => default_fetch_handler(request),
        },
    );

    set_video_params(&runtime, "0123456789abcdef", Some(sig.clone()));
    dispatch(
        &runtime,
        Action::Player(ActionPlayer::StreamStateChanged {
            state: StreamItemState {
                subtitle_track: Some(SubtitleTrack {
                    id: format!("{COMMUNITY_MANIFEST}_0"),
                    embedded: false,
                    language: Some("eng".to_owned()),
                }),
                ..Default::default()
            },
        }),
    );

    press_auto_sync(&runtime, None);
    press_auto_sync(
        &runtime,
        Some(json!({ "addonTransportUrl": OS_MANIFEST, "subtitleBody": cues_to_srt(&ref_cues) })),
    );
    assert_eq!(request_bodies("/subsync").len(), 2);
    assert!(fetched_urls(|u| u.ends_with(".srt")).is_empty());

    set_video_params(&runtime, "os-err", Some(sig));
    press_auto_sync(&runtime, None);
    assert_eq!(
        auto_sync_result(&runtime),
        Loadable::Err(CtxError::from(EnvError::Fetch(
            "opensubtitles unavailable".to_owned()
        )))
    );
}

#[test]
fn local_auto_sync_rejects_invalid_malformed_and_zip_bomb_signatures() {
    let _guard = TestEnv::reset().unwrap();
    let cues = sample_cues();
    let (runtime, _rx) = runtime_with(true, vec![], false, default_fetch_handler);
    let short_bins: Vec<i64> = (0..29).collect();
    let valid_bins: Vec<i64> = (0..40).collect();
    let deflate = |raw: &[u8], level| {
        let mut enc = DeflateEncoder::new(Vec::new(), level);
        enc.write_all(raw).unwrap();
        let bytes = enc.finish().unwrap();
        assert!(bytes.len() <= 6 * 1024);
        format!("v1.{}", URL_SAFE_NO_PAD.encode(bytes))
    };
    let mut trailing = vec![1u8, 0u8];
    trailing.extend_from_slice(&5u32.to_be_bytes());
    trailing.extend_from_slice(&[0xff; 5]);
    trailing.push(0x00);

    for (i, sig) in [
        "v2.AAAA".to_owned(),
        "v1.".to_owned(),
        "v1.***invalid***".to_owned(),
        "v1.AAAA".to_owned(),
        encode_signature(&[(0, &short_bins)]),
        encode_signature(&[(2, &valid_bins)]),
        deflate(&trailing, Compression::default()),
        deflate(&vec![0u8; 400_000], Compression::best()),
    ]
    .into_iter()
    .enumerate()
    {
        set_video_params(&runtime, &format!("sig-{i}"), Some(sig));
        press_auto_sync(&runtime, Some(json!({ "subtitleCues": cues })));
        assert_eq!(auto_sync_result(&runtime), no_match());
    }
}

#[test]
fn local_auto_sync_matches_range_event_containment_parity_and_rejects_drift() {
    let _guard = TestEnv::reset().unwrap();
    let (runtime, _rx) = runtime_with(true, vec![], false, default_fetch_handler);

    let range_cues = sample_cues();
    set_video_params(
        &runtime,
        "range",
        Some(encode_signature(&[(0, &range_bins(&range_cues))])),
    );
    let drifted_range: Vec<_> = range_cues
        .iter()
        .map(|&(s, e)| ((s as f64 * 1.0427) as u64, (e as f64 * 1.0427) as u64))
        .collect();
    for (cues, expected) in [
        (shift_cues(&range_cues, -2_500), matched(2_500)),
        (shift_cues(&range_cues, 1_750), matched(-1_750)),
        (drifted_range, no_match()),
    ] {
        press_auto_sync(&runtime, Some(json!({ "subtitleCues": cues })));
        assert_eq!(auto_sync_result(&runtime), expected);
    }

    let gaps = [1_750u64, 3_250, 2_500, 4_750, 1_500, 5_500, 2_250, 3_750];
    let mut cursor = 40_000u64;
    let (mut cref, mut ccand) = (Vec::new(), Vec::new());
    for i in 0..40 {
        cref.push((cursor, cursor + 2_500));
        ccand.push((cursor + 2_000, cursor + 4_000));
        cursor += 2_500 + gaps[i % gaps.len()];
    }
    set_video_params(
        &runtime,
        "containment-parity",
        Some(encode_signature(&[(0, &range_bins(&cref))])),
    );
    press_auto_sync(&runtime, Some(json!({ "subtitleCues": ccand })));
    assert_eq!(auto_sync_result(&runtime), matched(-2_000));

    let event_gaps = [1_500u64, 2_000, 1_750, 2_250, 1_500, 2_000, 1_750];
    let mut cursor = 15_000u64;
    let starts: Vec<u64> = (0..90)
        .map(|i| {
            let s = cursor;
            cursor += event_gaps[i % event_gaps.len()];
            s
        })
        .collect();
    let event_bins: Vec<i64> = starts.iter().map(|&s| (s / 250) as i64).collect();
    set_video_params(
        &runtime,
        "event",
        Some(encode_signature(&[(1, &event_bins)])),
    );

    let constant: Vec<_> = starts.iter().map(|&s| (s - 3_000, s - 2_000)).collect();
    press_auto_sync(&runtime, Some(json!({ "subtitleCues": constant })));
    assert_eq!(auto_sync_result(&runtime), matched(3_000));

    let mid = starts[starts.len() / 2] as f64;
    let drifted: Vec<_> = starts
        .iter()
        .map(|&s| {
            let t = (s as i64 + ((s as f64 - mid) * 0.005).round() as i64 - 1_000) as u64;
            (t, t + 1_000)
        })
        .collect();
    press_auto_sync(&runtime, Some(json!({ "subtitleCues": drifted })));
    assert_eq!(auto_sync_result(&runtime), no_match());
}

#[test]
fn local_auto_sync_aligns_inline_cues_srt_vtt_ass_and_standalone_local() {
    let _guard = TestEnv::reset().unwrap();
    let ref_cues = sample_cues();
    let sig = encode_signature(&[(0, &range_bins(&ref_cues))]);
    let c1 = sub_item("c1", "eng", "https://community.example/c1.vtt");
    let (runtime, _rx) = community_runtime(true, vec![c1.clone()], vec![]);

    set_video_params(&runtime, "0123456789abcdef", Some(sig));
    let requests_before = REQUESTS.read().unwrap().len();

    press_auto_sync(
        &runtime,
        Some(json!({
            "addonTransportUrl": COMMUNITY_MANIFEST,
            "subtitleId": "c1",
            "subtitleCues": shift_cues(&ref_cues, -2_000),
        })),
    );
    assert_eq!(auto_sync_result(&runtime), matched(2_000));
    assert_eq!(
        subs_at(&runtime, 0),
        Some(Loadable::Ready(vec![tagged(c1.clone(), 2_000)]))
    );

    press_auto_sync(
        &runtime,
        Some(json!({
            "subtitleUrl": "https://community.example/c1.vtt",
            "subtitleBody": cues_to_vtt(&shift_cues(&ref_cues, 1_500), true),
        })),
    );
    assert_eq!(auto_sync_result(&runtime), matched(-1_500));
    assert_eq!(
        subs_at(&runtime, 0),
        Some(Loadable::Ready(vec![tagged(c1.clone(), -1_500)]))
    );

    press_auto_sync(
        &runtime,
        Some(json!({ "subtitleBody": cues_to_ass(&shift_cues(&ref_cues, -750)) })),
    );
    assert_eq!(auto_sync_result(&runtime), matched(750));

    let srt = format!(
        "\u{feff}{}99\r\n00:02:00,000 --> 00:01:59,000\r\nBad\r\n",
        cues_to_srt(&shift_cues(&ref_cues, -1_250))
    );
    press_auto_sync(
        &runtime,
        Some(json!({ "subtitleId": "LOCAL_SUBTITLE", "subtitleBody": srt })),
    );
    assert_eq!(REQUESTS.read().unwrap().len(), requests_before);
    assert_eq!(auto_sync_result(&runtime), matched(1_250));
    assert_eq!(subs_at(&runtime, 0), Some(Loadable::Ready(vec![c1])));
}

#[test]
fn local_auto_sync_fetches_text_directly_and_falls_back_to_vtt_proxy() {
    let _guard = TestEnv::reset().unwrap();
    let ref_cues = sample_cues();
    let sig = encode_signature(&[(0, &range_bins(&ref_cues))]);
    let subs = host_subs("community.example", &[("c1", "eng"), ("c2", "eng")]);
    let (runtime, _rx) = community_runtime(
        true,
        subs.clone(),
        vec![
            (
                "https://community.example/c1.srt",
                Ok(cues_to_srt(&shift_cues(&ref_cues, -500))),
            ),
            ("https://community.example/c2.srt", Err("CORS blocked")),
            (
                PROXY_C2_URL,
                Ok(cues_to_vtt(&shift_cues(&ref_cues, -750), false)),
            ),
        ],
    );
    set_video_params(&runtime, "0123456789abcdef", Some(sig));

    press_auto_sync(&runtime, Some(json!({ "subtitleId": "c1" })));
    assert_eq!(auto_sync_result(&runtime), matched(500));

    press_auto_sync(&runtime, Some(json!({ "subtitleId": "c2" })));
    assert_eq!(
        fetched_urls(|u| !u.contains("/subtitles/")),
        vec![
            "https://community.example/c1.srt",
            "https://community.example/c2.srt",
            PROXY_C2_URL,
        ]
    );
    assert_eq!(auto_sync_result(&runtime), matched(750));
    assert_eq!(
        subs_at(&runtime, 0),
        Some(Loadable::Ready(vec![
            subs[0].clone(),
            tagged(subs[1].clone(), 750),
        ]))
    );
}

#[test]
fn local_auto_sync_ready_defers_resumes_and_resolves_when_target_disappears() {
    let _guard = TestEnv::reset().unwrap();
    let ref_cues = sample_cues();
    let sig = encode_signature(&[(0, &range_bins(&ref_cues))]);
    let matching_srt = cues_to_srt(&shift_cues(&ref_cues, -1_000));

    let (runtime, _rx) = runtime_with(
        true,
        vec![addon("org.community.subs", COMMUNITY_MANIFEST, false)],
        false,
        move |request| match request.url.as_str() {
            u if u.starts_with("https://community.example/subtitles/") => {
                let items = if u.contains("videoHash=hash-no-match") {
                    host_subs("community.example", &[("c2", "fra")])
                } else {
                    host_subs("community.example", &[("c1", "eng")])
                };
                respond(ResourceResponse::Subtitles { subtitles: items })
            }
            "https://community.example/c1.srt" => respond(matching_srt.clone()),
            _ => default_fetch_handler(request),
        },
    );

    set_video_params(&runtime, "hash-initial", None);
    {
        let m = runtime.model().unwrap();
        assert!(!m.player.auto_sync_ready(&m.ctx.profile));
    }

    press_auto_sync(&runtime, Some(json!({ "subtitleId": "c1" })));
    assert_eq!(auto_sync_result(&runtime), no_match());

    set_video_params(&runtime, "hash-initial", Some(sig.clone()));
    {
        let m = runtime.model().unwrap();
        assert!(m.player.auto_sync_ready(&m.ctx.profile));
    }
    assert_eq!(auto_sync_result(&runtime), matched(1_000));

    set_video_params(&runtime, "hash-no-match", Some(sig.clone()));
    assert_eq!(auto_sync_result(&runtime), no_match());

    set_video_params(&runtime, "hash-initial", Some(sig.clone()));
    press_auto_sync(&runtime, Some(json!({ "subtitlesLanguage": "eng" })));
    assert_eq!(auto_sync_result(&runtime), matched(1_000));

    set_video_params(&runtime, "hash-no-match", Some(sig));
    assert_eq!(auto_sync_result(&runtime), no_match());
}

#[test]
fn local_auto_sync_fallback_wrapping_overflow_cap_inline_and_fetch_errors() {
    let _guard = TestEnv::reset().unwrap();
    let ref_cues = sample_cues();
    let sig = encode_signature(&[(0, &range_bins(&ref_cues))]);
    let wrong_srt = cues_to_srt(&unmatched_cues());
    let right_b0 = cues_to_srt(&shift_cues(&ref_cues, -2_250));
    let subs_b = host_subs(
        "addon-b.example",
        &[
            ("b0", "eng"),
            ("b1", "eng"),
            ("b2", "eng"),
            ("b3", "eng"),
            ("b4", "eng"),
            ("b5", "eng"),
        ],
    );

    let (runtime, _rx) = runtime_with(
        true,
        vec![
            addon(OPEN_SUBTITLES_ADDON_ID, OS_MANIFEST, true),
            addon("org.addon.a", ADDON_A_MANIFEST, false),
            addon("org.addon.b", ADDON_B_MANIFEST, false),
        ],
        false,
        subtitles_handler(
            vec![
                (
                    "https://opensubtitles.example/subtitles/",
                    host_subs("os.example", &[("os1", "eng")]),
                ),
                (
                    "https://addon-a.example/subtitles/",
                    host_subs(
                        "addon-a.example",
                        &[
                            ("a0", "eng"),
                            ("a1", "spa"),
                            ("a2", "ENG"),
                            ("a3", "eng"),
                            ("e0", "fra"),
                        ],
                    ),
                ),
                ("https://addon-b.example/subtitles/", subs_b.clone()),
            ],
            vec![
                ("https://addon-a.example/e0.srt", Err("network down")),
                (
                    "http://127.0.0.1:11470/subtitles.vtt?from=",
                    Err("network down"),
                ),
                ("https://addon-b.example/b0.srt", Ok(right_b0)),
                ("https://addon-a.example/", Ok(wrong_srt.clone())),
                ("https://addon-b.example/", Ok(wrong_srt)),
            ],
        ),
    );
    set_video_params(&runtime, "0123456789abcdef", Some(sig));

    press_auto_sync(
        &runtime,
        Some(json!({ "addonTransportUrl": ADDON_A_MANIFEST, "subtitleId": "a2" })),
    );
    assert_eq!(
        fetched_urls(|u| u.ends_with(".srt")),
        vec![
            "https://addon-a.example/a2.srt",
            "https://addon-a.example/a3.srt",
            "https://addon-a.example/a0.srt",
            "https://addon-b.example/b0.srt",
        ]
    );
    assert_eq!(auto_sync_result(&runtime), matched(2_250));
    let mut expected_b = subs_b;
    expected_b[0] = tagged(expected_b[0].clone(), 2_250);
    assert_eq!(subs_at(&runtime, 2), Some(Loadable::Ready(expected_b)));

    REQUESTS.write().unwrap().clear();
    press_auto_sync(
        &runtime,
        Some(json!({ "addonTransportUrl": ADDON_B_MANIFEST, "subtitleId": "b1" })),
    );
    assert_eq!(
        fetched_urls(|u| u.ends_with(".srt")),
        vec![
            "https://addon-b.example/b1.srt",
            "https://addon-b.example/b2.srt",
            "https://addon-b.example/b3.srt",
            "https://addon-b.example/b4.srt",
        ]
    );
    assert_eq!(auto_sync_result(&runtime), no_match());

    REQUESTS.write().unwrap().clear();
    press_auto_sync(
        &runtime,
        Some(json!({
            "addonTransportUrl": ADDON_A_MANIFEST,
            "subtitleId": "a3",
            "subtitleCues": unmatched_cues(),
        })),
    );
    assert_eq!(
        fetched_urls(|u| u.ends_with(".srt")),
        vec![
            "https://addon-a.example/a0.srt",
            "https://addon-a.example/a2.srt",
            "https://addon-b.example/b0.srt",
        ]
    );
    assert_eq!(auto_sync_result(&runtime), matched(2_250));

    press_auto_sync(
        &runtime,
        Some(json!({ "addonTransportUrl": ADDON_A_MANIFEST, "subtitleId": "e0" })),
    );
    assert_eq!(
        auto_sync_result(&runtime),
        Loadable::Err(CtxError::from(EnvError::Fetch("network down".to_owned())))
    );
}

#[test]
fn local_auto_sync_requires_supporter_access() {
    let _guard = TestEnv::reset().unwrap();
    let sig = encode_signature(&[(0, &range_bins(&sample_cues()))]);
    let (runtime, _rx) = community_runtime(
        false,
        host_subs("community.example", &[("c1", "eng")]),
        vec![],
    );
    set_video_params(&runtime, "0123456789abcdef", Some(sig));
    let requests_before = REQUESTS.read().unwrap().len();

    press_auto_sync(&runtime, Some(json!({ "subtitleId": "c1" })));

    assert_eq!(REQUESTS.read().unwrap().len(), requests_before);
    assert_eq!(
        auto_sync_result(&runtime),
        Loadable::Err(CtxError::from(OtherError::PremiumAccessRequired))
    );
}
