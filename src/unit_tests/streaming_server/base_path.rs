use std::{
    any::Any,
    collections::HashMap,
    str::FromStr,
    sync::atomic::{AtomicUsize, Ordering},
};

use futures::future;
use http::Request as HttpRequest;
use serde_json::json;
use stremio_derive::Model;
use url::Url;

use crate::{
    models::{
        common::Loadable,
        ctx::Ctx,
        player::streaming_server_subtitles_vtt_url,
        streaming_server::{PlaybackDevice, StreamingServer},
    },
    runtime::{
        msg::{Action, ActionStreamingServer, AddDownloadArgs, PlayOnDeviceArgs},
        EnvFutureExt, Runtime, RuntimeAction, TryEnvFuture,
    },
    types::{
        api::SuccessResponse,
        downloads::DownloadsResponse,
        profile::{Auth, AuthKey, Profile, Settings, User, UserFeatures},
        resource::{ArchiveUrl, Stream, StreamBehaviorHints, StreamProxyHeaders, StreamSource},
        streaming_server::{
            join_path, join_path_with_query, CreateMagnetRequest, CreateTorrentBlobRequest,
            DeviceInfo, DownloadInfo, GetHTTPSResponse, NetworkInfo,
            Settings as StreamingServerSettings, SettingsResponse, StatisticsRequest,
            TorrentStatisticsRequest,
        },
        streams::ConvertedStreamSource,
        torrent::InfoHash,
        True,
    },
    unit_tests::{default_fetch_handler, Request, TestEnv, FETCH_HANDLER, REQUESTS},
};

const INFO_HASH: &str = "aabbccddeeff00112233445566778899aabbccdd";
const INFO_HASH_BYTES: [u8; 20] = [
    0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff, 0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99,
    0xaa, 0xbb, 0xcc, 0xdd,
];
const BASE_URLS: [&str; 4] = [
    "https://host/stremio",
    "https://host/stremio/",
    "https://host/stremio?stale=1#frag",
    "https://host/stremio/?stale=1#frag",
];

fn assert_stremio_url(actual: &str, expected: &str) {
    assert_eq!(actual, expected);
    let parsed = Url::parse(actual).unwrap();
    assert!(parsed.path().starts_with("/stremio/"), "{actual}");
    assert!(!parsed.path().contains("//"), "{actual}");
    assert_eq!(parsed.fragment(), None, "{actual}");
}

fn streaming_server_settings() -> StreamingServerSettings {
    StreamingServerSettings {
        app_path: String::new(),
        cache_root: String::new(),
        server_version: String::new(),
        cache_size: None,
        bt_max_connections: 0,
        bt_handshake_timeout: 0,
        bt_request_timeout: 0,
        bt_download_speed_soft_limit: 0.0,
        bt_download_speed_hard_limit: 0.0,
        bt_min_peers_for_stable: 0,
        proxy_streams_enabled: false,
        remote_https: Some("192.168.0.10".to_owned()),
        transcode_profile: None,
    }
}

fn sample_download_info() -> DownloadInfo {
    DownloadInfo {
        total: 1024,
        file_name: Some("movie.mp4".to_owned()),
        downloaded: 512,
        progress: 50.0,
        speed: 100,
        id: "dl-1".to_owned(),
        url: "https://example.com/movie.mp4".to_owned(),
        player_url: None,
        status: "running".to_owned(),
        error: None,
        subtitles: vec![],
    }
}

#[test]
fn settings_deserialization_preserves_streaming_server_url() {
    for raw in [
        "https://host/stremio",
        "https://host/stremio/",
        "https://host/stremio?token=1#frag",
    ] {
        let mut settings = Settings::default();
        settings.streaming_server_url = Url::parse(raw).unwrap();
        let parsed: Settings =
            serde_json::from_value(serde_json::to_value(&settings).unwrap()).unwrap();
        assert_eq!(parsed.streaming_server_url.as_str(), raw);
    }
}

#[test]
fn join_path_handles_root_subpath_query_fragment_and_cannot_be_base() {
    for (base, expected) in [
        ("http://127.0.0.1:11470", "http://127.0.0.1:11470/settings"),
        ("http://127.0.0.1:11470/", "http://127.0.0.1:11470/settings"),
        ("https://host/stremio", "https://host/stremio/settings"),
        ("https://host/stremio/", "https://host/stremio/settings"),
        ("https://host/a/b", "https://host/a/b/settings"),
        ("https://host/a/b/", "https://host/a/b/settings"),
        ("https://host/a/b?foo=bar#baz", "https://host/a/b/settings"),
        ("https://host/a/b/?foo=bar#baz", "https://host/a/b/settings"),
    ] {
        let base_url = Url::parse(base).unwrap();
        let joined = join_path(&base_url, ["settings"]).unwrap();
        assert_eq!(joined.as_str(), expected);
        assert!(!joined.path().contains("//"));
    }

    let with_query = join_path_with_query(
        &Url::parse("https://host/stremio?old=1#frag").unwrap(),
        ["get-https"],
        [("authKey", "k"), ("ipAddress", "1.2.3.4")],
    )
    .unwrap();
    assert_stremio_url(
        with_query.as_str(),
        "https://host/stremio/get-https?authKey=k&ipAddress=1.2.3.4",
    );

    let opaque = Url::parse("data:text/plain,server").unwrap();
    assert_eq!(join_path(&opaque, ["settings"]), None);
    assert_eq!(
        join_path_with_query(&opaque, ["settings"], [("a", "b")]),
        None
    );
}

#[test]
fn streaming_server_request_types_keep_base_path() {
    for raw in BASE_URLS {
        let base = Url::parse(raw).unwrap();

        let create_blob: HttpRequest<_> = CreateTorrentBlobRequest {
            server_url: base.clone(),
            torrent: vec![0u8; 4],
        }
        .into();
        assert_stremio_url(
            &create_blob.uri().to_string(),
            "https://host/stremio/create",
        );

        let create_magnet: HttpRequest<_> = CreateMagnetRequest {
            server_url: base.clone(),
            info_hash: InfoHash::from_str(INFO_HASH).unwrap(),
            announce: vec![],
        }
        .into();
        assert_stremio_url(
            &create_magnet.uri().to_string(),
            &format!("https://host/stremio/{INFO_HASH}/create"),
        );

        let stats_no_idx: HttpRequest<()> = TorrentStatisticsRequest {
            server_url: base.clone(),
            request: StatisticsRequest {
                info_hash: INFO_HASH.to_owned(),
                file_idx: None,
            },
        }
        .into();
        assert_stremio_url(
            &stats_no_idx.uri().to_string(),
            &format!("https://host/stremio/{INFO_HASH}/stats.json"),
        );

        let stats_with_idx: HttpRequest<()> = TorrentStatisticsRequest {
            server_url: base,
            request: StatisticsRequest {
                info_hash: INFO_HASH.to_owned(),
                file_idx: Some(3),
            },
        }
        .into();
        assert_stremio_url(
            &stats_with_idx.uri().to_string(),
            &format!("https://host/stremio/{INFO_HASH}/3/stats.json"),
        );
    }
}

#[test]
fn streaming_server_model_requests_keep_base_path() {
    #[derive(Model, Clone, Debug)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
        streaming_server: StreamingServer,
    }

    fn fetch_handler(
        request: Request,
        get_all_calls: &AtomicUsize,
    ) -> TryEnvFuture<Box<dyn Any + Send>> {
        match (request.method.as_str(), request.url.as_str()) {
            ("GET", "https://host/stremio/settings") => future::ok(Box::new(SettingsResponse {
                base_url: Url::parse("https://host/stremio").unwrap(),
                values: streaming_server_settings(),
                options: vec![],
            }) as Box<dyn Any + Send>)
            .boxed_env(),
            ("POST", "https://host/stremio/settings") => {
                future::ok(Box::new(SuccessResponse { success: True }) as Box<dyn Any + Send>)
                    .boxed_env()
            }
            ("GET", "https://host/stremio/casting") => future::ok(Box::new(vec![PlaybackDevice {
                id: "living room".to_owned(),
                name: "Living Room".to_owned(),
                r#type: "chromecast".to_owned(),
            }]) as Box<dyn Any + Send>)
            .boxed_env(),
            ("GET", "https://host/stremio/network-info") => future::ok(Box::new(NetworkInfo {
                available_interfaces: vec!["192.168.0.10".to_owned()],
            }) as Box<dyn Any + Send>)
            .boxed_env(),
            ("GET", "https://host/stremio/device-info") => future::ok(Box::new(DeviceInfo {
                available_hardware_accelerations: vec![],
            }) as Box<dyn Any + Send>)
            .boxed_env(),
            ("GET", "https://host/stremio/get-https?authKey=auth_key&ipAddress=192.168.0.10") => {
                future::ok(Box::new(GetHTTPSResponse {
                    ip_address: "192.168.0.10".to_owned(),
                    domain: "stremio.com".to_owned(),
                    port: 3333,
                }) as Box<dyn Any + Send>)
                .boxed_env()
            }
            ("POST", "https://host/stremio/casting/living%20room/player") => {
                future::ok(Box::new(json!({})) as Box<dyn Any + Send>).boxed_env()
            }
            ("GET", "https://host/stremio/ipc-key/downloader/getAll") => {
                if get_all_calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    future::ok(Box::new(DownloadsResponse(vec![])) as Box<dyn Any + Send>)
                        .boxed_env()
                } else {
                    future::ok(Box::new(vec![sample_download_info()]) as Box<dyn Any + Send>)
                        .boxed_env()
                }
            }
            (
                "GET",
                "https://host/stremio/ipc-key/downloader/add?url=https%3A%2F%2Fexample.com%2Fmovie.mp4%3Fa%3D1%26b%3D2",
            )
            | ("GET", "https://host/stremio/ipc-key/downloader/get?id=dl-1") => {
                future::ok(Box::new(sample_download_info()) as Box<dyn Any + Send>).boxed_env()
            }
            ("GET", "https://host/stremio/ipc-key/downloader/pause?id=dl-1")
            | ("GET", "https://host/stremio/ipc-key/downloader/resume?id=dl-1")
            | ("GET", "https://host/stremio/ipc-key/downloader/remove?id=dl-1") => {
                future::ok(Box::new(json!({ "success": true })) as Box<dyn Any + Send>).boxed_env()
            }
            _ => default_fetch_handler(request),
        }
    }

    let _env_mutex = TestEnv::reset().unwrap();

    for raw in BASE_URLS {
        let get_all_calls = AtomicUsize::new(0);
        *FETCH_HANDLER.write().unwrap() =
            Box::new(move |request| fetch_handler(request, &get_all_calls));
        REQUESTS.write().unwrap().clear();

        let mut profile = Profile {
            auth: Some(Auth {
                key: AuthKey("auth_key".to_owned()),
                user: User {
                    features: Some(UserFeatures {
                        profiles: 1,
                        catalog_weights: false,
                        stream_presets: false,
                        downloads: true,
                    }),
                    ..Default::default()
                },
            }),
            ..Default::default()
        };
        profile.settings.streaming_server_url = Url::parse(raw).unwrap();

        let mut runtime = None;
        let mut _rx = None;
        TestEnv::run(|| {
            let (streaming_server, effects) = StreamingServer::new::<TestEnv>(&profile);
            let (rt, rx) = Runtime::<TestEnv, _>::new(
                TestModel {
                    ctx: Ctx {
                        profile,
                        ..Default::default()
                    },
                    streaming_server,
                },
                effects.into_iter().collect(),
                1000,
            );
            runtime = Some(rt);
            _rx = Some(rx);
        });

        let runtime = runtime.unwrap();
        TestEnv::run(|| {
            let dispatch = |action: ActionStreamingServer| {
                runtime.dispatch(RuntimeAction {
                    field: None,
                    action: Action::StreamingServer(action),
                });
            };

            dispatch(ActionStreamingServer::UpdateSettings(
                streaming_server_settings(),
            ));
            dispatch(ActionStreamingServer::UpdateCacheRoot {
                transport_url: Url::parse(raw).unwrap(),
                cache_root: "/tmp/cache".to_owned(),
            });
            dispatch(ActionStreamingServer::PlayOnDevice(PlayOnDeviceArgs {
                device: "living room".to_owned(),
                source: "https://example.com/movie.mp4".to_owned(),
                time: Some(0),
                subtitles: None,
            }));
            dispatch(ActionStreamingServer::CastToDevice(PlayOnDeviceArgs {
                device: "living room".to_owned(),
                source: "https://example.com/movie.mp4".to_owned(),
                time: Some(0),
                subtitles: None,
            }));
            dispatch(ActionStreamingServer::SetIpcKey("ipc-key".to_owned()));
            dispatch(ActionStreamingServer::AddDownload(AddDownloadArgs::Url(
                "https://example.com/movie.mp4?a=1&b=2".to_owned(),
            )));
            dispatch(ActionStreamingServer::GetDownloads);
            dispatch(ActionStreamingServer::GetDownloadById("dl-1".to_owned()));
            dispatch(ActionStreamingServer::PauseDownload("dl-1".to_owned()));
            dispatch(ActionStreamingServer::ResumeDownload("dl-1".to_owned()));
            dispatch(ActionStreamingServer::RemoveDownload("dl-1".to_owned()));
        });
        let is_settings_ready = matches!(
            runtime.model().unwrap().streaming_server.settings,
            Loadable::Ready(_)
        );

        let requests: Vec<(String, String)> = REQUESTS
            .read()
            .unwrap()
            .iter()
            .map(|req| (req.method.clone(), req.url.clone()))
            .collect();

        for (_, url) in &requests {
            let parsed = Url::parse(url).unwrap();
            assert!(parsed.path().starts_with("/stremio/"), "{raw} -> {url}");
            assert!(!parsed.path().contains("//"), "{raw} -> {url}");
            assert_eq!(parsed.fragment(), None, "{raw} -> {url}");
        }

        for expected in [
            ("GET", "https://host/stremio/settings"),
            ("POST", "https://host/stremio/settings"),
            ("GET", "https://host/stremio/casting"),
            ("GET", "https://host/stremio/network-info"),
            ("GET", "https://host/stremio/device-info"),
            (
                "GET",
                "https://host/stremio/get-https?authKey=auth_key&ipAddress=192.168.0.10",
            ),
            (
                "POST",
                "https://host/stremio/casting/living%20room/player",
            ),
            ("GET", "https://host/stremio/ipc-key/downloader/getAll"),
            (
                "GET",
                "https://host/stremio/ipc-key/downloader/add?url=https%3A%2F%2Fexample.com%2Fmovie.mp4%3Fa%3D1%26b%3D2",
            ),
            ("GET", "https://host/stremio/ipc-key/downloader/get?id=dl-1"),
            (
                "GET",
                "https://host/stremio/ipc-key/downloader/pause?id=dl-1",
            ),
            (
                "GET",
                "https://host/stremio/ipc-key/downloader/resume?id=dl-1",
            ),
            (
                "GET",
                "https://host/stremio/ipc-key/downloader/remove?id=dl-1",
            ),
        ] {
            assert!(
                requests
                    .iter()
                    .any(|(m, u)| m == expected.0 && u == expected.1),
                "{raw}: missing {} {}, got {requests:?}",
                expected.0,
                expected.1
            );
        }

        assert!(is_settings_ready);
    }
}

#[test]
fn stream_convert_and_download_urls_keep_base_path() {
    let archive_url = ArchiveUrl {
        url: Url::parse("https://example.com/archive.bin").unwrap(),
        bytes: None,
    };
    let download_info = sample_download_info();

    for raw in BASE_URLS {
        let base = Url::parse(raw).unwrap();

        let torrent = Stream {
            source: StreamSource::Torrent {
                info_hash: INFO_HASH_BYTES,
                file_idx: Some(2),
                announce: vec!["http://tracker.example/announce".to_owned()],
                file_must_include: vec![".*\\.mp4$".to_owned()],
            },
            ..Default::default()
        }
        .convert(Some(&base))
        .unwrap();
        let ConvertedStreamSource::Torrent { url, .. } = torrent.source else {
            panic!("expected torrent stream");
        };
        assert_stremio_url(
            url.as_str(),
            &format!(
                "https://host/stremio/{INFO_HASH}/2?tr=http%3A%2F%2Ftracker.example%2Fannounce&f=.*%5C.mp4%24"
            ),
        );

        let youtube = Stream {
            source: StreamSource::YouTube {
                yt_id: "dQw4w9WgXcQ".to_owned(),
            },
            ..Default::default()
        }
        .convert(Some(&base))
        .unwrap();
        let ConvertedStreamSource::YouTube { url, .. } = youtube.source else {
            panic!("expected youtube stream");
        };
        assert_stremio_url(url.as_str(), "https://host/stremio/yt/dQw4w9WgXcQ");

        let ftp = Stream {
            source: StreamSource::Url {
                url: Url::parse("ftp://files.example.com/dir/my%20movie.mkv").unwrap(),
            },
            ..Default::default()
        }
        .convert(Some(&base))
        .unwrap();
        let ConvertedStreamSource::Url { url } = ftp.source else {
            panic!("expected url stream");
        };
        assert_eq!(url.path(), "/stremio/ftp/my%20movie.mkv");
        assert!(!url.path().contains("//"));
        assert!(url.query_pairs().any(|(k, _)| k == "lz"));

        for (prefix, source) in [
            (
                "rar",
                StreamSource::Rar {
                    urls: vec![archive_url.clone()],
                    file_idx: None,
                    file_must_include: vec![],
                },
            ),
            (
                "zip",
                StreamSource::Zip {
                    urls: vec![archive_url.clone()],
                    file_idx: None,
                    file_must_include: vec![],
                },
            ),
            (
                "7zip",
                StreamSource::Zip7 {
                    urls: vec![archive_url.clone()],
                    file_idx: None,
                    file_must_include: vec![],
                },
            ),
            (
                "tgz",
                StreamSource::Tgz {
                    urls: vec![archive_url.clone()],
                    file_idx: None,
                    file_must_include: vec![],
                },
            ),
            (
                "tar",
                StreamSource::Tar {
                    urls: vec![archive_url.clone()],
                    file_idx: None,
                    file_must_include: vec![],
                },
            ),
            (
                "nzb",
                StreamSource::Nzb {
                    url: Some(Url::parse("https://example.com/file.nzb").unwrap()),
                    urls: vec![],
                    servers: vec![Url::parse("nntps://news.example.com").unwrap()],
                },
            ),
        ] {
            let converted = Stream {
                source,
                ..Default::default()
            }
            .convert(Some(&base))
            .unwrap();
            let ConvertedStreamSource::Url { url } = converted.source else {
                panic!("expected url stream for {prefix}");
            };
            assert_eq!(url.path(), format!("/stremio/{prefix}/create"));
            assert!(!url.path().contains("//"));
            assert!(url.query_pairs().any(|(k, _)| k == "lz"));
        }

        let proxied = Stream {
            source: StreamSource::Url {
                url: Url::parse("http://domain.root/some/path?param=some&foo=bar").unwrap(),
            },
            behavior_hints: StreamBehaviorHints {
                proxy_headers: Some(StreamProxyHeaders {
                    request: HashMap::from([("Authorization".to_owned(), "my+token".to_owned())]),
                    response: HashMap::from([(
                        "Content-Type".to_owned(),
                        "application/xml".to_owned(),
                    )]),
                }),
                ..Default::default()
            },
            ..Default::default()
        }
        .convert(Some(&base))
        .unwrap();
        let ConvertedStreamSource::Url { url } = proxied.source else {
            panic!("expected proxied url stream");
        };
        assert_stremio_url(
            url.as_str(),
            "https://host/stremio/proxy/d=http%3A%2F%2Fdomain.root&h=Authorization%3Amy%2Btoken&r=Content-Type%3Aapplication%2Fxml/some/path?param=some&foo=bar",
        );

        let downloaded = Stream {
            source: StreamSource::Url {
                url: Url::parse(
                    "http://127.0.0.1:11470/ipc-key/downloader/my%20stream?id=dl-1&external=1",
                )
                .unwrap(),
            },
            ..Default::default()
        }
        .downloaded_stream_url(&base)
        .unwrap();
        assert_stremio_url(
            downloaded.as_str(),
            "https://host/stremio/ipc-key/downloader/my%20stream?id=dl-1&external=1",
        );

        let from_download = Stream::from((&download_info, &base, "ipc-key"));
        let StreamSource::Url { url } = from_download.source else {
            panic!("expected download url stream");
        };
        assert_stremio_url(
            url.as_str(),
            "https://host/stremio/ipc-key/downloader/stream?id=dl-1&external=1",
        );
    }

    let opaque = Url::parse("data:text/plain,server").unwrap();
    let downloaded_opaque = Stream {
        source: StreamSource::Url {
            url: Url::parse("http://127.0.0.1:11470/movie.mp4").unwrap(),
        },
        ..Default::default()
    }
    .downloaded_stream_url(&opaque);
    assert_eq!(downloaded_opaque, None);
}

#[test]
fn supporter_subtitles_vtt_url_keeps_base_path() {
    let subtitle_url = Url::parse("https://community.example/c2.srt").unwrap();
    for raw in BASE_URLS {
        let base = Url::parse(raw).unwrap();
        let vtt_url = streaming_server_subtitles_vtt_url(&base, &subtitle_url).unwrap();
        assert_stremio_url(
            vtt_url.as_str(),
            "https://host/stremio/subtitles.vtt?from=https%3A%2F%2Fcommunity.example%2Fc2.srt",
        );
    }
}
