use std::borrow::Cow;

use chrono::NaiveDate;
use percent_encoding::utf8_percent_encode;
use serde::Serialize;
use url::Url;

use crate::{
    constants::URI_COMPONENT_ENCODE_SET,
    models::{
        calendar::YearMonthDate, installed_addons_with_filters::InstalledAddonsRequest,
        library_with_filters::LibraryRequest,
    },
    types::{
        addon::{ExtraValue, ResourcePath, ResourceRequest},
        library::LibraryItem,
        profile::Settings,
        query_params_encode,
        resource::{
            build_magnet_uri, get_download_url, get_m3u_data_uri, get_magnet_url,
            get_streaming_url, MetaItem, MetaItemPreview, SeriesInfo, Stream, StreamSource, Video,
        },
        streams::{ConvertedStreamSource, StreamsItem},
    },
};

pub use error_link::ErrorLink;

mod error_link;

#[derive(Default, Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OpenPlayerLink {
    pub ios: Option<String>,
    pub android: Option<String>,
    pub windows: Option<String>,
    pub macos: Option<String>,
    pub linux: Option<String>,
    pub tizen: Option<String>,
    pub webos: Option<String>,
    pub chromeos: Option<String>,
    pub roku: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// VisionOS
    pub visionos: Option<String>,
    pub tvos: Option<String>,
}

#[derive(Default, Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExternalPlayerLink {
    pub download: Option<String>,
    pub magnet: Option<String>,
    pub streaming: Option<String>,
    /// m3u data URI
    pub playlist: Option<String>,
    /// Filename of the playlist
    pub file_name: Option<String>,
    pub open_player: Option<OpenPlayerLink>,
    /// External URL for Web
    pub web: Option<Url>,
    /// External URI for Android TV
    pub android_tv: Option<Url>,
    /// External payload for Tizen
    pub tizen: Option<String>,
    /// External payload for webOS
    pub webos: Option<String>,
}

/// Compute a magnet URI directly from a raw [`Stream`] source without needing conversion.
fn magnet_url_from_raw(stream: &Stream) -> Option<String> {
    match &stream.source {
        StreamSource::Url { url } if url.scheme() == "magnet" => Some(url.to_string()),
        StreamSource::Torrent {
            info_hash,
            announce,
            ..
        } => Some(build_magnet_uri(info_hash, announce, stream.name.as_ref())),
        _ => None,
    }
}

fn replace_http_scheme(url: &str, scheme: &str) -> String {
    url.match_indices("http")
        .find_map(|(start, _)| {
            let rest = &url[start + 4..];
            let rest = rest.strip_prefix('s').unwrap_or(rest);
            rest.strip_prefix("://").map(|rest| (start, rest))
        })
        .map(|(start, rest)| format!("{}{scheme}{rest}", &url[..start]))
        .unwrap_or_else(|| url.to_owned())
}

fn x_callback_open_player(
    player_type: &str,
    streaming_url: &str,
    success_url: &str,
    error_url: &str,
    position: Option<u64>,
    filename: Option<&str>,
) -> OpenPlayerLink {
    let success_url = utf8_percent_encode(success_url, URI_COMPONENT_ENCODE_SET);
    let error_url = utf8_percent_encode(error_url, URI_COMPONENT_ENCODE_SET);
    let url_encoded = utf8_percent_encode(streaming_url, URI_COMPONENT_ENCODE_SET);
    let position = position
        .map(|position| format!("&position={position}"))
        .unwrap_or_default();

    let mut url = format!(
        "{player_type}://x-callback-url/play?x-success={success_url}&x-error={error_url}&url={url_encoded}{position}"
    );

    let is_infuse = player_type == "infuse";
    let filename = filename.map(|filename| {
        if is_infuse {
            // The macOS shell encodes spaces as `+`, which Infuse doesn't decode, so it ignores the
            // filename and matches the url instead. Infuse treats dots and spaces as equivalent.
            Cow::Owned(filename.split_whitespace().collect::<Vec<_>>().join("."))
        } else {
            Cow::Borrowed(filename)
        }
    });
    if let Some(filename) = filename.filter(|filename| !filename.is_empty()) {
        let filename_encoded = utf8_percent_encode(&filename, URI_COMPONENT_ENCODE_SET);
        url.push_str(&format!("&filename={filename_encoded}"));
    }
    OpenPlayerLink {
        ios: is_infuse.then(|| url.clone()),
        macos: is_infuse.then(|| url.clone()),
        visionos: is_infuse.then(|| url.clone()),
        tvos: Some(url),
        ..Default::default()
    }
}

/// Build a filename that Infuse can match, e.g. `Title (2008) S01E02`, for streams without one.
/// Otherwise Infuse matches the last url segment, which is often only the index of the file.
fn infuse_filename(meta_item: &MetaItem, video_id: &str) -> Option<String> {
    let preview = &meta_item.preview;
    // Characters which Infuse advises against using in filenames
    let title = preview.name.replace(
        |character: char| {
            character.is_control()
                || matches!(
                    character,
                    '"' | '\\' | '/' | ':' | '|' | '<' | '>' | '*' | '?'
                )
        },
        " ",
    );
    let mut filename = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if filename.is_empty() {
        return None;
    }

    // `release_info` is either a year or a range of years, e.g. `2008-2013`
    let year = preview
        .release_info
        .as_deref()
        .and_then(|release_info| release_info.trim().get(..4))
        .filter(|year| year.bytes().all(|byte| byte.is_ascii_digit()))
        .map(|year| format!("({year})"));
    if let Some(year) = year.filter(|year| !filename.ends_with(year.as_str())) {
        filename.push_str(&format!(" {year}"));
    }

    let series_info = meta_item
        .videos
        .iter()
        .find(|video| video.id == video_id)
        .and_then(|video| video.series_info.as_ref());
    if let Some(SeriesInfo { season, episode }) = series_info {
        filename.push_str(&format!(" S{season:02}E{episode:02}"));
    }
    Some(filename)
}

impl From<(&Stream, Option<&Url>, &Settings)> for ExternalPlayerLink {
    /// Create an [`ExternalPlayerLink`] using the [`Stream`],
    /// the server url (from [`StreamingServer::base_url`] which indicates a running or not server)
    /// and the user's [`Settings`] in order to use the [`Settings::player_type`] for generating a
    /// player-specific url.
    ///
    /// [`StreamingServer::base_url`]: crate::models::streaming_server::StreamingServer::base_url
    fn from((stream, streaming_server_url, settings): (&Stream, Option<&Url>, &Settings)) -> Self {
        // Use streaming_server_url from settings if streaming_server is reachable
        let streaming_server_url = streaming_server_url.map(|_| &settings.streaming_server_url);
        match stream.convert(streaming_server_url) {
            Ok(ref converted) => {
                ExternalPlayerLink::from((converted, streaming_server_url, settings))
            }
            Err(_) => ExternalPlayerLink {
                magnet: magnet_url_from_raw(stream),
                ..Default::default()
            },
        }
    }
}

impl From<(&Stream<ConvertedStreamSource>, Option<&Url>, &Settings)> for ExternalPlayerLink {
    /// Create an [`ExternalPlayerLink`] using the [`Stream`],
    /// the server url (from [`StreamingServer::base_url`] which indicates a running or not server)
    /// and the user's [`Settings`] in order to use the [`Settings::player_type`] for generating a
    /// player-specific url.
    ///
    /// [`StreamingServer::base_url`]: crate::models::streaming_server::StreamingServer::base_url
    fn from(
        (stream, streaming_server_url, settings): (
            &Stream<ConvertedStreamSource>,
            Option<&Url>,
            &Settings,
        ),
    ) -> Self {
        let download = get_download_url(stream, streaming_server_url).map(String::from);
        let magnet = get_magnet_url(stream).map(String::from);
        let streaming = get_streaming_url(stream);
        let playlist = streaming.as_ref().map(get_m3u_data_uri);
        let file_name = playlist.as_ref().map(|_| "playlist.m3u".to_owned());

        let open_player = match &streaming {
            Some(url) => {
                let url_encoded = utf8_percent_encode(url.as_str(), URI_COMPONENT_ENCODE_SET);

                match settings.player_type.as_ref() {
                Some(player_type) => match player_type.as_str() {
                    "choose" => Some(OpenPlayerLink {
                        android: Some(format!(
                            "{}#Intent;type=video/any;scheme=https;end",
                            replace_http_scheme(url.as_str(), "intent://"),
                        )),
                        ..Default::default()
                    }),
                    "vlc" => Some(OpenPlayerLink {
                        ios: Some(format!("vlc-x-callback://x-callback-url/stream?url={url_encoded}")),
                        visionos: Some(format!("vlc-x-callback://x-callback-url/stream?url={url_encoded}")),
                        android: Some(format!(
                            "{}#Intent;package=org.videolan.vlc;type=video;scheme=https;end",
                            replace_http_scheme(url.as_str(), "intent://"),
                        )),
                        windows: Some(format!("vlc://{url}")),
                        ..Default::default()
                    }),
                    "mxplayer" => Some(OpenPlayerLink {
                        android: Some(format!(
                            "{}#Intent;package=com.mxtech.videoplayer.ad;type=video;scheme=https;end",
                            replace_http_scheme(url.as_str(), "intent://"),
                        )),
                        ..Default::default()
                    }),
                    "justplayer" => Some(OpenPlayerLink {
                        android: Some(format!(
                            "{}#Intent;package=com.brouken.player;type=video;scheme=https;end",
                            replace_http_scheme(url.as_str(), "intent://"),
                        )),
                        ..Default::default()
                    }),
                    "outplayer" => Some(OpenPlayerLink {
                        ios: Some(replace_http_scheme(url.as_str(), "outplayer://")),
                        visionos: Some(replace_http_scheme(url.as_str(), "outplayer://")),
                        ..Default::default()
                    }),
                    "infuse" | "nativeplayer" => Some(x_callback_open_player(
                        player_type,
                        url.as_str(),
                        "stremio:///player?externalPlayerSuccess=1",
                        "stremio:///player?externalPlayerSuccess=0",
                        None,
                        stream.behavior_hints.filename.as_deref(),
                    )),
                    "vidhub" => Some(OpenPlayerLink {
                        ios: Some(format!("open-vidhub://x-callback-url/open?on-success=stremio%3A%2F%2F%2Fplayer%3FexternalPlayerSuccess%3D1&on-failed=stremio%3A%2F%2F%2Fplayer%3FexternalPlayerSuccess%3D0&url={url_encoded}")),
                        macos: Some(format!("open-vidhub://x-callback-url/open?on-success=stremio%3A%2F%2F%2Fplayer%3FexternalPlayerSuccess%3D1&on-failed=stremio%3A%2F%2F%2Fplayer%3FexternalPlayerSuccess%3D0&url={url_encoded}")),
                        ..Default::default()
                    }),
                    "cineultra" => Some(OpenPlayerLink {
                        visionos: Some(format!("cineultra://playback?url={url_encoded}&on-success=stremio%3A%2F%2F%2Fplayer%3FexternalPlayerSuccess%3D1&on-failed=stremio%3A%2F%2F%2Fplayer%3FexternalPlayerSuccess%3D0")),
                        ..Default::default()
                    }),
                    "iina" => Some(OpenPlayerLink {
                        macos: Some(format!("iina://weblink?url={url_encoded}")),
                       ..Default::default()
                    }),
                    "mpv" => Some(OpenPlayerLink {
                        macos: Some(format!("mpv://{url}")),
                       ..Default::default()
                    }),
                    "moonplayer" => Some(OpenPlayerLink {
                        visionos: Some(format!("moonplayer://open?url={url}")),
                        ..Default::default()
                    }),
                    "m3u" => Some(OpenPlayerLink {
                        linux: playlist.to_owned(),
                        windows: playlist.to_owned(),
                        macos: playlist.to_owned(),
                        android: playlist.to_owned(),
                        ios: playlist.to_owned(),
                       ..Default::default()
                    }),
                    _ => None,
                },
                None => None,
            }
            }
            None => None,
        };
        let (web, android_tv, tizen, webos) = match &stream.source {
            ConvertedStreamSource::External {
                external_url,
                android_tv_url,
                tizen_url,
                webos_url,
                ..
            } => (
                external_url.to_owned(),
                android_tv_url.to_owned(),
                tizen_url.to_owned(),
                webos_url.to_owned(),
            ),
            _ => (None, None, None, None),
        };
        ExternalPlayerLink {
            download,
            magnet,
            streaming: streaming.map(String::from),
            playlist,
            file_name,
            open_player,
            web,
            android_tv,
            tizen,
            webos,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryItemDeepLinks {
    pub meta_details_videos: Option<String>,
    pub meta_details_streams: Option<String>,
    pub player: Option<String>,
    pub external_player: Option<ExternalPlayerLink>,
}

impl From<(&LibraryItem, Option<&StreamsItem>, Option<&Url>, &Settings)> for LibraryItemDeepLinks {
    fn from(
        (item, streams_item, streaming_server_url, settings): (
            &LibraryItem,
            Option<&StreamsItem>,
            Option<&Url>,
            &Settings,
        ),
    ) -> Self {
        let position = item
            .state
            .time_offset
            .checked_div(1000)
            .filter(|position| *position > 0);
        LibraryItemDeepLinks {
            meta_details_videos: item.behavior_hints.default_video_id.is_none().then(|| {
                format!(
                    "stremio:///detail/{}/{}",
                    utf8_percent_encode(&item.r#type, URI_COMPONENT_ENCODE_SET),
                    utf8_percent_encode(&item.id, URI_COMPONENT_ENCODE_SET)
                )
            }),
            meta_details_streams: item
                .state
                .video_id
                .as_ref()
                .filter(|_video_id| item.state.time_offset > 0)
                .or(item.behavior_hints.default_video_id.as_ref())
                .map(|video_id| {
                    format!(
                        "stremio:///detail/{}/{}/{}",
                        utf8_percent_encode(&item.r#type, URI_COMPONENT_ENCODE_SET),
                        utf8_percent_encode(&item.id, URI_COMPONENT_ENCODE_SET),
                        utf8_percent_encode(video_id, URI_COMPONENT_ENCODE_SET)
                    )
                }),
            // We have the stream so use the same logic as in StreamDeepLinks
            player: streams_item.map(|streams_item| match streams_item.stream.encode() {
                Ok(encoded_stream) => format!(
                    "stremio:///player/{}/{}/{}/{}/{}/{}{}",
                    utf8_percent_encode(&encoded_stream, URI_COMPONENT_ENCODE_SET),
                    utf8_percent_encode(
                        streams_item.stream_transport_url.as_str(),
                        URI_COMPONENT_ENCODE_SET
                    ),
                    utf8_percent_encode(
                        streams_item.meta_transport_url.as_str(),
                        URI_COMPONENT_ENCODE_SET
                    ),
                    utf8_percent_encode(&streams_item.r#type, URI_COMPONENT_ENCODE_SET),
                    utf8_percent_encode(&streams_item.meta_id, URI_COMPONENT_ENCODE_SET),
                    utf8_percent_encode(&streams_item.video_id, URI_COMPONENT_ENCODE_SET),
                    position
                        .map(|position| format!("?position={position}"))
                        .unwrap_or_default()
                ),
                Err(error) => ErrorLink::from(error).into(),
            }),
            // We have the streams bucket item so use the same logic as in StreamDeepLinks
            external_player: streams_item.map(|item| {
                let mut external_player =
                    ExternalPlayerLink::from((&item.stream, streaming_server_url, settings));
                if let Some(player_type @ ("infuse" | "nativeplayer")) =
                    settings.player_type.as_deref()
                {
                    if let Some(streaming) = external_player.streaming.as_deref() {
                        let callback_url = format!(
                            "stremio:///detail/{}/{}/{}",
                            utf8_percent_encode(&item.r#type, URI_COMPONENT_ENCODE_SET),
                            utf8_percent_encode(&item.meta_id, URI_COMPONENT_ENCODE_SET),
                            utf8_percent_encode(&item.video_id, URI_COMPONENT_ENCODE_SET)
                        );
                        external_player.open_player = Some(x_callback_open_player(
                            player_type,
                            streaming,
                            &callback_url,
                            &callback_url,
                            position,
                            item.stream.behavior_hints.filename.as_deref(),
                        ));
                    }
                }
                external_player
            }),
        }
    }
}

#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MetaItemDeepLinks {
    pub meta_details_videos: Option<String>,
    pub meta_details_streams: Option<String>,
    pub player: Option<String>,
}

impl From<&ResourcePath> for MetaItemDeepLinks {
    fn from(resource_path: &ResourcePath) -> Self {
        MetaItemDeepLinks {
            meta_details_videos: Some(format!(
                "stremio:///detail/{}/{}",
                utf8_percent_encode(&resource_path.r#type, URI_COMPONENT_ENCODE_SET),
                utf8_percent_encode(&resource_path.id, URI_COMPONENT_ENCODE_SET)
            )),
            meta_details_streams: None,
            player: None,
        }
    }
}

impl From<(MetaItemPreview, &ResourceRequest)> for MetaItemDeepLinks {
    fn from((item, request): (MetaItemPreview, &ResourceRequest)) -> Self {
        Self::from((&item, request))
    }
}

impl From<(&MetaItemPreview, &ResourceRequest)> for MetaItemDeepLinks {
    fn from((item, request): (&MetaItemPreview, &ResourceRequest)) -> Self {
        let default_video_id = if item.behavior_hints.is_live(&item.r#type) {
            Some(&item.id)
        } else {
            item.behavior_hints.default_video_id.as_ref()
        };
        MetaItemDeepLinks {
            meta_details_videos: default_video_id.is_none().then(|| {
                format!(
                    "stremio:///detail/{}/{}",
                    utf8_percent_encode(&item.r#type, URI_COMPONENT_ENCODE_SET),
                    utf8_percent_encode(&item.id, URI_COMPONENT_ENCODE_SET)
                )
            }),
            meta_details_streams: default_video_id.map(|video_id| {
                format!(
                    "stremio:///detail/{}/{}/{}",
                    utf8_percent_encode(&item.r#type, URI_COMPONENT_ENCODE_SET),
                    utf8_percent_encode(&item.id, URI_COMPONENT_ENCODE_SET),
                    utf8_percent_encode(video_id, URI_COMPONENT_ENCODE_SET)
                )
            }),
            player: item
                .behavior_hints
                .default_video_id
                .as_deref()
                .and_then(|default_video_id| {
                    Stream::youtube(default_video_id).map(|stream| (default_video_id, stream))
                })
                .map(|(default_video_id, stream)| {
                    Ok::<_, anyhow::Error>(format!(
                        "stremio:///player/{}/{}/{}/{}/{}/{}",
                        utf8_percent_encode(&stream.encode()?, URI_COMPONENT_ENCODE_SET),
                        utf8_percent_encode(request.base.as_str(), URI_COMPONENT_ENCODE_SET),
                        utf8_percent_encode(request.base.as_str(), URI_COMPONENT_ENCODE_SET),
                        utf8_percent_encode(&item.r#type, URI_COMPONENT_ENCODE_SET),
                        utf8_percent_encode(&item.id, URI_COMPONENT_ENCODE_SET),
                        utf8_percent_encode(default_video_id, URI_COMPONENT_ENCODE_SET),
                    ))
                })
                .transpose()
                .unwrap_or_else(|error| Some(ErrorLink::from(error).into())),
        }
    }
}

impl From<(&MetaItem, &ResourceRequest)> for MetaItemDeepLinks {
    fn from((item, request): (&MetaItem, &ResourceRequest)) -> Self {
        MetaItemDeepLinks::from((&item.preview, request))
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoDeepLinks {
    pub meta_details_videos: String,
    pub meta_details_streams: String,
    pub player: Option<String>,
    pub external_player: Option<ExternalPlayerLink>,
}

impl From<(&Video, &ResourceRequest, &Option<Url>, &Settings)> for VideoDeepLinks {
    fn from(
        (video, request, streaming_server_url, settings): (
            &Video,
            &ResourceRequest,
            &Option<Url>,
            &Settings,
        ),
    ) -> Self {
        let stream = video.stream();
        VideoDeepLinks {
            meta_details_videos: format!(
                "stremio:///detail/{}/{}",
                utf8_percent_encode(&request.path.r#type, URI_COMPONENT_ENCODE_SET),
                utf8_percent_encode(&request.path.id, URI_COMPONENT_ENCODE_SET),
            ),
            meta_details_streams: format!(
                "stremio:///detail/{}/{}/{}",
                utf8_percent_encode(&request.path.r#type, URI_COMPONENT_ENCODE_SET),
                utf8_percent_encode(&request.path.id, URI_COMPONENT_ENCODE_SET),
                utf8_percent_encode(&video.id, URI_COMPONENT_ENCODE_SET)
            ),
            player: stream
                .as_ref()
                .map(|stream| {
                    Ok::<_, anyhow::Error>(format!(
                        "stremio:///player/{}/{}/{}/{}/{}/{}",
                        utf8_percent_encode(&stream.encode()?, URI_COMPONENT_ENCODE_SET),
                        utf8_percent_encode(request.base.as_str(), URI_COMPONENT_ENCODE_SET),
                        utf8_percent_encode(request.base.as_str(), URI_COMPONENT_ENCODE_SET),
                        utf8_percent_encode(&request.path.r#type, URI_COMPONENT_ENCODE_SET),
                        utf8_percent_encode(&request.path.id, URI_COMPONENT_ENCODE_SET),
                        utf8_percent_encode(&video.id, URI_COMPONENT_ENCODE_SET)
                    ))
                })
                .transpose()
                .unwrap_or_else(|error| Some(ErrorLink::from(error).into())),
            external_player: stream.as_ref().map(|stream| {
                ExternalPlayerLink::from((stream.as_ref(), streaming_server_url.as_ref(), settings))
            }),
        }
    }
}

impl
    From<(
        &Video,
        &ResourceRequest,
        &ResourceRequest,
        &Option<Url>,
        &Settings,
    )> for VideoDeepLinks
{
    fn from(
        (video, stream_request, meta_request, streaming_server_url, settings): (
            &Video,
            &ResourceRequest,
            &ResourceRequest,
            &Option<Url>,
            &Settings,
        ),
    ) -> Self {
        let stream = video.stream();
        VideoDeepLinks {
            meta_details_videos: format!(
                "stremio:///detail/{}/{}",
                utf8_percent_encode(&meta_request.path.r#type, URI_COMPONENT_ENCODE_SET),
                utf8_percent_encode(&meta_request.path.id, URI_COMPONENT_ENCODE_SET),
            ),
            meta_details_streams: format!(
                "stremio:///detail/{}/{}/{}",
                utf8_percent_encode(&meta_request.path.r#type, URI_COMPONENT_ENCODE_SET),
                utf8_percent_encode(&meta_request.path.id, URI_COMPONENT_ENCODE_SET),
                utf8_percent_encode(&video.id, URI_COMPONENT_ENCODE_SET)
            ),
            player: stream
                .as_ref()
                .map(|stream| {
                    Ok::<_, anyhow::Error>(format!(
                        "stremio:///player/{}/{}/{}/{}/{}/{}",
                        utf8_percent_encode(&stream.encode()?, URI_COMPONENT_ENCODE_SET),
                        utf8_percent_encode(stream_request.base.as_str(), URI_COMPONENT_ENCODE_SET),
                        utf8_percent_encode(meta_request.base.as_str(), URI_COMPONENT_ENCODE_SET),
                        utf8_percent_encode(&meta_request.path.r#type, URI_COMPONENT_ENCODE_SET),
                        utf8_percent_encode(&meta_request.path.id, URI_COMPONENT_ENCODE_SET),
                        utf8_percent_encode(&video.id, URI_COMPONENT_ENCODE_SET)
                    ))
                })
                .transpose()
                .unwrap_or_else(|error| Some(ErrorLink::from(error).into())),
            external_player: stream.as_ref().map(|stream| {
                ExternalPlayerLink::from((stream.as_ref(), streaming_server_url.as_ref(), settings))
            }),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamDeepLinks {
    pub player: String,
    pub external_player: ExternalPlayerLink,
}

impl From<(&Stream, Option<&Url>, &Settings)> for StreamDeepLinks {
    /// Create a [`StreamDeepLinks`] using the [`Stream`],
    /// the server url (from [`StreamingServer::base_url`] which indicates a running or not server)
    /// and the user's [`Settings`] in order to use the [`Settings::player_type`] for generating a
    /// player-specific url.
    ///
    /// [`StreamingServer::base_url`]: crate::models::streaming_server::StreamingServer::base_url
    fn from((stream, streaming_server_url, settings): (&Stream, Option<&Url>, &Settings)) -> Self {
        StreamDeepLinks {
            player: stream
                .encode()
                .map(|stream| {
                    format!(
                        "stremio:///player/{}",
                        utf8_percent_encode(&stream, URI_COMPONENT_ENCODE_SET),
                    )
                })
                .unwrap_or_else(|error| ErrorLink::from(error).into()),
            external_player: ExternalPlayerLink::from((stream, streaming_server_url, settings)),
        }
    }
}
impl From<(&Stream<ConvertedStreamSource>, Option<&Url>, &Settings)> for StreamDeepLinks {
    /// Create a [`StreamDeepLinks`] using the [`Stream`],
    /// the server url (from [`StreamingServer::base_url`] which indicates a running or not server)
    /// and the user's [`Settings`] in order to use the [`Settings::player_type`] for generating a
    /// player-specific url.
    ///
    /// [`StreamingServer::base_url`]: crate::models::streaming_server::StreamingServer::base_url
    fn from(
        (stream, streaming_server_url, settings): (
            &Stream<ConvertedStreamSource>,
            Option<&Url>,
            &Settings,
        ),
    ) -> Self {
        StreamDeepLinks {
            player: stream
                .encode()
                .map(|stream| {
                    format!(
                        "stremio:///player/{}",
                        utf8_percent_encode(&stream, URI_COMPONENT_ENCODE_SET),
                    )
                })
                .unwrap_or_else(|error| ErrorLink::from(error).into()),
            external_player: ExternalPlayerLink::from((stream, streaming_server_url, settings)),
        }
    }
}

impl
    From<(
        &Stream,
        &ResourceRequest,
        &ResourceRequest,
        Option<&Url>,
        &Settings,
    )> for StreamDeepLinks
{
    /// Create a [`StreamDeepLinks`] using the [`Stream`], stream request, meta request,
    /// the server url (from [`StreamingServer::base_url`] which indicates a running or not server)
    /// and the user's [`Settings`] in order to use the [`Settings::player_type`] for generating a
    /// player-specific url.
    ///
    /// [`StreamingServer::base_url`]: crate::models::streaming_server::StreamingServer::base_url
    fn from(
        (stream, stream_request, meta_request, streaming_server_url, settings): (
            &Stream,
            &ResourceRequest,
            &ResourceRequest,
            Option<&Url>,
            &Settings,
        ),
    ) -> Self {
        StreamDeepLinks::from((
            stream,
            stream_request,
            meta_request,
            streaming_server_url,
            settings,
            None,
        ))
    }
}

impl
    From<(
        &Stream,
        &ResourceRequest,
        &ResourceRequest,
        Option<&Url>,
        &Settings,
        Option<&LibraryItem>,
    )> for StreamDeepLinks
{
    fn from(
        (stream, stream_request, meta_request, streaming_server_url, settings, library_item): (
            &Stream,
            &ResourceRequest,
            &ResourceRequest,
            Option<&Url>,
            &Settings,
            Option<&LibraryItem>,
        ),
    ) -> Self {
        StreamDeepLinks::from((
            stream,
            stream_request,
            meta_request,
            streaming_server_url,
            settings,
            library_item,
            None,
        ))
    }
}

impl
    From<(
        &Stream,
        &ResourceRequest,
        &ResourceRequest,
        Option<&Url>,
        &Settings,
        Option<&LibraryItem>,
        Option<&MetaItem>,
    )> for StreamDeepLinks
{
    /// The [`MetaItem`] is used to name streams without a filename when they are opened in Infuse.
    fn from(
        (
            stream,
            stream_request,
            meta_request,
            streaming_server_url,
            settings,
            library_item,
            meta_item,
        ): (
            &Stream,
            &ResourceRequest,
            &ResourceRequest,
            Option<&Url>,
            &Settings,
            Option<&LibraryItem>,
            Option<&MetaItem>,
        ),
    ) -> Self {
        let mut external_player =
            ExternalPlayerLink::from((stream, streaming_server_url, settings));
        if let Some(player_type @ ("infuse" | "nativeplayer")) = settings.player_type.as_deref() {
            if let Some(streaming) = external_player.streaming.as_deref() {
                let position = library_item
                    .filter(|item| item.state.video_id.as_ref() == Some(&stream_request.path.id))
                    .and_then(|item| item.state.time_offset.checked_div(1000))
                    .filter(|position| *position > 0);
                let callback_url = format!(
                    "stremio:///detail/{}/{}/{}",
                    utf8_percent_encode(&meta_request.path.r#type, URI_COMPONENT_ENCODE_SET),
                    utf8_percent_encode(&meta_request.path.id, URI_COMPONENT_ENCODE_SET),
                    utf8_percent_encode(&stream_request.path.id, URI_COMPONENT_ENCODE_SET)
                );
                let filename = stream
                    .behavior_hints
                    .filename
                    .as_deref()
                    .filter(|filename| !filename.trim().is_empty());
                let meta_filename = meta_item
                    .filter(|_| player_type == "infuse" && filename.is_none())
                    .and_then(|meta_item| infuse_filename(meta_item, &stream_request.path.id));
                external_player.open_player = Some(x_callback_open_player(
                    player_type,
                    streaming,
                    &callback_url,
                    &callback_url,
                    position,
                    filename.or(meta_filename.as_deref()),
                ));
            }
        }

        StreamDeepLinks {
            player: stream
                .encode()
                .map(|stream| {
                    format!(
                        "stremio:///player/{}/{}/{}/{}/{}/{}",
                        utf8_percent_encode(&stream, URI_COMPONENT_ENCODE_SET),
                        utf8_percent_encode(stream_request.base.as_str(), URI_COMPONENT_ENCODE_SET),
                        utf8_percent_encode(meta_request.base.as_str(), URI_COMPONENT_ENCODE_SET),
                        utf8_percent_encode(&meta_request.path.r#type, URI_COMPONENT_ENCODE_SET),
                        utf8_percent_encode(&meta_request.path.id, URI_COMPONENT_ENCODE_SET),
                        utf8_percent_encode(&stream_request.path.id, URI_COMPONENT_ENCODE_SET)
                    )
                })
                .unwrap_or_else(|error| ErrorLink::from(error).into()),
            external_player,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoverDeepLinks {
    pub discover: String,
}

impl From<&ResourceRequest> for DiscoverDeepLinks {
    fn from(request: &ResourceRequest) -> Self {
        DiscoverDeepLinks {
            discover: format!(
                "stremio:///discover/{}/{}/{}?{}",
                utf8_percent_encode(request.base.as_str(), URI_COMPONENT_ENCODE_SET),
                utf8_percent_encode(&request.path.r#type, URI_COMPONENT_ENCODE_SET),
                utf8_percent_encode(&request.path.id, URI_COMPONENT_ENCODE_SET),
                query_params_encode(
                    request
                        .path
                        .extra
                        .iter()
                        .map(|ExtraValue { name, value }| (name, value))
                )
            ),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddonsDeepLinks {
    pub addons: String,
}

impl From<&ResourceRequest> for AddonsDeepLinks {
    fn from(request: &ResourceRequest) -> Self {
        AddonsDeepLinks {
            addons: format!(
                "stremio:///addons/{}/{}/{}",
                utf8_percent_encode(&request.path.r#type, URI_COMPONENT_ENCODE_SET),
                utf8_percent_encode(request.base.as_str(), URI_COMPONENT_ENCODE_SET),
                utf8_percent_encode(&request.path.id, URI_COMPONENT_ENCODE_SET),
            ),
        }
    }
}

impl From<&InstalledAddonsRequest> for AddonsDeepLinks {
    fn from(request: &InstalledAddonsRequest) -> Self {
        AddonsDeepLinks {
            addons: request
                .r#type
                .as_ref()
                .map(|r#type| {
                    format!(
                        "stremio:///addons/{}",
                        utf8_percent_encode(r#type, URI_COMPONENT_ENCODE_SET)
                    )
                })
                .unwrap_or_else(|| "stremio:///addons".to_owned()),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryDeepLinks {
    pub library: String,
}

impl From<&String> for LibraryDeepLinks {
    fn from(root: &String) -> Self {
        LibraryDeepLinks {
            library: format!("stremio:///{root}"),
        }
    }
}

impl From<(&String, &LibraryRequest)> for LibraryDeepLinks {
    fn from((root, request): (&String, &LibraryRequest)) -> Self {
        LibraryDeepLinks {
            library: match &request.r#type {
                Some(r#type) => format!(
                    "stremio:///{}/{}?{}",
                    root,
                    utf8_percent_encode(r#type, URI_COMPONENT_ENCODE_SET),
                    query_params_encode(&[(
                        "sort",
                        serde_json::to_value(&request.sort)
                            .unwrap()
                            .as_str()
                            .unwrap()
                    )]),
                ),
                _ => format!(
                    "stremio:///{}?{}",
                    root,
                    query_params_encode(&[(
                        "sort",
                        serde_json::to_value(&request.sort)
                            .unwrap()
                            .as_str()
                            .unwrap()
                    )]),
                ),
            },
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarDeepLinks {
    pub calendar: String,
}

impl From<&YearMonthDate> for CalendarDeepLinks {
    fn from(date: &YearMonthDate) -> Self {
        Self {
            calendar: format!("stremio:///calendar/{}/{}", date.year, date.month),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarItemDeepLinks {
    pub meta_details_streams: String,
}

impl From<(&MetaItem, &Video)> for CalendarItemDeepLinks {
    fn from((meta_item, video): (&MetaItem, &Video)) -> Self {
        CalendarItemDeepLinks {
            meta_details_streams: format!(
                "stremio:///detail/{}/{}/{}",
                utf8_percent_encode(&meta_item.preview.r#type, URI_COMPONENT_ENCODE_SET),
                utf8_percent_encode(&meta_item.preview.id, URI_COMPONENT_ENCODE_SET),
                utf8_percent_encode(&video.id, URI_COMPONENT_ENCODE_SET)
            ),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveTvGuideDeepLinks {
    pub live_tv_guide: String,
}

impl From<&NaiveDate> for LiveTvGuideDeepLinks {
    fn from(date: &NaiveDate) -> Self {
        Self {
            live_tv_guide: format!("stremio:///discover?epg_date={}", date.format("%Y-%m-%d")),
        }
    }
}

impl From<(&ResourceRequest, &NaiveDate)> for LiveTvGuideDeepLinks {
    fn from((request, date): (&ResourceRequest, &NaiveDate)) -> Self {
        let mut request = request.clone();
        request
            .path
            .extra
            .retain(|extra| !matches!(extra.name.as_str(), "date" | "skip" | "epg_date"));
        request.path.extra.push(ExtraValue {
            name: "epg_date".to_owned(),
            value: date.format("%Y-%m-%d").to_string(),
        });
        Self {
            live_tv_guide: DiscoverDeepLinks::from(&request).discover,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHistoryItemDeepLinks {
    pub search: String,
}

impl From<&String> for SearchHistoryItemDeepLinks {
    fn from(query: &String) -> Self {
        SearchHistoryItemDeepLinks {
            search: format!(
                "stremio:///search?query={}",
                utf8_percent_encode(query, URI_COMPONENT_ENCODE_SET),
            ),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalSearchItemDeepLinks {
    pub search: String,
}

impl From<&String> for LocalSearchItemDeepLinks {
    fn from(query: &String) -> Self {
        LocalSearchItemDeepLinks {
            search: format!(
                "stremio:///search?query={}",
                utf8_percent_encode(query, URI_COMPONENT_ENCODE_SET),
            ),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadDeepLinks {
    pub player: Option<String>,
}

impl From<Option<&Stream>> for DownloadDeepLinks {
    fn from(stream: Option<&Stream>) -> Self {
        DownloadDeepLinks {
            player: stream.map(|stream| {
                stream
                    .encode()
                    .map(|stream| {
                        format!(
                            "stremio:///player/{}",
                            utf8_percent_encode(&stream, URI_COMPONENT_ENCODE_SET),
                        )
                    })
                    .unwrap_or_else(|error| ErrorLink::from(error).into())
            }),
        }
    }
}
