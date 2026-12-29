use crate::constants::{BASE64, URI_COMPONENT_ENCODE_SET};
use crate::deep_links::StreamDeepLinks;
use crate::types::addon::{ResourcePath, ResourceRequest};
use crate::types::library::{LibraryItem, LibraryItemState};
use crate::types::profile::Settings;
use crate::types::resource::{
    MetaItem, Stream, StreamBehaviorHints, StreamProxyHeaders, StreamSource,
};
use base64::Engine;
use percent_encoding::utf8_percent_encode;
use std::collections::HashMap;
use std::str::FromStr;
use url::Url;

const MAGNET_STR_URL: &str = "magnet:?xt=urn:btih:dd8255ecdc7ca55fb0bbf81323d87062db1f6d1c";
const HTTP_STR_URL: &str = "http://domain.root/some/path";
const HTTP_WITH_QUERY_STR_URL: &str = "http://domain.root/some/path?param=some&foo=bar";
const BASE64_HTTP_URL: &str = "data:application/octet-stream;charset=utf-8;base64,I0VYVE0zVQojRVhUSU5GOjAKaHR0cDovL2RvbWFpbi5yb290L3NvbWUvcGF0aA==";
const STREAMING_SERVER_URL: &str = "http://127.0.0.1:11470";
const YT_ID: &str = "aqz-KE-bpKQ";

fn query_param(link: &str, name: &str) -> String {
    Url::parse(link)
        .unwrap()
        .query_pairs()
        .find(|(key, _)| key == name)
        .unwrap()
        .1
        .into_owned()
}

#[test]
fn stream_deep_links_magnet() {
    let stream = Stream {
        source: StreamSource::Url {
            url: Url::from_str(MAGNET_STR_URL).unwrap(),
        },
        name: None,
        description: None,
        thumbnail: None,
        badges: vec![],
        subtitles: vec![],
        behavior_hints: Default::default(),
    };
    let streaming_server_url = Some(Url::parse(STREAMING_SERVER_URL).unwrap());
    let settings = Settings::default();
    let sdl = StreamDeepLinks::from((&stream, streaming_server_url.as_ref(), &settings));
    assert_eq!(sdl.player, "stremio:///player/eAEBRgC5%2F3sidXJsIjoibWFnbmV0Oj94dD11cm46YnRpaDpkZDgyNTVlY2RjN2NhNTVmYjBiYmY4MTMyM2Q4NzA2MmRiMWY2ZDFjIn0%2BMhZF".to_string());
    assert_eq!(sdl.external_player.download, None);
    assert_eq!(sdl.external_player.magnet, Some(MAGNET_STR_URL.to_owned()),);
    assert_eq!(sdl.external_player.file_name, None);
}

#[test]
fn stream_deep_links_torrent_magnet() {
    let info_hash = [
        0xdd, 0x82, 0x55, 0xec, 0xdc, 0x7c, 0xa5, 0x5f, 0xb0, 0xbb, 0xf8, 0x13, 0x23, 0xd8, 0x70,
        0x62, 0xdb, 0x1f, 0x6d, 0x1c,
    ];
    let announce = vec!["http://bt1.archive.org:6969/announce".to_string()];
    let stream = Stream {
        source: StreamSource::Torrent {
            info_hash,
            file_idx: Some(0),
            announce,
            file_must_include: vec![],
        },
        name: Some("Test Torrent".to_string()),
        description: None,
        thumbnail: None,
        badges: vec![],
        subtitles: vec![],
        behavior_hints: Default::default(),
    };
    let settings = Settings::default();

    let sdl_with_server = StreamDeepLinks::from((
        &stream,
        Some(Url::parse(STREAMING_SERVER_URL).unwrap()).as_ref(),
        &settings,
    ));
    let magnet = sdl_with_server.external_player.magnet.as_deref().unwrap();
    assert!(magnet.starts_with("magnet:"), "magnet missing with server");
    assert!(magnet.contains("xt=urn:btih:"), "magnet missing xt param");
    assert!(magnet.contains("tr="), "magnet missing tracker");
    assert!(
        sdl_with_server.external_player.download.is_some(),
        "download URL should be present when server is running"
    );

    let sdl_no_server = StreamDeepLinks::from((&stream, None::<&Url>, &settings));
    let magnet = sdl_no_server.external_player.magnet.as_deref().unwrap();
    assert!(
        magnet.starts_with("magnet:"),
        "magnet missing without server"
    );
    assert!(magnet.contains("xt=urn:btih:"), "magnet missing xt param");
    assert_eq!(
        sdl_no_server.external_player.download, None,
        "download URL must be None when server is not running"
    );
}

#[test]
fn stream_deep_links_http() {
    let stream = Stream {
        source: StreamSource::Url {
            url: Url::from_str(HTTP_STR_URL).unwrap(),
        },
        name: None,
        description: None,
        thumbnail: None,
        badges: vec![],
        subtitles: vec![],
        behavior_hints: Default::default(),
    };
    let streaming_server_url = Some(Url::parse(STREAMING_SERVER_URL).unwrap());
    let settings = Settings::default();
    let sdl = StreamDeepLinks::from((&stream, streaming_server_url.as_ref(), &settings));
    assert_eq!(
        &sdl.player,
        "stremio:///player/eAEBJgDZ%2F3sidXJsIjoiaHR0cDovL2RvbWFpbi5yb290L3NvbWUvcGF0aCJ9AYANjw%3D%3D",
    );
    assert_eq!(
        sdl.external_player.playlist,
        Some(BASE64_HTTP_URL.to_owned()),
    );
    assert_eq!(sdl.external_player.streaming, Some(HTTP_STR_URL.to_owned()));
    assert_eq!(
        sdl.external_player.file_name,
        Some("playlist.m3u".to_string())
    );
}

#[test]
fn stream_deep_links_infuse_callback_returns_to_selected_item() {
    let stream = Stream {
        source: StreamSource::Url {
            url: Url::from_str(HTTP_STR_URL).unwrap(),
        },
        name: Some("1080p".to_string()),
        description: None,
        thumbnail: None,
        badges: vec![],
        subtitles: vec![],
        behavior_hints: StreamBehaviorHints {
            filename: Some("Example.Series.S01E02.mkv".to_string()),
            ..Default::default()
        },
    };
    let stream_request = ResourceRequest {
        base: Url::from_str("http://stream.addon").unwrap(),
        path: ResourcePath::without_extra("stream", "series", "tt123:1:2"),
    };
    let meta_request = ResourceRequest {
        base: Url::from_str("http://meta.addon").unwrap(),
        path: ResourcePath::without_extra("meta", "series", "tt123"),
    };

    let streaming_server_url = Some(Url::parse(STREAMING_SERVER_URL).unwrap());
    let settings = Settings {
        player_type: Some("infuse".to_string()),
        streaming_server_url: Url::parse(STREAMING_SERVER_URL).unwrap(),
        ..Default::default()
    };
    let sdl = StreamDeepLinks::from((
        &stream,
        &stream_request,
        &meta_request,
        streaming_server_url.as_ref(),
        &settings,
    ));
    let ios = sdl
        .external_player
        .open_player
        .as_ref()
        .unwrap()
        .ios
        .as_deref()
        .unwrap();

    assert_eq!(
        query_param(ios, "x-success"),
        "stremio:///detail/series/tt123/tt123%3A1%3A2"
    );
    assert_eq!(
        query_param(ios, "x-error"),
        "stremio:///detail/series/tt123/tt123%3A1%3A2"
    );
    assert_eq!(query_param(ios, "filename"), "Example.Series.S01E02.mkv");
    let settings = Settings {
        player_type: Some("nativeplayer".into()),
        ..settings.clone()
    };
    assert_eq!(
        StreamDeepLinks::from((
            &stream,
            &stream_request,
            &meta_request,
            streaming_server_url.as_ref(),
            &settings
        ))
        .external_player
        .open_player,
        Some(crate::deep_links::OpenPlayerLink {
            tvos: Some("nativeplayer://x-callback-url/play?x-success=stremio%3A%2F%2F%2Fdetail%2Fseries%2Ftt123%2Ftt123%253A1%253A2&x-error=stremio%3A%2F%2F%2Fdetail%2Fseries%2Ftt123%2Ftt123%253A1%253A2&url=http%3A%2F%2Fdomain.root%2Fsome%2Fpath&filename=Example.Series.S01E02.mkv".into()),
            ..Default::default()
        })
    );
}

#[test]
fn stream_deep_links_infuse_resumes_library_item_position() {
    let stream = Stream {
        source: StreamSource::Url {
            url: Url::from_str(HTTP_STR_URL).unwrap(),
        },
        name: None,
        description: None,
        thumbnail: None,
        badges: vec![],
        subtitles: vec![],
        behavior_hints: Default::default(),
    };
    let meta_request = ResourceRequest {
        base: Url::from_str("http://meta.addon").unwrap(),
        path: ResourcePath::without_extra("meta", "series", "tt123"),
    };
    let library_item = LibraryItem {
        id: "tt123".to_owned(),
        name: "Example".to_owned(),
        r#type: "series".to_owned(),
        poster: None,
        poster_shape: Default::default(),
        removed: false,
        temp: false,
        ctime: None,
        mtime: Default::default(),
        state: LibraryItemState {
            video_id: Some("tt123:1:2".to_owned()),
            time_offset: 125_500,
            ..Default::default()
        },
        behavior_hints: Default::default(),
    };
    let streaming_server_url = Some(Url::parse(STREAMING_SERVER_URL).unwrap());
    let settings = Settings {
        player_type: Some("infuse".to_string()),
        streaming_server_url: Url::parse(STREAMING_SERVER_URL).unwrap(),
        ..Default::default()
    };
    let infuse_link = |video_id: &str| {
        let stream_request = ResourceRequest {
            base: Url::from_str("http://stream.addon").unwrap(),
            path: ResourcePath::without_extra("stream", "series", video_id),
        };
        StreamDeepLinks::from((
            &stream,
            &stream_request,
            &meta_request,
            streaming_server_url.as_ref(),
            &settings,
            Some(&library_item),
        ))
        .external_player
        .open_player
        .unwrap()
        .ios
        .unwrap()
    };

    assert_eq!(query_param(&infuse_link("tt123:1:2"), "position"), "125");
    assert!(!infuse_link("tt123:1:3").contains("position="));
}

fn infuse_link_filename(
    meta_item: serde_json::Value,
    video_id: &str,
    stream_filename: Option<&str>,
    player_type: &str,
) -> Option<String> {
    let meta_item = serde_json::from_value::<MetaItem>(meta_item).unwrap();
    let stream = Stream {
        source: StreamSource::Torrent {
            info_hash: [1; 20],
            file_idx: Some(2),
            announce: vec![],
            file_must_include: vec![],
        },
        name: Some("1080p".to_owned()),
        description: None,
        thumbnail: None,
        subtitles: vec![],
        behavior_hints: StreamBehaviorHints {
            filename: stream_filename.map(str::to_owned),
            ..Default::default()
        },
    };
    let r#type = meta_item.preview.r#type.as_str();
    let stream_request = ResourceRequest {
        base: Url::from_str("http://stream.addon").unwrap(),
        path: ResourcePath::without_extra("stream", r#type, video_id),
    };
    let meta_request = ResourceRequest {
        base: Url::from_str("http://meta.addon").unwrap(),
        path: ResourcePath::without_extra("meta", r#type, &meta_item.preview.id),
    };
    let streaming_server_url = Url::parse(STREAMING_SERVER_URL).unwrap();
    let settings = Settings {
        player_type: Some(player_type.to_owned()),
        streaming_server_url: streaming_server_url.clone(),
        ..Default::default()
    };
    let link = StreamDeepLinks::from((
        &stream,
        &stream_request,
        &meta_request,
        Some(&streaming_server_url),
        &settings,
        None,
        Some(&meta_item),
    ))
    .external_player
    .open_player
    .unwrap()
    .tvos
    .unwrap();
    let filename = Url::parse(&link)
        .unwrap()
        .query_pairs()
        .find(|(key, _)| key == "filename")
        .map(|(_, value)| value.into_owned());
    filename
}

#[test]
fn stream_deep_links_infuse_names_series_streams_without_filename() {
    let series = serde_json::json!({
        "id": "tt123",
        "type": "series",
        "name": "Example: Series",
        "releaseInfo": "2008-2013",
        "videos": [
            { "id": "tt123:1:2", "title": "Second", "season": 1, "episode": 2 },
            { "id": "custom", "title": "Custom", "season": 10, "episode": 101 },
            { "id": "unnumbered", "title": "Unnumbered" },
        ],
    });
    let filename = |video_id: &str, stream_filename: Option<&str>| {
        infuse_link_filename(series.clone(), video_id, stream_filename, "infuse")
    };

    for missing in [None, Some(""), Some(" ")] {
        assert_eq!(
            filename("tt123:1:2", missing).as_deref(),
            Some("Example.Series.(2008).S01E02")
        );
    }
    assert_eq!(
        filename("custom", None).as_deref(),
        Some("Example.Series.(2008).S10E101")
    );
    assert_eq!(
        filename("unnumbered", None).as_deref(),
        Some("Example.Series.(2008)")
    );
    assert_eq!(
        filename("tt123:1:2", Some("Release.S01E02.mkv")).as_deref(),
        Some("Release.S01E02.mkv")
    );
    // Spaces don't survive the macOS shell
    let spaced = "Example's Series (2008) - S01E02 - Second (1080p).mkv";
    assert_eq!(
        filename("tt123:1:2", Some(spaced)).as_deref(),
        Some("Example's.Series.(2008).-.S01E02.-.Second.(1080p).mkv")
    );
    assert_eq!(
        infuse_link_filename(series.clone(), "tt123:1:2", Some(spaced), "nativeplayer").as_deref(),
        Some(spaced)
    );
    assert_eq!(
        infuse_link_filename(series.clone(), "tt123:1:2", None, "nativeplayer"),
        None
    );
}

#[test]
fn stream_deep_links_infuse_names_movie_streams_without_filename() {
    let filename = |name: &str, release_info: Option<&str>| {
        let movie = serde_json::json!({
            "id": "tt123",
            "type": "movie",
            "name": name,
            "releaseInfo": release_info,
        });
        infuse_link_filename(movie, "tt123", None, "infuse")
    };

    assert_eq!(
        filename("Am\u{e9}lie & Friends", Some("2001")).as_deref(),
        Some("Am\u{e9}lie.&.Friends.(2001)")
    );
    assert_eq!(
        filename("Example (2001)", Some("2001")).as_deref(),
        Some("Example.(2001)")
    );
    for release_info in [None, Some("TBA"), Some("Soon")] {
        assert_eq!(
            filename("Example", release_info).as_deref(),
            Some("Example")
        );
    }
    assert_eq!(filename(" ?/ ", Some("2001")), None);
}

#[test]
fn stream_deep_links_http_with_request_headers() {
    let stream = Stream {
        source: StreamSource::Url {
            url: Url::from_str(HTTP_STR_URL).unwrap(),
        },
        name: None,
        description: None,
        thumbnail: None,
        badges: vec![],
        subtitles: vec![],
        behavior_hints: StreamBehaviorHints {
            not_web_ready: false,
            binge_group: None,
            country_whitelist: None,
            filename: None,
            video_hash: None,
            video_size: None,
            proxy_headers: Some(StreamProxyHeaders {
                request: HashMap::from([("Authorization".to_string(), "my+token".to_string())]),
                response: Default::default(),
            }),
            other: Default::default(),
        },
    };
    let streaming_server_url = Some(Url::parse(STREAMING_SERVER_URL).unwrap());
    let settings = Settings::default();
    let sdl = StreamDeepLinks::from((&stream, streaming_server_url.as_ref(), &settings));
    assert_eq!(sdl.player, "stremio:///player/eAEBcACP%2F3sidXJsIjoiaHR0cDovL2RvbWFpbi5yb290L3NvbWUvcGF0aCIsImJlaGF2aW9ySGludHMiOnsicHJveHlIZWFkZXJzIjp7InJlcXVlc3QiOnsiQXV0aG9yaXphdGlvbiI6Im15K3Rva2VuIn19fX3Y5Cjf".to_string());
    assert_eq!(
        sdl.external_player.streaming,
        Some(format!(
            "{}/proxy/{}",
            STREAMING_SERVER_URL,
            "d=http%3A%2F%2Fdomain.root&h=Authorization%3Amy%2Btoken/some/path",
        ))
    );
}

#[test]
fn stream_deep_links_http_with_request_response_headers_and_query_params() {
    let stream = Stream {
        source: StreamSource::Url {
            url: Url::from_str(HTTP_WITH_QUERY_STR_URL).unwrap(),
        },
        name: None,
        description: None,
        thumbnail: None,
        badges: vec![],
        subtitles: vec![],
        behavior_hints: StreamBehaviorHints {
            not_web_ready: false,
            binge_group: None,
            country_whitelist: None,
            filename: None,
            video_hash: None,
            video_size: None,
            proxy_headers: Some(StreamProxyHeaders {
                request: HashMap::from([("Authorization".to_string(), "my+token".to_string())]),
                response: HashMap::from([(
                    "Content-Type".to_string(),
                    "application/xml".to_string(),
                )]),
            }),
            other: Default::default(),
        },
    };
    let streaming_server_url = Some(Url::parse(STREAMING_SERVER_URL).unwrap());
    let settings = Settings::default();
    let sdl = StreamDeepLinks::from((&stream, streaming_server_url.as_ref(), &settings));
    assert_eq!(sdl.player, "stremio:///player/eAEBsQBO%2F3sidXJsIjoiaHR0cDovL2RvbWFpbi5yb290L3NvbWUvcGF0aD9wYXJhbT1zb21lJmZvbz1iYXIiLCJiZWhhdmlvckhpbnRzIjp7InByb3h5SGVhZGVycyI6eyJyZXF1ZXN0Ijp7IkF1dGhvcml6YXRpb24iOiJteSt0b2tlbiJ9LCJyZXNwb25zZSI6eyJDb250ZW50LVR5cGUiOiJhcHBsaWNhdGlvbi94bWwifX19fT2nQI0%3D".to_string());
    assert_eq!(
        sdl.external_player.streaming,
        Some(format!(
            "{}/proxy/{}",
            STREAMING_SERVER_URL,
            "d=http%3A%2F%2Fdomain.root&h=Authorization%3Amy%2Btoken&r=Content-Type%3Aapplication%2Fxml/some/path?param=some&foo=bar",
        ))
    );
}

#[test]
fn stream_deep_links_torrent() {
    let info_hash = [
        0xdd, 0x82, 0x55, 0xec, 0xdc, 0x7c, 0xa5, 0x5f, 0xb0, 0xbb, 0xf8, 0x13, 0x23, 0xd8, 0x70,
        0x62, 0xdb, 0x1f, 0x6d, 0x1c,
    ];
    let file_idx = 0;
    let announce = vec!["http://bt1.archive.org:6969/announce".to_string()];
    let stream = Stream {
        source: StreamSource::Torrent {
            info_hash,
            file_idx: Some(file_idx),
            announce,
            file_must_include: vec![],
        },
        name: None,
        description: None,
        thumbnail: None,
        badges: vec![],
        subtitles: vec![],
        behavior_hints: Default::default(),
    };
    let streaming_server_url = Some(Url::parse(STREAMING_SERVER_URL).unwrap());
    let settings = Settings::default();
    let sdl = StreamDeepLinks::from((&stream, streaming_server_url.as_ref(), &settings));
    assert_eq!(sdl.player, "stremio:///player/eAEBdwCI%2F3siaW5mb0hhc2giOiJkZDgyNTVlY2RjN2NhNTVmYjBiYmY4MTMyM2Q4NzA2MmRiMWY2ZDFjIiwiZmlsZUlkeCI6MCwiYW5ub3VuY2UiOlsiaHR0cDovL2J0MS5hcmNoaXZlLm9yZzo2OTY5L2Fubm91bmNlIl19ndAlsw%3D%3D".to_string());
    assert_eq!(
        sdl.external_player.playlist,
        Some(format!(
            "data:application/octet-stream;charset=utf-8;base64,{}",
            BASE64.encode(format!(
                "#EXTM3U\n#EXTINF:0\n{}",
                format_args!(
                    "{}/{}/{}?tr={}",
                    STREAMING_SERVER_URL,
                    hex::encode(info_hash),
                    file_idx,
                    utf8_percent_encode(
                        "http://bt1.archive.org:6969/announce",
                        URI_COMPONENT_ENCODE_SET,
                    ),
                )
            ))
        ))
    );
    assert_eq!(
        sdl.external_player.streaming,
        Some(format!(
            "{}/{}/{}?tr={}",
            STREAMING_SERVER_URL,
            hex::encode(info_hash),
            file_idx,
            utf8_percent_encode(
                "http://bt1.archive.org:6969/announce",
                URI_COMPONENT_ENCODE_SET,
            ),
        ))
    );
    assert_eq!(
        sdl.external_player.file_name,
        Some("playlist.m3u".to_string())
    );
}

#[test]
fn stream_deep_links_torrent_without_file_index() {
    let info_hash = [
        0xdd, 0x82, 0x55, 0xec, 0xdc, 0x7c, 0xa5, 0x5f, 0xb0, 0xbb, 0xf8, 0x13, 0x23, 0xd8, 0x70,
        0x62, 0xdb, 0x1f, 0x6d, 0x1c,
    ];
    let announce = vec!["http://bt1.archive.org:6969/announce".to_string()];
    let stream = Stream {
        source: StreamSource::Torrent {
            info_hash,
            file_idx: None,
            announce,
            file_must_include: vec![],
        },
        name: None,
        description: None,
        thumbnail: None,
        badges: vec![],
        subtitles: vec![],
        behavior_hints: Default::default(),
    };
    let streaming_server_url = Some(Url::parse(STREAMING_SERVER_URL).unwrap());
    let settings = Settings::default();
    let sdl = StreamDeepLinks::from((&stream, streaming_server_url.as_ref(), &settings));
    assert_eq!(sdl.player, "stremio:///player/eAEBegCF%2F3siaW5mb0hhc2giOiJkZDgyNTVlY2RjN2NhNTVmYjBiYmY4MTMyM2Q4NzA2MmRiMWY2ZDFjIiwiZmlsZUlkeCI6bnVsbCwiYW5ub3VuY2UiOlsiaHR0cDovL2J0MS5hcmNoaXZlLm9yZzo2OTY5L2Fubm91bmNlIl19LmMnPg%3D%3D".to_string());
    assert_eq!(
        sdl.external_player.playlist,
        Some(format!(
            "data:application/octet-stream;charset=utf-8;base64,{}",
            BASE64.encode(format!(
                "#EXTM3U\n#EXTINF:0\n{}",
                format_args!(
                    "{}/{}/{}?tr={}",
                    STREAMING_SERVER_URL,
                    hex::encode(info_hash),
                    -1,
                    utf8_percent_encode(
                        "http://bt1.archive.org:6969/announce",
                        URI_COMPONENT_ENCODE_SET,
                    ),
                )
            ))
        ))
    );
    assert_eq!(
        sdl.external_player.streaming,
        Some(format!(
            "{}/{}/{}?tr={}",
            STREAMING_SERVER_URL,
            hex::encode(info_hash),
            -1,
            utf8_percent_encode(
                "http://bt1.archive.org:6969/announce",
                URI_COMPONENT_ENCODE_SET,
            ),
        ))
    );
    assert_eq!(
        sdl.external_player.file_name,
        Some("playlist.m3u".to_string())
    );
}

#[test]
fn stream_deep_links_external() {
    let stream = Stream {
        source: StreamSource::External {
            external_url: Some(Url::from_str(HTTP_STR_URL).unwrap()),
            android_tv_url: None,
            tizen_url: None,
            webos_url: None,
        },
        name: None,
        description: None,
        thumbnail: None,
        badges: vec![],
        subtitles: vec![],
        behavior_hints: Default::default(),
    };
    let streaming_server_url = Some(Url::parse(STREAMING_SERVER_URL).unwrap());
    let settings = Settings::default();
    let sdl = StreamDeepLinks::from((&stream, streaming_server_url.as_ref(), &settings));
    assert_eq!(&sdl.player, "stremio:///player/eAEBLgDR%2F3siZXh0ZXJuYWxVcmwiOiJodHRwOi8vZG9tYWluLnJvb3Qvc29tZS9wYXRoIn2LPRDS");
    assert_eq!(
        sdl.external_player.web,
        Some(Url::from_str(HTTP_STR_URL).unwrap()),
    );

    assert_eq!(sdl.external_player.file_name, None);
}

#[test]
fn stream_deep_links_youtube() {
    let stream = Stream {
        source: StreamSource::YouTube {
            yt_id: YT_ID.to_string(),
        },
        name: None,
        description: None,
        thumbnail: None,
        badges: vec![],
        subtitles: vec![],
        behavior_hints: Default::default(),
    };
    let streaming_server_url = Some(Url::parse(STREAMING_SERVER_URL).unwrap());
    let settings = Settings::default();
    let sdl = StreamDeepLinks::from((&stream, streaming_server_url.as_ref(), &settings));
    assert_eq!(
        sdl.player,
        "stremio:///player/eAEBFgDp%2F3sieXRJZCI6ImFxei1LRS1icEtRIn1RRQb5".to_string()
    );
    assert_eq!(
        sdl.external_player.playlist,
        Some(format!(
            "data:application/octet-stream;charset=utf-8;base64,{}",
            BASE64.encode(format!(
                "#EXTM3U\n#EXTINF:0\n{}/yt/{}",
                STREAMING_SERVER_URL, YT_ID
            ))
        ))
    );
    assert_eq!(
        sdl.external_player.file_name,
        Some("playlist.m3u".to_string())
    );
}

#[test]
fn stream_deep_links_player_frame() {
    let stream = Stream {
        source: StreamSource::PlayerFrame {
            player_frame_url: Url::from_str(HTTP_STR_URL).unwrap(),
        },
        name: None,
        description: None,
        thumbnail: None,
        badges: vec![],
        subtitles: vec![],
        behavior_hints: Default::default(),
    };
    let streaming_server_url = Some(Url::parse(STREAMING_SERVER_URL).unwrap());
    let settings = Settings::default();
    let sdl = StreamDeepLinks::from((&stream, streaming_server_url.as_ref(), &settings));
    assert_eq!(&sdl.player, "stremio:///player/eAEBMQDO%2F3sicGxheWVyRnJhbWVVcmwiOiJodHRwOi8vZG9tYWluLnJvb3Qvc29tZS9wYXRoIn2%2F2hHn");
    assert_eq!(sdl.external_player.playlist, None);
    assert_eq!(sdl.external_player.file_name, None);
}

#[test]
fn stream_deep_links_requests() {
    let stream = Stream {
        source: StreamSource::YouTube {
            yt_id: YT_ID.to_string(),
        },
        name: None,
        description: None,
        thumbnail: None,
        badges: vec![],
        subtitles: vec![],
        behavior_hints: Default::default(),
    };
    let stream_request = ResourceRequest {
        base: Url::from_str("http://domain.root").unwrap(),
        path: ResourcePath::without_extra("stream", "movie", format!("yt_id:{YT_ID}").as_str()),
    };
    let meta_request = ResourceRequest {
        base: Url::from_str("http://domain.root").unwrap(),
        path: ResourcePath::without_extra("meta", "movie", format!("yt_id:{YT_ID}").as_str()),
    };

    let streaming_server_url = Some(Url::parse(STREAMING_SERVER_URL).unwrap());
    let settings = Settings::default();
    let sdl = StreamDeepLinks::from((
        &stream,
        &stream_request,
        &meta_request,
        streaming_server_url.as_ref(),
        &settings,
    ));
    assert_eq!(sdl.player, format!(
        "stremio:///player/eAEBFgDp%2F3sieXRJZCI6ImFxei1LRS1icEtRIn1RRQb5/http%3A%2F%2Fdomain.root%2F/http%3A%2F%2Fdomain.root%2F/movie/yt_id%3A{}/yt_id%3A{}",
        YT_ID, YT_ID
    ));
    assert_eq!(
        sdl.external_player.playlist,
        Some(format!(
            "data:application/octet-stream;charset=utf-8;base64,{}",
            BASE64.encode(format!(
                "#EXTM3U\n#EXTINF:0\n{}/yt/{}",
                STREAMING_SERVER_URL, YT_ID
            ))
        ))
    );
    assert_eq!(
        sdl.external_player.file_name,
        Some("playlist.m3u".to_string())
    );
}
