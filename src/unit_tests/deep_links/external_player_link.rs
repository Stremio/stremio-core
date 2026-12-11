use crate::constants::{BASE64, URI_COMPONENT_ENCODE_SET};
use crate::deep_links::ExternalPlayerLink;
use crate::types::profile::Settings;
use crate::types::resource::{build_magnet_uri, Stream, StreamBehaviorHints, StreamSource};
use base64::Engine;
use magnet_url::Magnet;
use percent_encoding::utf8_percent_encode;
use std::str::FromStr;
use url::Url;

const DOWNLOAD_TORRENT_STR_URL: &str =
    "http://127.0.0.1:11470/dd8255ecdc7ca55fb0bbf81323d87062db1f6d1c/0?external=1&download=1";
const MAGNET_STR_URL: &str = "magnet:?xt=urn:btih:dd8255ecdc7ca55fb0bbf81323d87062db1f6d1c&tr=http%3A%2F%2Fbt1.archive.org%3A6969%2Fannounce";
const HTTP_STR_URL: &str = "http://domain.root/path";
const BASE64_HTTP_URL: &str = "data:application/octet-stream;charset=utf-8;base64,I0VYVE0zVQojRVhUSU5GOjAKaHR0cDovL2RvbWFpbi5yb290L3BhdGg=";
const STREAMING_SERVER_URL: &str = "http://127.0.0.1:11470";

#[test]
fn external_player_link_magnet() {
    let stream = Stream {
        source: StreamSource::Url {
            url: Url::from_str(MAGNET_STR_URL).unwrap(),
        },
        name: None,
        description: None,
        thumbnail: None,
        subtitles: vec![],
        behavior_hints: Default::default(),
    };
    let streaming_server_url = Some(Url::parse(STREAMING_SERVER_URL).unwrap());
    let settings = Settings::default();
    let epl = ExternalPlayerLink::from((&stream, streaming_server_url.as_ref(), &settings));
    assert_eq!(epl.download, None);
    assert_eq!(epl.magnet, Some(MAGNET_STR_URL.to_owned()));
    assert_eq!(epl.file_name, None);
}

#[test]
fn external_player_link_http() {
    let stream = Stream {
        source: StreamSource::Url {
            url: Url::from_str(HTTP_STR_URL).unwrap(),
        },
        name: None,
        description: None,
        thumbnail: None,
        subtitles: vec![],
        behavior_hints: Default::default(),
    };
    let streaming_server_url = Some(Url::parse(STREAMING_SERVER_URL).unwrap());
    let settings = Settings::default();
    let epl = ExternalPlayerLink::from((&stream, streaming_server_url.as_ref(), &settings));
    assert_eq!(epl.playlist, Some(BASE64_HTTP_URL.to_owned()));
    assert_eq!(epl.file_name, Some("playlist.m3u".to_string()));
}

#[test]
fn external_player_link_torrent() {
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
        subtitles: vec![],
        behavior_hints: Default::default(),
    };
    let streaming_server_url = Some(Url::parse(STREAMING_SERVER_URL).unwrap());
    let settings = Settings::default();
    let epl = ExternalPlayerLink::from((&stream, streaming_server_url.as_ref(), &settings));
    assert_eq!(
        epl.playlist,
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
                        URI_COMPONENT_ENCODE_SET
                    )
                )
            ))
        ))
    );
    assert_eq!(epl.download, Some(DOWNLOAD_TORRENT_STR_URL.to_owned()));
    assert_eq!(epl.file_name, Some("playlist.m3u".to_string()));
}

#[test]
fn external_player_link_external() {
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
        subtitles: vec![],
        behavior_hints: Default::default(),
    };
    let streaming_server_url = Some(Url::parse(STREAMING_SERVER_URL).unwrap());
    let settings = Settings::default();
    let epl = ExternalPlayerLink::from((&stream, streaming_server_url.as_ref(), &settings));
    assert_eq!(epl.web, Some(Url::from_str(HTTP_STR_URL).unwrap()));
    assert_eq!(epl.file_name, None);
}

#[test]
fn external_player_link_youtube() {
    let yt_id = "aqz-KE-bpKQ";
    let stream = Stream {
        source: StreamSource::YouTube {
            yt_id: yt_id.to_string(),
        },
        name: None,
        description: None,
        thumbnail: None,
        subtitles: vec![],
        behavior_hints: Default::default(),
    };
    let streaming_server_url = Some(Url::parse(STREAMING_SERVER_URL).unwrap());
    let settings = Settings::default();
    let epl = ExternalPlayerLink::from((&stream, streaming_server_url.as_ref(), &settings));
    assert_eq!(
        epl.playlist,
        Some(format!(
            "data:application/octet-stream;charset=utf-8;base64,{}",
            BASE64.encode(format!(
                "#EXTM3U\n#EXTINF:0\n{}/yt/{}",
                STREAMING_SERVER_URL, yt_id
            ))
        ))
    );
    assert_eq!(epl.file_name, Some("playlist.m3u".to_string()));
}

#[test]
fn external_player_link_player_frame() {
    let stream = Stream {
        source: StreamSource::PlayerFrame {
            player_frame_url: Url::from_str(HTTP_STR_URL).unwrap(),
        },
        name: None,
        description: None,
        thumbnail: None,
        subtitles: vec![],
        behavior_hints: Default::default(),
    };
    let streaming_server_url = Some(Url::parse(STREAMING_SERVER_URL).unwrap());
    let settings = Settings::default();
    let epl = ExternalPlayerLink::from((&stream, streaming_server_url.as_ref(), &settings));
    assert_eq!(epl.playlist, None);
    assert_eq!(epl.file_name, None);
}

#[test]
fn external_player_link_with_vlc_player() {
    let stream = Stream {
        source: StreamSource::Url {
            url: Url::from_str("http://example.com/stream").unwrap(),
        },
        name: None,
        description: None,
        thumbnail: None,
        subtitles: vec![],
        behavior_hints: Default::default(),
    };

    let streaming_server_url = Some(Url::parse(STREAMING_SERVER_URL).unwrap());

    let settings = Settings {
        player_type: Some("vlc".to_string()),
        streaming_server_url: Url::parse(STREAMING_SERVER_URL).unwrap(),
        ..Default::default()
    };

    let epl = ExternalPlayerLink::from((&stream, streaming_server_url.as_ref(), &settings));

    let open_player = epl.open_player.as_ref().unwrap();

    assert_eq!(
        open_player.android,
        Some("intent://example.com/stream#Intent;package=org.videolan.vlc;type=video;scheme=https;end".to_string())
    );
    assert_eq!(
        open_player.ios,
        Some(
            "vlc-x-callback://x-callback-url/stream?url=http%3A%2F%2Fexample.com%2Fstream"
                .to_string()
        )
    );
    assert_eq!(
        open_player.windows,
        Some("vlc://http://example.com/stream".to_string())
    );
}

#[test]
fn vlc_callback_preserves_stream_urls_with_equals_signs() {
    let settings = Settings {
        player_type: Some("vlc".to_owned()),
        ..Default::default()
    };
    let urls = [
        "https://example.com/streaming_provider/padded==/stream",
        "https://example.com/stream?info_hash=abc",
        "https://example.com/streaming_provider/padded==/stream?info_hash=abc&token=a%2Bb",
    ];

    for url in urls {
        let stream = Stream {
            source: StreamSource::Url {
                url: Url::parse(url).unwrap(),
            },
            name: None,
            description: None,
            thumbnail: None,
            subtitles: vec![],
            behavior_hints: Default::default(),
        };
        let links = ExternalPlayerLink::from((&stream, None, &settings));
        let open_player = links.open_player.unwrap();

        for href in [open_player.ios, open_player.visionos] {
            let href = Url::parse(&href.unwrap()).unwrap();
            assert_eq!(href.scheme(), "vlc-x-callback");
            assert_eq!(href.host_str(), Some("x-callback-url"));
            assert_eq!(href.path(), "/stream");
            // VLC 3.7.4 splits the encoded query on '=' before decoding the value.
            let query = href.query().unwrap();
            assert_eq!(query.matches('=').count(), 1);
            assert_eq!(query.split('&').count(), 1);
            let parameters: Vec<_> = href.query_pairs().collect();
            assert_eq!(parameters, vec![("url".into(), url.into())]);
        }
    }
}

#[test]
fn external_player_link_with_mxplayer() {
    let stream = Stream {
        source: StreamSource::Url {
            url: Url::from_str("http://example.com/stream").unwrap(),
        },
        name: None,
        description: None,
        thumbnail: None,
        subtitles: vec![],
        behavior_hints: Default::default(),
    };

    let streaming_server_url = Some(Url::parse(STREAMING_SERVER_URL).unwrap());

    let settings = Settings {
        player_type: Some("mxplayer".to_string()),
        streaming_server_url: Url::parse(STREAMING_SERVER_URL).unwrap(),
        ..Default::default()
    };

    let epl = ExternalPlayerLink::from((&stream, streaming_server_url.as_ref(), &settings));

    assert_eq!(
        epl.open_player.unwrap().android,
        Some("intent://example.com/stream#Intent;package=com.mxtech.videoplayer.ad;type=video;scheme=https;end".to_string())
    );
}

#[test]
fn external_player_link_with_justplayer() {
    let stream = Stream {
        source: StreamSource::Url {
            url: Url::from_str("http://example.com/stream").unwrap(),
        },
        name: None,
        description: None,
        thumbnail: None,
        subtitles: vec![],
        behavior_hints: Default::default(),
    };

    let streaming_server_url = Some(Url::parse(STREAMING_SERVER_URL).unwrap());

    let settings = Settings {
        player_type: Some("justplayer".to_string()),
        streaming_server_url: Url::parse(STREAMING_SERVER_URL).unwrap(),
        ..Default::default()
    };

    let epl = ExternalPlayerLink::from((&stream, streaming_server_url.as_ref(), &settings));

    assert_eq!(
        epl.open_player.unwrap().android,
        Some("intent://example.com/stream#Intent;package=com.brouken.player;type=video;scheme=https;end".to_string())
    );
}

#[test]
fn external_player_link_with_outplayer() {
    let stream = Stream {
        source: StreamSource::Url {
            url: Url::from_str("http://example.com/stream").unwrap(),
        },
        name: None,
        description: None,
        thumbnail: None,
        subtitles: vec![],
        behavior_hints: Default::default(),
    };

    let streaming_server_url = Some(Url::parse(STREAMING_SERVER_URL).unwrap());

    let settings = Settings {
        player_type: Some("outplayer".to_string()),
        streaming_server_url: Url::parse(STREAMING_SERVER_URL).unwrap(),
        ..Default::default()
    };

    let epl = ExternalPlayerLink::from((&stream, streaming_server_url.as_ref(), &settings));

    assert_eq!(
        epl.open_player.unwrap().ios,
        Some("outplayer://example.com/stream".to_string())
    );
}

#[test]
fn external_player_link_with_infuse() {
    let stream = Stream {
        source: StreamSource::Url {
            url: Url::from_str("http://example.com/stream").unwrap(),
        },
        name: Some("1080p".to_string()),
        description: None,
        thumbnail: None,
        subtitles: vec![],
        behavior_hints: StreamBehaviorHints {
            filename: Some("Amélie & Friends + 100%.mp4".to_string()),
            ..Default::default()
        },
    };

    let streaming_server_url = Some(Url::parse(STREAMING_SERVER_URL).unwrap());

    let settings = Settings {
        player_type: Some("infuse".to_string()),
        streaming_server_url: Url::parse(STREAMING_SERVER_URL).unwrap(),
        ..Default::default()
    };

    let epl = ExternalPlayerLink::from((&stream, streaming_server_url.as_ref(), &settings));

    let open_player = epl.open_player.as_ref().unwrap();

    assert_eq!(
        open_player.ios,
        Some("infuse://x-callback-url/play?x-success=stremio%3A%2F%2F%2Fplayer%3FexternalPlayerSuccess%3D1&x-error=stremio%3A%2F%2F%2Fplayer%3FexternalPlayerSuccess%3D0&url=http%3A%2F%2Fexample.com%2Fstream&filename=Am%C3%A9lie%20%26%20Friends%20%2B%20100%25.mp4".to_string())
    );
    let settings = Settings {
        player_type: Some("nativeplayer".into()),
        ..settings
    };
    assert_eq!(
        ExternalPlayerLink::from((&stream, streaming_server_url.as_ref(), &settings)).open_player,
        Some(crate::deep_links::OpenPlayerLink {
            tvos: Some("nativeplayer://x-callback-url/play?x-success=stremio%3A%2F%2F%2Fplayer%3FexternalPlayerSuccess%3D1&x-error=stremio%3A%2F%2F%2Fplayer%3FexternalPlayerSuccess%3D0&url=http%3A%2F%2Fexample.com%2Fstream&filename=Am%C3%A9lie%20%26%20Friends%20%2B%20100%25.mp4".into()),
            ..Default::default()
        })
    );
}

#[test]
fn external_player_link_with_infuse_without_filename() {
    let settings = Settings {
        player_type: Some("infuse".to_string()),
        ..Default::default()
    };
    for filename in [None, Some(String::new())] {
        let stream = Stream {
            source: StreamSource::Url {
                url: Url::from_str("http://example.com/My.Movie.mp4").unwrap(),
            },
            name: Some("1080p".to_string()),
            description: None,
            thumbnail: None,
            subtitles: vec![],
            behavior_hints: StreamBehaviorHints {
                filename,
                ..Default::default()
            },
        };
        let epl = ExternalPlayerLink::from((&stream, None, &settings));

        assert_eq!(
            epl.open_player.unwrap().ios,
            Some("infuse://x-callback-url/play?x-success=stremio%3A%2F%2F%2Fplayer%3FexternalPlayerSuccess%3D1&x-error=stremio%3A%2F%2F%2Fplayer%3FexternalPlayerSuccess%3D0&url=http%3A%2F%2Fexample.com%2FMy.Movie.mp4".to_string())
        );
    }
}

#[test]
fn external_player_link_and_callback_with_vidhub() {
    let stream = Stream {
        source: StreamSource::Url {
            url: Url::from_str("http://example.com/stream").unwrap(),
        },
        name: None,
        description: None,
        thumbnail: None,
        subtitles: vec![],
        behavior_hints: Default::default(),
    };

    let streaming_server_url = Some(Url::parse(STREAMING_SERVER_URL).unwrap());

    let settings = Settings {
        player_type: Some("vidhub".to_string()),
        streaming_server_url: Url::parse(STREAMING_SERVER_URL).unwrap(),
        ..Default::default()
    };

    let epl = ExternalPlayerLink::from((&stream, streaming_server_url.as_ref(), &settings));

    let open_player = epl.open_player.as_ref().unwrap();

    assert_eq!(
        open_player.ios,
        Some(
            "open-vidhub://x-callback-url/open?on-success=stremio%3A%2F%2F%2Fplayer%3FexternalPlayerSuccess%3D1&on-failed=stremio%3A%2F%2F%2Fplayer%3FexternalPlayerSuccess%3D0&url=http%3A%2F%2Fexample.com%2Fstream"
                .to_string()
        )
    );
}

#[test]
fn external_player_link_and_callback_with_cineultra() {
    let stream = Stream {
        source: StreamSource::Url {
            url: Url::from_str("http://example.com/stream").unwrap(),
        },
        name: None,
        description: None,
        thumbnail: None,
        subtitles: vec![],
        behavior_hints: Default::default(),
    };

    let streaming_server_url = Some(Url::parse(STREAMING_SERVER_URL).unwrap());

    let settings = Settings {
        player_type: Some("cineultra".to_string()),
        streaming_server_url: Url::parse(STREAMING_SERVER_URL).unwrap(),
        ..Default::default()
    };

    let epl = ExternalPlayerLink::from((&stream, streaming_server_url.as_ref(), &settings));

    let open_player = epl.open_player.as_ref().unwrap();

    assert_eq!(
        open_player.visionos,
        Some(
            "cineultra://playback?url=http%3A%2F%2Fexample.com%2Fstream&on-success=stremio%3A%2F%2F%2Fplayer%3FexternalPlayerSuccess%3D1&on-failed=stremio%3A%2F%2F%2Fplayer%3FexternalPlayerSuccess%3D0"
                .to_string()
        )
    );
}

#[test]
fn external_player_link_torrent_magnet_matches_magnet_serialization() {
    let info_hash = [
        0xdd, 0x82, 0x55, 0xec, 0xdc, 0x7c, 0xa5, 0x5f, 0xb0, 0xbb, 0xf8, 0x13, 0x23, 0xd8, 0x70,
        0x62, 0xdb, 0x1f, 0x6d, 0x1c,
    ];
    let announce = vec![
        "tracker:udp://tracker.example.com:80/announce".to_owned(),
        "dht:dd8255ecdc7ca55fb0bbf81323d87062db1f6d1c".to_owned(),
        "http://bt1.archive.org:6969/announce?a=1&b=2".to_owned(),
    ];
    let streaming_server_url = Some(Url::parse(STREAMING_SERVER_URL).unwrap());
    let settings = Settings::default();
    for (name, announce) in [
        (None, vec![]),
        (Some(String::new()), announce.clone()),
        (
            Some("Movie & Show = 1080p/ünïcode %20".to_owned()),
            announce,
        ),
    ] {
        let stream = Stream {
            source: StreamSource::Torrent {
                info_hash,
                file_idx: None,
                announce: announce.clone(),
                file_must_include: vec![],
            },
            name: name.clone(),
            description: None,
            thumbnail: None,
            subtitles: vec![],
            behavior_hints: Default::default(),
        };
        let expected = Magnet::new(&build_magnet_uri(&info_hash, &announce, name.as_ref()))
            .unwrap()
            .to_string()
            .parse::<Url>()
            .unwrap()
            .to_string();
        let epl = ExternalPlayerLink::from((&stream, streaming_server_url.as_ref(), &settings));
        assert_eq!(epl.magnet, Some(expected));
    }
}

#[test]
fn external_player_link_replaces_first_http_scheme() {
    let streaming_server_url = Some(Url::parse(STREAMING_SERVER_URL).unwrap());
    for (url, player_type, expected) in [
        (
            "https://example.com/stream?source=http://other.com",
            "outplayer",
            "outplayer://example.com/stream?source=http://other.com",
        ),
        (
            "rtmp://example.com/live?a=HTTP://upper.com&b=https://lower.com",
            "outplayer",
            "rtmp://example.com/live?a=HTTP://upper.com&b=outplayer://lower.com",
        ),
        (
            "rtmp://example.com/live?a=https:/x&b=httpss://y",
            "outplayer",
            "rtmp://example.com/live?a=https:/x&b=httpss://y",
        ),
        (
            "https://example.com/stream",
            "choose",
            "intent://example.com/stream#Intent;type=video/any;scheme=https;end",
        ),
    ] {
        let stream = Stream {
            source: StreamSource::Url {
                url: Url::from_str(url).unwrap(),
            },
            name: None,
            description: None,
            thumbnail: None,
            subtitles: vec![],
            behavior_hints: Default::default(),
        };
        let settings = Settings {
            player_type: Some(player_type.to_owned()),
            streaming_server_url: Url::parse(STREAMING_SERVER_URL).unwrap(),
            ..Default::default()
        };
        let open_player =
            ExternalPlayerLink::from((&stream, streaming_server_url.as_ref(), &settings))
                .open_player
                .unwrap();
        let actual = match player_type {
            "choose" => open_player.android,
            _ => open_player.ios,
        };
        assert_eq!(actual.as_deref(), Some(expected), "{url}");
    }
}
