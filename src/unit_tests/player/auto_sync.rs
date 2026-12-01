use std::{any::Any, io::Write};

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
        player::{
            subtitle_alignment::{align_cues, decode_signature, parse_subtitle_cues},
            Player, Selected, SupporterSubtitlesAutoSyncSummary,
        },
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

fn sample_cues() -> Vec<(u64, u64)> {
    let gaps = [
        1_750u64, 3_250, 2_500, 4_750, 1_500, 5_500, 2_250, 3_750, 1_250, 6_000,
    ];
    let durations = [1_500u64, 2_000, 1_250, 2_500, 1_750, 2_250, 1_000];
    let mut cues = Vec::with_capacity(40);
    let mut cursor = 40_000u64;
    for index in 0..40 {
        let duration = durations[index % durations.len()];
        cues.push((cursor, cursor + duration));
        cursor += duration + gaps[index % gaps.len()];
    }
    cues
}

fn shift_cues(cues: &[(u64, u64)], shift_ms: i64) -> Vec<(u64, u64)> {
    cues.iter()
        .map(|&(start, end)| {
            (
                (start as i64 + shift_ms) as u64,
                (end as i64 + shift_ms) as u64,
            )
        })
        .collect()
}

fn unmatched_cues() -> Vec<(u64, u64)> {
    let mut cues = Vec::with_capacity(40);
    let mut cursor = 500_000u64;
    for index in 0..40 {
        let duration = 1_250 + ((index % 3) as u64) * 500;
        cues.push((cursor, cursor + duration));
        cursor += duration + 2_750 + ((index % 5) as u64) * 1_000;
    }
    cues
}

fn range_bins_from_cues(cues: &[(u64, u64)]) -> Vec<i64> {
    let mut bins = Vec::new();
    for &(start, end) in cues {
        let start_bin = (start / 250) as i64;
        let end_bin = ((end - 1) / 250) as i64;
        bins.extend(start_bin..=end_bin);
    }
    bins.sort_unstable();
    bins.dedup();
    bins
}

fn encode_signature(tracks: &[(u8, &[i64])]) -> String {
    let mut raw = Vec::new();
    raw.push(tracks.len() as u8);
    for &(mode, bins) in tracks {
        let max_bin = bins.iter().copied().max().unwrap_or(0) as usize;
        let mut bitmap = vec![0u8; max_bin / 8 + 1];
        for &bin in bins {
            let bit = bin as usize;
            bitmap[bit / 8] |= 1u8 << (bit % 8);
        }
        raw.push(mode);
        raw.extend_from_slice(&(bitmap.len() as u32).to_be_bytes());
        raw.extend_from_slice(&bitmap);
    }
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&raw).unwrap();
    let compressed = encoder.finish().unwrap();
    format!("v1.{}", URL_SAFE_NO_PAD.encode(compressed))
}

fn format_hms(ms: u64, decimal: char) -> String {
    let hours = ms / 3_600_000;
    let minutes = (ms / 60_000) % 60;
    let seconds = (ms / 1_000) % 60;
    let millis = ms % 1_000;
    format!("{hours:02}:{minutes:02}:{seconds:02}{decimal}{millis:03}")
}

fn cues_to_srt(cues: &[(u64, u64)]) -> String {
    let mut out = String::new();
    for (index, &(start, end)) in cues.iter().enumerate() {
        out.push_str(&format!(
            "{}\n{} --> {}\nLine {}\n\n",
            index + 1,
            format_hms(start, ','),
            format_hms(end, ','),
            index + 1
        ));
    }
    out
}

fn cues_to_vtt(cues: &[(u64, u64)]) -> String {
    let mut out = String::from("WEBVTT\n\n");
    for (index, &(start, end)) in cues.iter().enumerate() {
        out.push_str(&format!(
            "{} --> {} align:start position:0%\nLine {}\n\n",
            format_hms(start, '.'),
            format_hms(end, '.'),
            index + 1
        ));
    }
    out
}

fn subtitle_with(id: &str, lang: &str, url: &str) -> Subtitles {
    Subtitles {
        id: id.to_owned(),
        lang: lang.to_owned(),
        url: url.parse().unwrap(),
        ..Default::default()
    }
}

fn addon_descriptor(id: &str, transport_url: &str, official: bool) -> Descriptor {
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

fn runtime_with_addons<F>(
    premium: bool,
    addons: Vec<Descriptor>,
    include_meta_and_stream: bool,
    handler: F,
) -> (Runtime<TestEnv, TestModel>, impl Sized)
where
    F: Fn(crate::unit_tests::Request) -> Response + Send + Sync + 'static,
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
    let meta_request = include_meta_and_stream.then(|| {
        ResourceRequest::new(
            "https://cinemeta.example/manifest.json".parse().unwrap(),
            ResourcePath::without_extra(META_RESOURCE_NAME, "movie", "tt1234567"),
        )
    });
    let stream_request = include_meta_and_stream.then(|| {
        ResourceRequest::new(
            "https://streams.example/manifest.json".parse().unwrap(),
            ResourcePath::without_extra("stream", "movie", "tt1234567"),
        )
    });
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
            stream_request,
            meta_request,
            subtitles_path: Some(ResourcePath::without_extra(
                SUBTITLES_RESOURCE_NAME,
                "movie",
                "tt1234567",
            )),
        }))),
    );

    (runtime, rx)
}

fn change_video_params_with_signature(
    runtime: &Runtime<TestEnv, TestModel>,
    hash: &str,
    signature: Option<String>,
) {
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

#[test]
fn subtitle_alignment_matches_positive_and_negative_range_offsets() {
    let reference_cues = sample_cues();
    let reference_bins = range_bins_from_cues(&reference_cues);
    let signature = encode_signature(&[(0, &reference_bins)]);
    let references = decode_signature(&signature).expect("valid v1 signature");

    let early_candidate = shift_cues(&reference_cues, -2_500);
    assert_eq!(align_cues(&references, &early_candidate), Some(2_500));

    let late_candidate = shift_cues(&reference_cues, 1_750);
    assert_eq!(align_cues(&references, &late_candidate), Some(-1_750));

    assert_eq!(align_cues(&references, &unmatched_cues()), None);
}

#[test]
fn subtitle_alignment_matches_event_mode_and_rejects_drift() {
    let mut ref_starts = Vec::with_capacity(90);
    let mut cursor = 15_000u64;
    let gaps = [1_500u64, 2_000, 1_750, 2_250, 1_500, 2_000, 1_750];
    for index in 0..90 {
        ref_starts.push(cursor);
        cursor += gaps[index % gaps.len()];
    }
    let event_bins = ref_starts
        .iter()
        .map(|&start| (start / 250) as i64)
        .collect::<Vec<_>>();
    let signature = encode_signature(&[(1, &event_bins)]);
    let references = decode_signature(&signature).expect("valid event signature");

    let constant_cues = ref_starts
        .iter()
        .map(|&start| (start - 3_000, start - 2_000))
        .collect::<Vec<_>>();
    assert_eq!(align_cues(&references, &constant_cues), Some(3_000));

    let mid = ref_starts[ref_starts.len() / 2] as f64;
    let drifted_cues = ref_starts
        .iter()
        .map(|&start| {
            let drift = ((start as f64 - mid) * 0.005).round() as i64;
            let shifted = (start as i64 + drift - 1_000) as u64;
            (shifted, shifted + 1_000)
        })
        .collect::<Vec<_>>();
    assert_eq!(align_cues(&references, &drifted_cues), None);

    let range_cues = sample_cues();
    let range_sig = encode_signature(&[(0, &range_bins_from_cues(&range_cues))]);
    let range_refs = decode_signature(&range_sig).unwrap();
    let drifted_range_cues = range_cues
        .iter()
        .map(|&(start, end)| {
            (
                ((start as f64) * 1.0427) as u64,
                ((end as f64) * 1.0427) as u64,
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(align_cues(&range_refs, &drifted_range_cues), None);
}

#[test]
fn subtitle_alignment_parses_srt_vtt_and_ass_formats() {
    let srt = "\u{feff}1\r\n00:01:02,345 --> 00:01:04,567\r\nHello\r\n\r\n2\n00:02:00,000 --> 00:01:59,000\nInvalid\n";
    assert_eq!(parse_subtitle_cues(srt), vec![(62_345, 64_567)]);

    let vtt = "WEBVTT\n\n00:10.500 --> 00:12.750 align:start\nShort\n\n01:02:03.125 --> 01:02:05.000\nLong\n";
    assert_eq!(
        parse_subtitle_cues(vtt),
        vec![(10_500, 12_750), (3_723_125, 3_725_000)]
    );

    let ass = "[Events]\nDialogue: 0,0:00:10.25,0:00:12.50,Default,,0,0,0,,Line 1\ndialogue: 1,1:00:00.00,1:00:02.05,Default,,0,0,0,,Line 2\n";
    assert_eq!(
        parse_subtitle_cues(ass),
        vec![(10_250, 12_500), (3_600_000, 3_602_050)]
    );
}

#[test]
fn subtitle_alignment_rejects_invalid_truncated_and_zip_bomb_signatures() {
    assert!(decode_signature("v2.AAAA").is_none());
    assert!(decode_signature("v1.").is_none());
    assert!(decode_signature("v1.***invalid***").is_none());
    assert!(decode_signature("v1.AAAA").is_none());

    let short_bins: Vec<i64> = (0..29).collect();
    assert!(decode_signature(&encode_signature(&[(0, &short_bins)])).is_none());

    let valid_bins: Vec<i64> = (0..40).collect();
    assert!(decode_signature(&encode_signature(&[(2, &valid_bins)])).is_none());

    let mut trailing = vec![1u8, 0u8];
    trailing.extend_from_slice(&5u32.to_be_bytes());
    trailing.extend_from_slice(&[0xff; 5]);
    trailing.push(0x00);
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&trailing).unwrap();
    let trailing_sig = format!("v1.{}", URL_SAFE_NO_PAD.encode(encoder.finish().unwrap()));
    assert!(decode_signature(&trailing_sig).is_none());

    let mut bomb_encoder = DeflateEncoder::new(Vec::new(), Compression::best());
    bomb_encoder.write_all(&vec![0u8; 400_000]).unwrap();
    let bomb_compressed = bomb_encoder.finish().unwrap();
    assert!(bomb_compressed.len() <= 6 * 1024);
    let bomb_sig = format!("v1.{}", URL_SAFE_NO_PAD.encode(bomb_compressed));
    assert!(decode_signature(&bomb_sig).is_none());
}

#[test]
fn local_auto_sync_aligns_non_opensubtitles_addon_with_inline_cues() {
    let _guard = TestEnv::reset().unwrap();
    let reference_cues = sample_cues();
    let signature = encode_signature(&[(0, &range_bins_from_cues(&reference_cues))]);
    let candidate_cues = shift_cues(&reference_cues, -2_000);

    let (runtime, _rx) = runtime_with_addons(
        true,
        vec![addon_descriptor(
            "org.community.subs",
            "https://community.example/manifest.json",
            false,
        )],
        false,
        move |request| match request.url.as_str() {
            url if url.starts_with("https://community.example/subtitles/") => {
                respond(ResourceResponse::Subtitles {
                    subtitles: vec![subtitle_with(
                        "c1",
                        "eng",
                        "https://community.example/c1.srt",
                    )],
                })
            }
            _ => default_fetch_handler(request),
        },
    );

    change_video_params_with_signature(&runtime, "0123456789abcdef", Some(signature));
    let requests_before = REQUESTS.read().unwrap().len();

    press_auto_sync(
        &runtime,
        Some(json!({
            "addonTransportUrl": "https://community.example/manifest.json",
            "subtitleId": "c1",
            "subtitleCues": candidate_cues,
        })),
    );

    assert_eq!(REQUESTS.read().unwrap().len(), requests_before);
    let model = runtime.model().unwrap();
    assert_eq!(
        model
            .player
            .supporter_subtitles
            .auto_sync
            .as_ref()
            .unwrap()
            .result,
        Loadable::Ready(SupporterSubtitlesAutoSyncSummary {
            matched_count: 1,
            offset_count: 1,
            matched_offset_ms: Some(2_000),
        })
    );
    assert_eq!(
        model.player.subtitles[0].content,
        Some(Loadable::Ready(vec![Subtitles {
            sub_group: Some(0),
            sub_group_offset: Some(2_000),
            ..subtitle_with("c1", "eng", "https://community.example/c1.srt")
        }]))
    );
}

#[test]
fn local_auto_sync_aligns_inline_body_and_standalone_local_srt() {
    let _guard = TestEnv::reset().unwrap();
    let reference_cues = sample_cues();
    let signature = encode_signature(&[(0, &range_bins_from_cues(&reference_cues))]);
    let vtt_body = cues_to_vtt(&shift_cues(&reference_cues, 1_500));
    let srt_body = cues_to_srt(&shift_cues(&reference_cues, -1_250));

    let (runtime, _rx) = runtime_with_addons(
        true,
        vec![addon_descriptor(
            "org.community.subs",
            "https://community.example/manifest.json",
            false,
        )],
        false,
        move |request| match request.url.as_str() {
            url if url.starts_with("https://community.example/subtitles/") => {
                respond(ResourceResponse::Subtitles {
                    subtitles: vec![subtitle_with(
                        "c1",
                        "eng",
                        "https://community.example/c1.vtt",
                    )],
                })
            }
            _ => default_fetch_handler(request),
        },
    );

    change_video_params_with_signature(&runtime, "0123456789abcdef", Some(signature));
    let requests_before = REQUESTS.read().unwrap().len();

    press_auto_sync(
        &runtime,
        Some(json!({
            "subtitleId": "https://community.example/manifest.json_0",
            "subtitleBody": vtt_body,
        })),
    );
    assert_eq!(REQUESTS.read().unwrap().len(), requests_before);
    {
        let model = runtime.model().unwrap();
        assert_eq!(
            model
                .player
                .supporter_subtitles
                .auto_sync
                .as_ref()
                .unwrap()
                .result,
            Loadable::Ready(SupporterSubtitlesAutoSyncSummary {
                matched_count: 1,
                offset_count: 1,
                matched_offset_ms: Some(-1_500),
            })
        );
        assert_eq!(
            model.player.subtitles[0].content,
            Some(Loadable::Ready(vec![Subtitles {
                sub_group: Some(0),
                sub_group_offset: Some(-1_500),
                ..subtitle_with("c1", "eng", "https://community.example/c1.vtt")
            }]))
        );
    }

    press_auto_sync(
        &runtime,
        Some(json!({
            "subtitleId": "LOCAL_SUBTITLE",
            "subtitleBody": srt_body,
        })),
    );
    assert_eq!(REQUESTS.read().unwrap().len(), requests_before);
    let model = runtime.model().unwrap();
    assert_eq!(
        model
            .player
            .supporter_subtitles
            .auto_sync
            .as_ref()
            .unwrap()
            .result,
        Loadable::Ready(SupporterSubtitlesAutoSyncSummary {
            matched_count: 1,
            offset_count: 1,
            matched_offset_ms: Some(1_250),
        })
    );
    assert_eq!(
        model.player.subtitles[0].content,
        Some(Loadable::Ready(vec![subtitle_with(
            "c1",
            "eng",
            "https://community.example/c1.vtt"
        )]))
    );
}

#[test]
fn local_auto_sync_fetches_text_and_falls_back_to_streaming_server_vtt_proxy() {
    let _guard = TestEnv::reset().unwrap();
    let reference_cues = sample_cues();
    let signature = encode_signature(&[(0, &range_bins_from_cues(&reference_cues))]);
    let proxied_vtt = cues_to_vtt(&shift_cues(&reference_cues, -750));

    let (runtime, _rx) = runtime_with_addons(
        true,
        vec![addon_descriptor(
            "org.community.subs",
            "https://community.example/manifest.json",
            false,
        )],
        false,
        move |request| {
            match request.url.as_str() {
            url if url.starts_with("https://community.example/subtitles/") => {
                respond(ResourceResponse::Subtitles {
                    subtitles: vec![subtitle_with(
                        "c1",
                        "eng",
                        "https://community.example/c1.srt",
                    )],
                })
            }
            "https://community.example/c1.srt" => {
                future::err(EnvError::Fetch("CORS blocked".to_owned())).boxed_env()
            }
            "http://127.0.0.1:11470/subtitles.vtt?from=https%3A%2F%2Fcommunity.example%2Fc1.srt" => {
                respond(proxied_vtt.clone())
            }
            _ => default_fetch_handler(request),
        }
        },
    );

    change_video_params_with_signature(&runtime, "0123456789abcdef", Some(signature));
    press_auto_sync(&runtime, Some(json!({ "subtitlesLanguage": "eng" })));

    let fetched_urls = REQUESTS
        .read()
        .unwrap()
        .iter()
        .filter(|req| !req.url.contains("/subtitles/"))
        .map(|req| req.url.clone())
        .collect::<Vec<_>>();
    assert_eq!(
        fetched_urls,
        vec![
            "https://community.example/c1.srt",
            "http://127.0.0.1:11470/subtitles.vtt?from=https%3A%2F%2Fcommunity.example%2Fc1.srt",
        ]
    );

    let model = runtime.model().unwrap();
    assert_eq!(
        model
            .player
            .supporter_subtitles
            .auto_sync
            .as_ref()
            .unwrap()
            .result,
        Loadable::Ready(SupporterSubtitlesAutoSyncSummary {
            matched_count: 1,
            offset_count: 1,
            matched_offset_ms: Some(750),
        })
    );
    assert_eq!(
        model.player.subtitles[0].content,
        Some(Loadable::Ready(vec![Subtitles {
            sub_group: Some(0),
            sub_group_offset: Some(750),
            ..subtitle_with("c1", "eng", "https://community.example/c1.srt")
        }]))
    );
}

#[test]
fn local_auto_sync_detects_active_non_opensubtitles_track_from_stream_state() {
    let _guard = TestEnv::reset().unwrap();
    let reference_cues = sample_cues();
    let signature = encode_signature(&[(0, &range_bins_from_cues(&reference_cues))]);
    let community_srt = cues_to_srt(&shift_cues(&reference_cues, -500));

    let (runtime, _rx) = runtime_with_addons(
        true,
        vec![
            addon_descriptor(
                OPEN_SUBTITLES_ADDON_ID,
                "https://opensubtitles.example/manifest.json",
                true,
            ),
            addon_descriptor(
                "org.community.subs",
                "https://community.example/manifest.json",
                false,
            ),
        ],
        true,
        move |request| match request.url.as_str() {
            url if url.starts_with("https://cinemeta.example/meta/") => {
                respond(ResourceResponse::Meta {
                    meta: MetaItem {
                        preview: MetaItemPreview {
                            id: "tt1234567".to_owned(),
                            r#type: "movie".to_owned(),
                            name: "Film".to_owned(),
                            ..Default::default()
                        },
                        videos: vec![],
                    },
                })
            }
            url if url.starts_with("https://opensubtitles.example/subtitles/") => {
                respond(ResourceResponse::Subtitles {
                    subtitles: vec![subtitle("os1", None, None)],
                })
            }
            url if url.starts_with("https://community.example/subtitles/") => {
                respond(ResourceResponse::Subtitles {
                    subtitles: vec![subtitle_with(
                        "c1",
                        "eng",
                        "https://community.example/c1.srt",
                    )],
                })
            }
            "https://community.example/c1.srt" => respond(community_srt.clone()),
            _ => default_fetch_handler(request),
        },
    );

    change_video_params_with_signature(&runtime, "0123456789abcdef", Some(signature));
    dispatch(
        &runtime,
        Action::Player(ActionPlayer::StreamStateChanged {
            state: StreamItemState {
                subtitle_track: Some(SubtitleTrack {
                    id: "https://community.example/manifest.json_0".to_owned(),
                    embedded: false,
                    language: Some("eng".to_owned()),
                }),
                ..Default::default()
            },
        }),
    );

    press_auto_sync(&runtime, None);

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
        Loadable::Ready(SupporterSubtitlesAutoSyncSummary {
            matched_count: 1,
            offset_count: 1,
            matched_offset_ms: Some(500),
        })
    );
    assert_eq!(
        model.player.subtitles[1].content,
        Some(Loadable::Ready(vec![Subtitles {
            sub_group: Some(0),
            sub_group_offset: Some(500),
            ..subtitle_with("c1", "eng", "https://community.example/c1.srt")
        }]))
    );
}

#[test]
fn auto_sync_ready_supports_non_opensubtitles_addons_only_with_signature() {
    let _guard = TestEnv::reset().unwrap();
    let reference_cues = sample_cues();
    let signature = encode_signature(&[(0, &range_bins_from_cues(&reference_cues))]);

    let (runtime, _rx) = runtime_with_addons(
        true,
        vec![addon_descriptor(
            "org.community.subs",
            "https://community.example/manifest.json",
            false,
        )],
        false,
        move |request| match request.url.as_str() {
            url if url.starts_with("https://community.example/subtitles/") => {
                respond(ResourceResponse::Subtitles {
                    subtitles: vec![subtitle_with(
                        "c1",
                        "eng",
                        "https://community.example/c1.srt",
                    )],
                })
            }
            _ => default_fetch_handler(request),
        },
    );

    change_video_params_with_signature(&runtime, "0123456789abcdef", None);
    {
        let model = runtime.model().unwrap();
        assert!(!model.player.auto_sync_ready(&model.ctx.profile));
    }

    change_video_params_with_signature(&runtime, "0123456789abcdef", Some(signature));
    let model = runtime.model().unwrap();
    assert!(model.player.auto_sync_ready(&model.ctx.profile));
}

#[test]
fn local_auto_sync_requires_supporter_access() {
    let _guard = TestEnv::reset().unwrap();
    let reference_cues = sample_cues();
    let signature = encode_signature(&[(0, &range_bins_from_cues(&reference_cues))]);

    let (runtime, _rx) = runtime_with_addons(
        false,
        vec![addon_descriptor(
            "org.community.subs",
            "https://community.example/manifest.json",
            false,
        )],
        false,
        move |request| match request.url.as_str() {
            url if url.starts_with("https://community.example/subtitles/") => {
                respond(ResourceResponse::Subtitles {
                    subtitles: vec![subtitle_with(
                        "c1",
                        "eng",
                        "https://community.example/c1.srt",
                    )],
                })
            }
            _ => default_fetch_handler(request),
        },
    );

    change_video_params_with_signature(&runtime, "0123456789abcdef", Some(signature));
    let requests_before = REQUESTS.read().unwrap().len();

    press_auto_sync(&runtime, Some(json!({ "subtitleId": "c1" })));

    assert_eq!(REQUESTS.read().unwrap().len(), requests_before);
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
fn local_auto_sync_defers_and_resumes_when_signature_arrives_later() {
    let _guard = TestEnv::reset().unwrap();
    let reference_cues = sample_cues();
    let signature = encode_signature(&[(0, &range_bins_from_cues(&reference_cues))]);
    let matching_srt = cues_to_srt(&shift_cues(&reference_cues, -1_000));

    let (runtime, _rx) = runtime_with_addons(
        true,
        vec![addon_descriptor(
            "org.community.subs",
            "https://community.example/manifest.json",
            false,
        )],
        false,
        move |request| match request.url.as_str() {
            url if url.starts_with("https://community.example/subtitles/") => {
                respond(ResourceResponse::Subtitles {
                    subtitles: vec![subtitle_with(
                        "c1",
                        "eng",
                        "https://community.example/c1.srt",
                    )],
                })
            }
            "https://community.example/c1.srt" => respond(matching_srt.clone()),
            _ => default_fetch_handler(request),
        },
    );

    change_video_params_with_signature(&runtime, "0123456789abcdef", None);
    press_auto_sync(&runtime, Some(json!({ "subtitleId": "c1" })));
    {
        let model = runtime.model().unwrap();
        assert_eq!(
            model
                .player
                .supporter_subtitles
                .auto_sync
                .as_ref()
                .unwrap()
                .result,
            Loadable::Ready(SupporterSubtitlesAutoSyncSummary {
                matched_count: 0,
                offset_count: 0,
                matched_offset_ms: None,
            })
        );
    }

    change_video_params_with_signature(&runtime, "0123456789abcdef", Some(signature));
    let model = runtime.model().unwrap();
    assert_eq!(
        model
            .player
            .supporter_subtitles
            .auto_sync
            .as_ref()
            .unwrap()
            .result,
        Loadable::Ready(SupporterSubtitlesAutoSyncSummary {
            matched_count: 1,
            offset_count: 1,
            matched_offset_ms: Some(1_000),
        })
    );
}

#[test]
fn local_auto_sync_falls_back_sequentially_wrapping_same_addon_then_other_non_os_addon() {
    let _guard = TestEnv::reset().unwrap();
    let reference_cues = sample_cues();
    let signature = encode_signature(&[(0, &range_bins_from_cues(&reference_cues))]);
    let wrong_srt = cues_to_srt(&unmatched_cues());
    let right_srt = cues_to_srt(&shift_cues(&reference_cues, -2_250));

    let (runtime, _rx) = runtime_with_addons(
        true,
        vec![
            addon_descriptor(
                OPEN_SUBTITLES_ADDON_ID,
                "https://opensubtitles.example/manifest.json",
                true,
            ),
            addon_descriptor(
                "org.addon.a",
                "https://addon-a.example/manifest.json",
                false,
            ),
            addon_descriptor(
                "org.addon.b",
                "https://addon-b.example/manifest.json",
                false,
            ),
        ],
        false,
        move |request| match request.url.as_str() {
            url if url.starts_with("https://opensubtitles.example/subtitles/") => {
                respond(ResourceResponse::Subtitles {
                    subtitles: vec![subtitle_with("os1", "eng", "https://os.example/os1.srt")],
                })
            }
            url if url.starts_with("https://addon-a.example/subtitles/") => {
                respond(ResourceResponse::Subtitles {
                    subtitles: vec![
                        subtitle_with("a0", "eng", "https://addon-a.example/a0.srt"),
                        subtitle_with("a1", "spa", "https://addon-a.example/a1.srt"),
                        subtitle_with("a2", "ENG", "https://addon-a.example/a2.srt"),
                        subtitle_with("a3", "eng", "https://addon-a.example/a3.srt"),
                    ],
                })
            }
            url if url.starts_with("https://addon-b.example/subtitles/") => {
                respond(ResourceResponse::Subtitles {
                    subtitles: vec![
                        subtitle_with("b0", "eng", "https://addon-b.example/b0.srt"),
                        subtitle_with("b1", "eng", "https://addon-b.example/b1.srt"),
                    ],
                })
            }
            "https://addon-a.example/a2.srt"
            | "https://addon-a.example/a3.srt"
            | "https://addon-a.example/a0.srt" => respond(wrong_srt.clone()),
            "https://addon-b.example/b0.srt" => respond(right_srt.clone()),
            _ => default_fetch_handler(request),
        },
    );

    change_video_params_with_signature(&runtime, "0123456789abcdef", Some(signature));
    press_auto_sync(
        &runtime,
        Some(json!({
            "addonTransportUrl": "https://addon-a.example/manifest.json",
            "subtitleId": "a2",
        })),
    );

    let fetched_urls = REQUESTS
        .read()
        .unwrap()
        .iter()
        .filter(|req| req.url.ends_with(".srt"))
        .map(|req| req.url.clone())
        .collect::<Vec<_>>();
    assert_eq!(
        fetched_urls,
        vec![
            "https://addon-a.example/a2.srt",
            "https://addon-a.example/a3.srt",
            "https://addon-a.example/a0.srt",
            "https://addon-b.example/b0.srt",
        ]
    );

    let model = runtime.model().unwrap();
    assert_eq!(
        model
            .player
            .supporter_subtitles
            .auto_sync
            .as_ref()
            .unwrap()
            .result,
        Loadable::Ready(SupporterSubtitlesAutoSyncSummary {
            matched_count: 1,
            offset_count: 1,
            matched_offset_ms: Some(2_250),
        })
    );
    assert_eq!(
        model.player.subtitles[2].content,
        Some(Loadable::Ready(vec![
            Subtitles {
                sub_group: Some(0),
                sub_group_offset: Some(2_250),
                ..subtitle_with("b0", "eng", "https://addon-b.example/b0.srt")
            },
            subtitle_with("b1", "eng", "https://addon-b.example/b1.srt"),
        ]))
    );
}

#[test]
fn local_auto_sync_caps_fallbacks_at_three_and_skips_other_languages_and_opensubtitles() {
    let _guard = TestEnv::reset().unwrap();
    let reference_cues = sample_cues();
    let signature = encode_signature(&[(0, &range_bins_from_cues(&reference_cues))]);
    let wrong_srt = cues_to_srt(&unmatched_cues());

    let (runtime, _rx) = runtime_with_addons(
        true,
        vec![
            addon_descriptor(
                OPEN_SUBTITLES_ADDON_ID,
                "https://opensubtitles.example/manifest.json",
                true,
            ),
            addon_descriptor(
                "org.addon.a",
                "https://addon-a.example/manifest.json",
                false,
            ),
        ],
        false,
        move |request| match request.url.as_str() {
            url if url.starts_with("https://opensubtitles.example/subtitles/") => {
                respond(ResourceResponse::Subtitles {
                    subtitles: vec![subtitle_with("os1", "eng", "https://os.example/os1.srt")],
                })
            }
            url if url.starts_with("https://addon-a.example/subtitles/") => {
                respond(ResourceResponse::Subtitles {
                    subtitles: vec![
                        subtitle_with("a0", "eng", "https://addon-a.example/a0.srt"),
                        subtitle_with("a1", "fra", "https://addon-a.example/a1.srt"),
                        subtitle_with("a2", "eng", "https://addon-a.example/a2.srt"),
                        subtitle_with("a3", "eng", "https://addon-a.example/a3.srt"),
                        subtitle_with("a4", "eng", "https://addon-a.example/a4.srt"),
                        subtitle_with("a5", "eng", "https://addon-a.example/a5.srt"),
                    ],
                })
            }
            url if url.ends_with(".srt") => respond(wrong_srt.clone()),
            _ => default_fetch_handler(request),
        },
    );

    change_video_params_with_signature(&runtime, "0123456789abcdef", Some(signature));
    press_auto_sync(
        &runtime,
        Some(json!({
            "addonTransportUrl": "https://addon-a.example/manifest.json",
            "subtitleId": "a0",
        })),
    );

    let fetched_urls = REQUESTS
        .read()
        .unwrap()
        .iter()
        .filter(|req| req.url.ends_with(".srt"))
        .map(|req| req.url.clone())
        .collect::<Vec<_>>();
    assert_eq!(
        fetched_urls,
        vec![
            "https://addon-a.example/a0.srt",
            "https://addon-a.example/a2.srt",
            "https://addon-a.example/a3.srt",
            "https://addon-a.example/a4.srt",
        ]
    );

    let model = runtime.model().unwrap();
    assert_eq!(
        model
            .player
            .supporter_subtitles
            .auto_sync
            .as_ref()
            .unwrap()
            .result,
        Loadable::Ready(SupporterSubtitlesAutoSyncSummary {
            matched_count: 0,
            offset_count: 0,
            matched_offset_ms: None,
        })
    );
}

#[test]
fn local_auto_sync_inline_no_match_advances_into_fallback_fetch() {
    let _guard = TestEnv::reset().unwrap();
    let reference_cues = sample_cues();
    let signature = encode_signature(&[(0, &range_bins_from_cues(&reference_cues))]);
    let right_srt = cues_to_srt(&shift_cues(&reference_cues, -1_500));

    let (runtime, _rx) = runtime_with_addons(
        true,
        vec![addon_descriptor(
            "org.addon.a",
            "https://addon-a.example/manifest.json",
            false,
        )],
        false,
        move |request| match request.url.as_str() {
            url if url.starts_with("https://addon-a.example/subtitles/") => {
                respond(ResourceResponse::Subtitles {
                    subtitles: vec![
                        subtitle_with("a0", "eng", "https://addon-a.example/a0.srt"),
                        subtitle_with("a1", "eng", "https://addon-a.example/a1.srt"),
                        subtitle_with("a2", "eng", "https://addon-a.example/a2.srt"),
                    ],
                })
            }
            "https://addon-a.example/a1.srt" => respond(right_srt.clone()),
            _ => default_fetch_handler(request),
        },
    );

    change_video_params_with_signature(&runtime, "0123456789abcdef", Some(signature));
    press_auto_sync(
        &runtime,
        Some(json!({
            "addonTransportUrl": "https://addon-a.example/manifest.json",
            "subtitleId": "a0",
            "subtitleCues": unmatched_cues(),
        })),
    );

    let fetched_urls = REQUESTS
        .read()
        .unwrap()
        .iter()
        .filter(|req| req.url.ends_with(".srt"))
        .map(|req| req.url.clone())
        .collect::<Vec<_>>();
    assert_eq!(fetched_urls, vec!["https://addon-a.example/a1.srt"]);

    let model = runtime.model().unwrap();
    assert_eq!(
        model
            .player
            .supporter_subtitles
            .auto_sync
            .as_ref()
            .unwrap()
            .result,
        Loadable::Ready(SupporterSubtitlesAutoSyncSummary {
            matched_count: 1,
            offset_count: 1,
            matched_offset_ms: Some(1_500),
        })
    );
    assert_eq!(
        model.player.subtitles[0].content,
        Some(Loadable::Ready(vec![
            subtitle_with("a0", "eng", "https://addon-a.example/a0.srt"),
            Subtitles {
                sub_group: Some(0),
                sub_group_offset: Some(1_500),
                ..subtitle_with("a1", "eng", "https://addon-a.example/a1.srt")
            },
            subtitle_with("a2", "eng", "https://addon-a.example/a2.srt"),
        ]))
    );
}

#[test]
fn local_auto_sync_returns_error_when_all_candidates_fail_to_fetch() {
    let _guard = TestEnv::reset().unwrap();
    let reference_cues = sample_cues();
    let signature = encode_signature(&[(0, &range_bins_from_cues(&reference_cues))]);

    let (runtime, _rx) = runtime_with_addons(
        true,
        vec![addon_descriptor(
            "org.addon.a",
            "https://addon-a.example/manifest.json",
            false,
        )],
        false,
        move |request| match request.url.as_str() {
            url if url.starts_with("https://addon-a.example/subtitles/") => {
                respond(ResourceResponse::Subtitles {
                    subtitles: vec![
                        subtitle_with("a0", "eng", "https://addon-a.example/a0.srt"),
                        subtitle_with("a1", "eng", "https://addon-a.example/a1.srt"),
                    ],
                })
            }
            url if url.ends_with(".srt") || url.contains("/subtitles.vtt?from=") => {
                future::err(EnvError::Fetch("network down".to_owned())).boxed_env()
            }
            _ => default_fetch_handler(request),
        },
    );

    change_video_params_with_signature(&runtime, "0123456789abcdef", Some(signature));
    press_auto_sync(
        &runtime,
        Some(json!({
            "addonTransportUrl": "https://addon-a.example/manifest.json",
            "subtitleId": "a0",
        })),
    );

    let model = runtime.model().unwrap();
    assert_eq!(
        model
            .player
            .supporter_subtitles
            .auto_sync
            .as_ref()
            .unwrap()
            .result,
        Loadable::Err(CtxError::from(EnvError::Fetch("network down".to_owned())))
    );
}
