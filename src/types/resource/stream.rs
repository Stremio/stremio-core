use core::fmt;
use std::{collections::HashMap, io::Write};

use tracing::trace;

use base64::Engine;
use flate2::write::ZlibDecoder;
use magnet_url::{Magnet, MagnetBuilder};
use percent_encoding::utf8_percent_encode;
use serde::{de::Error, Deserialize, Deserializer, Serialize};
use serde_with::{serde_as, DefaultOnError, DefaultOnNull, VecSkipError};
use url::{form_urlencoded, Url};

use stremio_serde_hex::{SerHex, Strict};

use crate::{
    constants::{BASE64, URI_COMPONENT_ENCODE_SET, YOUTUBE_ADDON_ID_PREFIX},
    runtime::EnvError,
    types::{
        resource::Subtitles,
        streaming_server::{
            join_path, join_path_with_query, ArchiveStreamBody, ArchiveStreamOptions, DownloadInfo,
            FtpStreamBody,
        },
        streams::{ConvertedStreamSource, StreamSourceTrait},
        torrent::InfoHash,
    },
};

/// # Examples
///
/// ```
/// use stremio_core::types::resource::{Stream, StreamSource, StreamBehaviorHints};
///
/// let expected_stream = Stream {
///     source: StreamSource::Url { url: "https://example.com/some-awesome-video-file.mp4".parse().unwrap()},
///     name: None,
///     description: None,
///     thumbnail: None,
///     badges: vec![],
///     subtitles: vec![],
///     behavior_hints: StreamBehaviorHints::default(),
/// };
///
/// let default_fields_json = serde_json::json!({
///     "url": "https://example.com/some-awesome-video-file.mp4",
/// });
/// let default_fields = serde_json::from_value::<Stream>(default_fields_json).unwrap();
///
/// assert_eq!(default_fields, expected_stream);
///
/// let null_fields_json = serde_json::json!({
///     "url": "https://example.com/some-awesome-video-file.mp4",
///     "name": null,
///     "description": null,
///     "thumbnail": null,
///     "subtitles": null,
///     "behaviorHints": null,
/// });
///
/// let null_fields = serde_json::from_value::<Stream>(null_fields_json).unwrap();
///
/// assert_eq!(null_fields, expected_stream);
/// ```
#[serde_as]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Stream<S: StreamSourceTrait = StreamSource> {
    // pub struct Stream {
    #[serde(flatten)]
    pub source: S,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, alias = "title", skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[serde_as(deserialize_as = "DefaultOnError<VecSkipError<_>>")]
    pub badges: Vec<StreamBadge>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[serde_as(as = "DefaultOnNull<VecSkipError<_>>")]
    pub subtitles: Vec<Subtitles>,
    #[serde(default, skip_serializing_if = "is_default_value")]
    #[serde_as(as = "DefaultOnNull")]
    pub behavior_hints: StreamBehaviorHints,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(untagged, deny_unknown_fields)]
pub enum StreamBadge {
    Image {
        image: Url,
        #[serde(skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    Icon {
        icon: Url,
        #[serde(skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    Label {
        label: String,
    },
}

const STORED_BLOCK_LEN: usize = 31_745;

impl<S> Stream<S>
where
    S: StreamSourceTrait + Serialize + Clone,
{
    pub fn encode(&self) -> Result<String, anyhow::Error> {
        let stream = if self.badges.is_empty() {
            serde_json::to_string(self)?
        } else {
            serde_json::to_string(&Self {
                badges: Vec::new(),
                ..self.clone()
            })?
        };
        let stream = stream.as_bytes();
        let mut zlib = vec![0x78, 0x01];
        let mut blocks = stream.chunks_exact(STORED_BLOCK_LEN);
        for block in blocks.by_ref() {
            push_stored_block(&mut zlib, block, false);
        }
        push_stored_block(&mut zlib, blocks.remainder(), true);
        let (a, b) = stream.iter().fold((1u32, 0u32), |(a, b), &byte| {
            let a = (a + u32::from(byte)) % 65_521;
            (a, (b + a) % 65_521)
        });
        zlib.extend_from_slice(&((b << 16) | a).to_be_bytes());
        Ok(BASE64.encode(zlib))
    }
}

fn push_stored_block(zlib: &mut Vec<u8>, block: &[u8], last: bool) {
    let len = block.len() as u16;
    zlib.push(last as u8);
    zlib.extend_from_slice(&len.to_le_bytes());
    zlib.extend_from_slice(&(!len).to_le_bytes());
    zlib.extend_from_slice(block);
}

impl<S> Stream<S>
where
    S: StreamSourceTrait + Serialize + serde::de::DeserializeOwned,
{
    pub fn decode(stream: &str) -> Result<Self, anyhow::Error> {
        let stream = BASE64.decode(stream)?;
        let mut writer = Vec::new();
        let mut decoder = ZlibDecoder::new(writer);
        decoder.write_all(&stream)?;
        writer = decoder.finish()?;
        let stream = String::from_utf8(writer)?;
        let stream = serde_json::from_str(&stream)?;
        Ok(stream)
    }
}

impl Stream {
    pub fn youtube(video_id: &str) -> Option<Self> {
        video_id
            .starts_with(YOUTUBE_ADDON_ID_PREFIX)
            // video id is in format: yt_id:YT_CHANNEL_ID:YT_VIDEO_ID
            .then(|| video_id.split(':').nth(2))
            .flatten()
            .map(|yt_id| Self {
                source: StreamSource::YouTube {
                    yt_id: yt_id.to_owned(),
                },
                name: None,
                description: None,
                thumbnail: None,
                badges: vec![],
                subtitles: vec![],
                behavior_hints: Default::default(),
            })
    }

    pub fn download_url(&self) -> Option<String> {
        match &self.source {
            StreamSource::Url { url } if url.scheme() == "magnet" => Magnet::new(url.as_str())
                .ok()
                .map(|magnet| magnet.to_string()),
            StreamSource::Url { url } => Some(url.to_string()),
            StreamSource::Rar { urls, .. }
            | StreamSource::Zip { urls, .. }
            | StreamSource::Zip7 { urls, .. }
            | StreamSource::Tgz { urls, .. }
            | StreamSource::Tar { urls, .. } => {
                urls.first().map(|archive_url| archive_url.url.to_string())
            }
            StreamSource::Nzb { url, urls, .. } => url
                .as_ref()
                .map(|u| u.to_string())
                .or_else(|| urls.first().map(|nzb_url| nzb_url.to_string())),
            StreamSource::Torrent {
                info_hash,
                announce,
                ..
            } => {
                let mut builder = MagnetBuilder::new()
                    .hash_type("btih")
                    .hash(&hex::encode(info_hash));

                if let Some(name) = &self.name {
                    builder = builder.display_name(name);
                }

                for tracker in announce.iter() {
                    let tracker = tracker
                        .strip_prefix("tracker:")
                        .map(ToString::to_string)
                        .unwrap_or_else(|| tracker.to_owned());
                    let tracker = tracker
                        .strip_prefix("dht:")
                        .map(ToString::to_string)
                        .unwrap_or_else(|| tracker.to_owned());
                    let tracker =
                        utf8_percent_encode(&tracker, URI_COMPONENT_ENCODE_SET).to_string();
                    builder = builder.add_tracker(&tracker);
                }

                let torrent_magnet = builder.build();
                Some(torrent_magnet.to_string())
            }
            StreamSource::YouTube { yt_id } => Some(format!(
                "https://youtube.com/watch?v={}",
                utf8_percent_encode(yt_id.as_str(), URI_COMPONENT_ENCODE_SET)
            )),
            StreamSource::External { external_url, .. } => {
                external_url.as_ref().map(|url| url.to_string())
            }
            StreamSource::PlayerFrame { player_frame_url } => Some(player_frame_url.to_string()),
            StreamSource::None => None,
        }
    }

    #[inline]
    pub fn is_source_match(&self, other_stream: &Stream) -> bool {
        self.source == other_stream.source
    }

    pub fn is_playback_match(&self, other: &Stream) -> bool {
        self.source == other.source
            && self.name == other.name
            && self.description == other.description
            && self.thumbnail == other.thumbnail
            && self.subtitles == other.subtitles
            && self.behavior_hints == other.behavior_hints
    }

    #[inline]
    pub fn is_binge_match(&self, other_stream: &Stream) -> bool {
        match (
            &self.behavior_hints.binge_group,
            &other_stream.behavior_hints.binge_group,
        ) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
    }

    pub fn to_converted(&self, converted: ConvertedStreamSource) -> Stream<ConvertedStreamSource> {
        Stream {
            source: converted,
            name: self.name.clone(),
            description: self.description.clone(),
            thumbnail: self.thumbnail.clone(),
            badges: self.badges.clone(),
            subtitles: self.subtitles.clone(),
            behavior_hints: self.behavior_hints.clone(),
        }
    }

    /// # Examples
    /// ```
    /// use stremio_core::types::resource::{Stream, StreamSource};
    ///
    /// assert_eq!("file.rar".to_string(), Stream::ftp_filename(&"ftp://example.com/file.rar".parse().unwrap()).unwrap());
    /// assert_eq!("0x00000000000000000000".to_string(), Stream::ftp_filename(&"ftp://example.com/0x00000000000000000000".parse().unwrap()).unwrap());
    /// ```
    pub fn ftp_filename(url: &Url) -> Result<String, EnvError> {
        url.path_segments()
            .and_then(|mut segments| segments.next_back())
            .map(|s| s.to_string())
            .ok_or(EnvError::Other(
                "Ftp(s) filepath is missing in the url".into(),
            ))
    }

    /// Converts an `ftp://` or `ftps://` url to a proxied streaming server url
    ///
    /// # Returns
    ///
    /// Err(EnvError::Other) - If streaming server is not available
    /// Err(EnvError::Other) - If filename cannot be extracted from the url, either `/file_name.ext`
    /// or `/0x0adf0120` string path with no extension are supported
    /// Ok(Url) - if stream is converted or left unchanged (non-ftp url)
    fn ftp_url_handler(streaming_server_url: Option<&Url>, url: Url) -> Result<Url, EnvError> {
        match (streaming_server_url, url.scheme()) {
            (Some(streaming_server_url), "ftp") | (Some(streaming_server_url), "ftps") => {
                let filename = Self::ftp_filename(&url)?;

                let mut stream_url = join_path(streaming_server_url, ["ftp"]).ok_or_else(|| {
                    EnvError::Other("Streaming server URL cannot be used as a base".into())
                })?;
                let base_path = stream_url.path().to_owned();
                stream_url.set_path(&format!("{base_path}/{filename}"));

                let payload = FtpStreamBody { ftp_url: url };

                let stream_data = serde_json::to_string(&payload)?;
                stream_url.query_pairs_mut().append_pair(
                    "lz",
                    &lz_str::compress_to_encoded_uri_component(&stream_data),
                );

                trace!(%stream_url, json_payload=?payload, "Ftp(s) Streaming Server Request");

                Ok(stream_url)
            }
            (None, "ftp") | (None, "ftps") => Err(EnvError::Other(
                "Can't play Ftp(s) because streaming server is not running".into(),
            )),
            _ => Ok(url),
        }
    }

    fn archive_urls_with_ftp_proxy(
        streaming_server_url: &Url,
        urls: &[ArchiveUrl],
    ) -> Result<Vec<ArchiveUrl>, EnvError> {
        urls.iter()
            .map(|archive_url| {
                Self::ftp_url_handler(Some(streaming_server_url), archive_url.url.clone()).map(
                    |url| ArchiveUrl {
                        url,
                        bytes: archive_url.bytes,
                    },
                )
            })
            .collect()
    }

    /// Updates a `StreamSource` if it's Rar, Zip, 7zip, Tar, Tgz and Nzb
    /// and creates a [`ConvertedStreamSource::Url`]
    pub fn convert(
        &self,
        streaming_server_url: Option<&Url>,
    ) -> Result<Stream<ConvertedStreamSource>, EnvError> {
        match (streaming_server_url, &self.source) {
            (
                Some(streaming_server_url),
                StreamSource::Rar {
                    urls,
                    file_idx,
                    file_must_include,
                },
            ) => {
                if urls.is_empty() {
                    return Err(EnvError::Other("No Rar URLs provided".into()));
                }

                let payload = ArchiveStreamBody {
                    urls: Self::archive_urls_with_ftp_proxy(streaming_server_url, urls)?,
                    options: ArchiveStreamOptions {
                        file_idx: *file_idx,
                        file_must_include: file_must_include.clone(),
                    },
                };

                let stream_data = serde_json::to_string(&payload)?;
                let lz = lz_str::compress_to_encoded_uri_component(&stream_data);
                let stream_url = join_path_with_query(
                    streaming_server_url,
                    ["rar", "create"],
                    [("lz", lz.as_str())],
                )
                .ok_or_else(|| {
                    EnvError::Other("Streaming server URL cannot be used as a base".into())
                })?;
                trace!(%stream_url, json_payload=?payload, "Rar Streaming Server Request");

                Ok(self.to_converted(ConvertedStreamSource::Url { url: stream_url }))
            }
            (
                Some(streaming_server_url),
                StreamSource::Zip {
                    urls,
                    file_idx,
                    file_must_include,
                },
            ) => {
                if urls.is_empty() {
                    return Err(EnvError::Other("No Zip URLs provided".into()));
                }

                let payload = ArchiveStreamBody {
                    urls: Self::archive_urls_with_ftp_proxy(streaming_server_url, urls)?,
                    options: ArchiveStreamOptions {
                        file_idx: *file_idx,
                        file_must_include: file_must_include.clone(),
                    },
                };

                let stream_data = serde_json::to_string(&payload)?;
                let lz = lz_str::compress_to_encoded_uri_component(&stream_data);
                let stream_url = join_path_with_query(
                    streaming_server_url,
                    ["zip", "create"],
                    [("lz", lz.as_str())],
                )
                .ok_or_else(|| {
                    EnvError::Other("Streaming server URL cannot be used as a base".into())
                })?;

                trace!(stream_url=%stream_url, json_payload=?payload, "Zip Streaming Server Request");

                Ok(self.to_converted(ConvertedStreamSource::Url { url: stream_url }))
            }
            (
                Some(streaming_server_url),
                StreamSource::Zip7 {
                    urls,
                    file_idx,
                    file_must_include,
                },
            ) => {
                if urls.is_empty() {
                    return Err(EnvError::Other("No 7zip URLs provided".into()));
                }

                let payload = ArchiveStreamBody {
                    urls: Self::archive_urls_with_ftp_proxy(streaming_server_url, urls)?,
                    options: ArchiveStreamOptions {
                        file_idx: *file_idx,
                        file_must_include: file_must_include.clone(),
                    },
                };

                let stream_data = serde_json::to_string(&payload)?;
                let lz = lz_str::compress_to_encoded_uri_component(&stream_data);
                let stream_url = join_path_with_query(
                    streaming_server_url,
                    ["7zip", "create"],
                    [("lz", lz.as_str())],
                )
                .ok_or_else(|| {
                    EnvError::Other("Streaming server URL cannot be used as a base".into())
                })?;
                trace!(%stream_url, json_payload=?payload, "7Zip Streaming Server Request");

                Ok(self.to_converted(ConvertedStreamSource::Url { url: stream_url }))
            }
            (
                Some(streaming_server_url),
                StreamSource::Tgz {
                    urls,
                    file_idx,
                    file_must_include,
                },
            ) => {
                if urls.is_empty() {
                    return Err(EnvError::Other("No tgz URLs provided".into()));
                }

                let payload = ArchiveStreamBody {
                    urls: Self::archive_urls_with_ftp_proxy(streaming_server_url, urls)?,
                    options: ArchiveStreamOptions {
                        file_idx: *file_idx,
                        file_must_include: file_must_include.clone(),
                    },
                };

                let stream_data = serde_json::to_string(&payload)?;
                let lz = lz_str::compress_to_encoded_uri_component(&stream_data);
                let stream_url = join_path_with_query(
                    streaming_server_url,
                    ["tgz", "create"],
                    [("lz", lz.as_str())],
                )
                .ok_or_else(|| {
                    EnvError::Other("Streaming server URL cannot be used as a base".into())
                })?;
                trace!(%stream_url, json_payload=?payload, "Tgz Streaming Server Request");

                Ok(self.to_converted(ConvertedStreamSource::Url { url: stream_url }))
            }
            (
                Some(streaming_server_url),
                StreamSource::Tar {
                    urls,
                    file_idx,
                    file_must_include,
                },
            ) => {
                if urls.is_empty() {
                    return Err(EnvError::Other("No tar URLs provided".into()));
                }

                let payload = ArchiveStreamBody {
                    urls: Self::archive_urls_with_ftp_proxy(streaming_server_url, urls)?,
                    options: ArchiveStreamOptions {
                        file_idx: *file_idx,
                        file_must_include: file_must_include.clone(),
                    },
                };

                let stream_data = serde_json::to_string(&payload)?;
                let lz = lz_str::compress_to_encoded_uri_component(&stream_data);
                let stream_url = join_path_with_query(
                    streaming_server_url,
                    ["tar", "create"],
                    [("lz", lz.as_str())],
                )
                .ok_or_else(|| {
                    EnvError::Other("Streaming server URL cannot be used as a base".into())
                })?;
                trace!(%stream_url, json_payload=?payload, "Tar Streaming Server Request");

                Ok(self.to_converted(ConvertedStreamSource::Url { url: stream_url }))
            }
            (Some(streaming_server_url), StreamSource::Nzb { url, urls, servers }) => {
                if servers.is_empty() {
                    return Err(EnvError::Other("No nzb server URLs provided".into()));
                }

                let servers = servers
                    .iter()
                    .map(|server_url| {
                        Self::ftp_url_handler(Some(streaming_server_url), server_url.clone())
                    })
                    .collect::<Result<Vec<_>, _>>()?;

                let payload = StreamSource::Nzb {
                    url: url
                        .as_ref()
                        .map(|url| Self::ftp_url_handler(Some(streaming_server_url), url.clone()))
                        .transpose()?,
                    urls: urls
                        .iter()
                        .map(|url| Self::ftp_url_handler(Some(streaming_server_url), url.clone()))
                        .collect::<Result<Vec<_>, _>>()?,
                    servers,
                };

                let stream_data = serde_json::to_string(&payload)?;
                let lz = lz_str::compress_to_encoded_uri_component(&stream_data);
                let stream_url = join_path_with_query(
                    streaming_server_url,
                    ["nzb", "create"],
                    [("lz", lz.as_str())],
                )
                .ok_or_else(|| {
                    EnvError::Other("Streaming server URL cannot be used as a base".into())
                })?;
                trace!(%stream_url, json_payload=?payload, "Nzb Streaming Server Request");

                Ok(self.to_converted(ConvertedStreamSource::Url { url: stream_url }))
            }
            (
                None,
                StreamSource::Rar { .. }
                | StreamSource::Zip { .. }
                | StreamSource::Zip7 { .. }
                | StreamSource::Tgz { .. }
                | StreamSource::Tar { .. }
                | StreamSource::Nzb { .. },
            ) => Err(EnvError::Other(
                "Can't play Rar/Zip/Zip7/Tar/Tgz/Nzb because the streaming server is not running"
                    .into(),
            )),
            // no further changes are needed for now
            // we still need to create torrents, etc. in stremio-video
            // as it's not part of the current scope
            // This keeps the `magnet:` urls working until we get the the streaming url
            (streaming_server_url, StreamSource::Url { url }) if url.scheme() != "magnet" => {
                let url = Self::ftp_url_handler(streaming_server_url, url.clone())?;

                // If proxy headers are set and streaming server is available, build the proxied streaming url from streaming server url
                // Otherwise return the url
                let url = match (&self.behavior_hints.proxy_headers, streaming_server_url) {
                    (
                        Some(StreamProxyHeaders { request, response }),
                        Some(streaming_server_url),
                    ) => {
                        let mut streaming_url = join_path(streaming_server_url, ["proxy"])
                            .ok_or_else(|| {
                                EnvError::Other(
                                    "Streaming server URL cannot be used as a base".into(),
                                )
                            })?;
                        let mut proxy_query = form_urlencoded::Serializer::new(String::new());
                        let origin = format!("{}://{}", url.scheme(), url.authority());
                        proxy_query.append_pair("d", origin.as_str());
                        proxy_query.extend_pairs(
                            request
                                .iter()
                                .map(|header| ("h", format!("{}:{}", header.0, header.1))),
                        );
                        proxy_query.extend_pairs(
                            response
                                .iter()
                                .map(|header| ("r", format!("{}:{}", header.0, header.1))),
                        );

                        let base_path = streaming_url.path().to_owned();
                        streaming_url.set_path(&format!(
                            "{base_path}/{query}/{url_path}",
                            query = proxy_query.finish(),
                            url_path = url.path().strip_prefix('/').unwrap_or(url.path()),
                        ));

                        streaming_url.set_query(url.query());
                        streaming_url
                    }
                    _ => url,
                };

                Ok(self.to_converted(ConvertedStreamSource::Url { url }))
            }
            // Magnet URL stream source handling
            // we keep the magnet url and return None for Steaming url later on
            (_streaming_server_url, StreamSource::Url { url: streaming_url }) => Ok(self
                .to_converted(ConvertedStreamSource::Url {
                    url: streaming_url.clone(),
                })),
            (Some(streaming_server_url), StreamSource::YouTube { yt_id }) => {
                let encoded_yt_id =
                    utf8_percent_encode(yt_id, URI_COMPONENT_ENCODE_SET).to_string();
                let url = join_path(streaming_server_url, ["yt", encoded_yt_id.as_str()])
                    .ok_or_else(|| {
                        EnvError::Other("Streaming server URL cannot be used as a base".into())
                    })?;
                Ok(self.to_converted(ConvertedStreamSource::YouTube {
                    url,
                    yt_id: yt_id.clone(),
                }))
            }
            (None, StreamSource::YouTube { .. }) => Err(EnvError::Other(
                "Can't play Youtube videos because streaming server is not running".into(),
            )),
            // Torrent stream source handling
            (
                Some(streaming_server_url),
                StreamSource::Torrent {
                    info_hash,
                    file_idx,
                    announce,
                    file_must_include,
                },
            ) => {
                let info_hash_hex = hex::encode(info_hash);
                let file_idx_segment =
                    file_idx.map_or_else(|| "-1".to_owned(), |idx| idx.to_string());
                let mut streaming_url = join_path(
                    streaming_server_url,
                    [info_hash_hex.as_str(), file_idx_segment.as_str()],
                )
                .ok_or_else(|| {
                    EnvError::Other("Streaming server URL cannot be used as a base".into())
                })?;
                {
                    let mut query_params = streaming_url.query_pairs_mut();

                    if !announce.is_empty() {
                        query_params
                            .extend_pairs(announce.iter().map(|tracker| ("tr", tracker.as_str())));
                    }

                    if !file_must_include.is_empty() {
                        query_params.extend_pairs(
                            file_must_include
                                .iter()
                                .map(|file_must_include| ("f", file_must_include.as_str())),
                        );
                    }
                }

                Ok(self.to_converted(ConvertedStreamSource::Torrent {
                    // this needs to change once conversion of torrents is also moved to core
                    url: streaming_url,
                    info_hash: InfoHash::new(*info_hash),
                    file_idx: *file_idx,
                    announce: announce.clone(),
                    file_must_include: file_must_include.clone(),
                }))
            }
            (None, StreamSource::Torrent { .. }) => Err(EnvError::Other(
                "Can't play Torrents because streaming server is not running".into(),
            )),
            (_, StreamSource::PlayerFrame { player_frame_url }) => {
                Ok(self.to_converted(ConvertedStreamSource::PlayerFrame {
                    player_frame_url: player_frame_url.clone(),
                }))
            }
            (
                _,
                StreamSource::External {
                    external_url,
                    android_tv_url,
                    tizen_url,
                    webos_url,
                },
            ) => Ok(self.to_converted(ConvertedStreamSource::External {
                external_url: external_url.clone(),
                android_tv_url: android_tv_url.clone(),
                tizen_url: tizen_url.clone(),
                webos_url: webos_url.clone(),
            })),
            (_, StreamSource::None) => {
                Err(EnvError::Other("Cannot convert StreamSource::None".into()))
            }
        }
    }

    pub fn downloaded_stream_url(&self, streaming_server_base_url: &Url) -> Option<Url> {
        match &self.source {
            StreamSource::Url { url } => {
                let mut joined = join_path(streaming_server_base_url, std::iter::empty::<&str>())?;
                let base_path = joined.path().trim_end_matches('/');
                let relative_path = url.path().trim_start_matches('/');
                let path = if relative_path.is_empty() {
                    if base_path.is_empty() {
                        "/".to_owned()
                    } else {
                        base_path.to_owned()
                    }
                } else {
                    format!("{base_path}/{relative_path}")
                };
                joined.set_path(&path);
                joined.set_query(url.query());
                Some(joined)
            }
            _ => None,
        }
    }
}

impl Default for Stream {
    fn default() -> Self {
        Stream {
            source: StreamSource::None,
            name: None,
            description: None,
            thumbnail: None,
            badges: vec![],
            subtitles: vec![],
            behavior_hints: StreamBehaviorHints::default(),
        }
    }
}

impl From<(&DownloadInfo, &Url, &str)> for Stream {
    fn from((download_info, base_url, ipc_key): (&DownloadInfo, &Url, &str)) -> Self {
        let url = join_path_with_query(
            base_url,
            [ipc_key, "downloader", "stream"],
            [("id", download_info.id.as_str()), ("external", "1")],
        )
        .expect("Failed to construct URL");

        let source = StreamSource::Url { url };

        let subtitles: Vec<Subtitles> = download_info
            .subtitles
            .iter()
            .map(|external_sub| Subtitles {
                id: external_sub.id.clone(),
                lang: external_sub.lang.clone(),
                url: external_sub.url.clone(),
                label: Some(external_sub.label.clone()),
                release_label: None,
                sub_group: None,
                sub_group_offset: None,
                fonts: vec![],
            })
            .collect();

        Stream {
            source,
            name: download_info.file_name.clone(),
            subtitles,
            ..Default::default()
        }
    }
}

///
/// # Examples
///
/// Stream source Url
///
/// [`StreamSource::Rar`] with `rarUrls` field:
///
/// ```
/// use stremio_core::types::resource::{ArchiveUrl, StreamSource};
///
/// let streams_json = serde_json::json!([
/// {
///     "rarUrls": [["https://example-source.com/file.rar", 10000], ["https://example-source2.com/file2.rar", null ]],
///     // ...Stream
/// },
/// {
///     "rarUrls": [["https://example-source3.com/file.rar"], ["https://example-source4.com/file2.rar"]],
///     "fileIdx": 1,
///     "fileMustInclude": ["includeFile1"],
///     // ...Stream
/// },
/// {
///     "rarUrls": [["https://example-source5.com/file.rar"], ["https://example-source6.com/file2.rar"]],
///     "fileMustInclude": ["includeFile2"],
///     // ...Stream
/// },
/// {
///     "rarUrls": [["https://example-source7.com/file.rar"], ["https://example-source8.com/file2.rar"]],
///     "fileIdx": 2,
///     // ...Stream
/// }
/// ]);
///
/// let expected = vec![
///     StreamSource::Rar {
///         urls: vec![ArchiveUrl { url: "https://example-source.com/file.rar".parse().unwrap(), bytes: Some(10_000) }, ArchiveUrl {url: "https://example-source2.com/file2.rar".parse().unwrap(), bytes: None }],
///         file_idx: None,
///         file_must_include: vec![],
///     },
///     StreamSource::Rar {
///         urls: vec![ArchiveUrl { url: "https://example-source3.com/file.rar".parse().unwrap(), bytes: None }, ArchiveUrl {url: "https://example-source4.com/file2.rar".parse().unwrap(), bytes: None }],
///         file_idx: Some(1),
///         file_must_include: vec!["includeFile1".into()]
///     },
///     StreamSource::Rar {
///         urls: vec![ArchiveUrl { url: "https://example-source5.com/file.rar".parse().unwrap(), bytes: None }, ArchiveUrl {url: "https://example-source6.com/file2.rar".parse().unwrap(), bytes: None }],
///         file_idx: None,
///         file_must_include: vec!["includeFile2".into()]
///     },
///     StreamSource::Rar {
///         urls: vec![
///             ArchiveUrl { url: "https://example-source7.com/file.rar".parse().unwrap(), bytes: None }, ArchiveUrl {url: "https://example-source8.com/file2.rar".parse().unwrap(), bytes: None }
///         ],
///         file_idx: Some(2),
///         file_must_include: vec![],
///     },
/// ];
///
/// let streams: Vec<StreamSource> = serde_json::from_value(streams_json).expect("Deserialize all StreamSources");
///
/// pretty_assertions::assert_eq!(streams, expected);
/// ```
///
/// [`StreamSource::Zip`] with `zipUrls` field:
///
/// ```
/// use stremio_core::types::resource::{ArchiveUrl, StreamSource};
///
/// let streams_json = serde_json::json!([
/// {
///     "zipUrls": [["https://example-source.com/file.rar", 20000], ["https://example-source2.com/file2.rar"]],
///     // ...Stream
/// },
/// {
///     "zipUrls": [["https://example-source3.com/file.rar"], ["https://example-source4.com/file2.rar"]],
///     "fileIdx": 1,
///     "fileMustInclude": ["includeFile1"],
///     // ...Stream
/// },
/// {
///     "zipUrls": [["https://example-source5.com/file.rar"], ["https://example-source6.com/file2.rar"]],
///     "fileMustInclude": ["includeFile2"],
///     // ...Stream
/// },
/// {
///     "zipUrls": [["https://example-source7.com/file.rar"], ["https://example-source8.com/file2.rar"]],
///     "fileIdx": 2,
///     // ...Stream
/// }
/// ]);
///
/// let expected = vec![
///     StreamSource::Zip {
///         urls: vec![ArchiveUrl {url: "https://example-source.com/file.rar".parse().unwrap(), bytes: Some(20_000) }, ArchiveUrl {url: "https://example-source2.com/file2.rar".parse().unwrap(), bytes: None}],
///         file_idx: None,
///         file_must_include: vec![],
///     },
///     StreamSource::Zip {
///         urls: vec![ArchiveUrl {url: "https://example-source3.com/file.rar".parse().unwrap(), bytes: None}, ArchiveUrl {url: "https://example-source4.com/file2.rar".parse().unwrap(), bytes: None}],
///         file_idx: Some(1),
///         file_must_include: vec!["includeFile1".into()],
///     },
///     StreamSource::Zip {
///         urls: vec![ArchiveUrl {url: "https://example-source5.com/file.rar".parse().unwrap(), bytes: None}, ArchiveUrl {url: "https://example-source6.com/file2.rar".parse().unwrap(), bytes: None}],
///         file_idx: None,
///         file_must_include: vec!["includeFile2".into()],
///     },
///     StreamSource::Zip {
///         urls: vec![ArchiveUrl {url: "https://example-source7.com/file.rar".parse().unwrap(), bytes: None}, ArchiveUrl {url: "https://example-source8.com/file2.rar".parse().unwrap(), bytes: None}],
///         file_idx: Some(2),
///         file_must_include: vec![],
///     },
/// ];
///
/// let streams: Vec<StreamSource> = serde_json::from_value(streams_json).expect("Deserialize all StreamSources");
///
/// pretty_assertions::assert_eq!(streams, expected);
/// ```
#[serde_as]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[cfg_attr(test, derive(derivative::Derivative))]
#[cfg_attr(test, derivative(Default))]
#[serde(untagged, expecting = "Valid StreamSource")]
pub enum StreamSource {
    Url {
        url: Url,
    },
    #[cfg_attr(test, derivative(Default))]
    #[serde(rename_all = "camelCase")]
    YouTube {
        yt_id: String,
    },
    /// Rar archive source
    #[serde(rename_all = "camelCase")]
    Rar {
        #[serde(rename = "rarUrls")]
        urls: Vec<ArchiveUrl>,
        #[serde(default)]
        file_idx: Option<u16>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[serde_as(deserialize_as = "DefaultOnNull")]
        file_must_include: Vec<String>,
    },
    /// Zip archive source
    #[serde(rename_all = "camelCase")]
    Zip {
        #[serde(rename = "zipUrls")]
        urls: Vec<ArchiveUrl>,
        #[serde(default)]
        file_idx: Option<u16>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[serde_as(deserialize_as = "DefaultOnNull")]
        file_must_include: Vec<String>,
    },
    /// 7zip archive source
    #[serde(rename_all = "camelCase")]
    Zip7 {
        #[serde(rename = "7zipUrls")]
        urls: Vec<ArchiveUrl>,
        #[serde(default)]
        file_idx: Option<u16>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[serde_as(deserialize_as = "DefaultOnNull")]
        file_must_include: Vec<String>,
    },
    /// Tgz archive source
    #[serde(rename_all = "camelCase")]
    Tgz {
        #[serde(rename = "tgzUrls")]
        urls: Vec<ArchiveUrl>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file_idx: Option<u16>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[serde_as(deserialize_as = "DefaultOnNull")]
        file_must_include: Vec<String>,
    },
    /// Tar archive source
    #[serde(rename_all = "camelCase")]
    Tar {
        #[serde(rename = "tarUrls")]
        urls: Vec<ArchiveUrl>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file_idx: Option<u16>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[serde_as(deserialize_as = "DefaultOnNull")]
        file_must_include: Vec<String>,
    },
    /// Nzb sourced
    #[serde(rename_all = "camelCase")]
    Nzb {
        #[serde(rename = "nzbUrl")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<Url>,
        #[serde(rename = "nzbUrls")]
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[serde_as(deserialize_as = "DefaultOnNull")]
        urls: Vec<Url>,
        servers: Vec<Url>,
    },
    #[serde(rename_all = "camelCase")]
    Torrent {
        #[serde(with = "SerHex::<Strict>")]
        info_hash: [u8; 20],
        #[serde(default)]
        file_idx: Option<u16>,
        #[serde_as(deserialize_as = "DefaultOnNull")]
        #[serde(default, alias = "sources")]
        announce: Vec<String>,
        #[serde_as(deserialize_as = "DefaultOnNull")]
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        file_must_include: Vec<String>,
    },
    #[serde(rename_all = "camelCase")]
    PlayerFrame {
        player_frame_url: Url,
    },
    #[serde(
        rename_all = "camelCase",
        deserialize_with = "deserialize_stream_source_external"
    )]
    External {
        #[serde(skip_serializing_if = "Option::is_none")]
        external_url: Option<Url>,
        #[serde(skip_serializing_if = "Option::is_none")]
        android_tv_url: Option<Url>,
        #[serde(skip_serializing_if = "Option::is_none")]
        tizen_url: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        webos_url: Option<String>,
    },
    None,
}

/// ```
/// use stremio_core::types::resource::ArchiveUrl;
///
/// let expected = serde_json::json!([
///     ["http://example.com/file0.rar"],
///     ["http://example.com/file1.rar", 123]
/// ]);
/// let archive_urls = vec![ArchiveUrl { url: "http://example.com/file0.rar".parse().unwrap(), bytes: None }, ArchiveUrl { url: "http://example.com/file1.rar".parse().unwrap(), bytes: Some(123) }];
///
/// let ser_stream_source = serde_json::to_value(&archive_urls).expect("Should serialize");
/// assert_eq!(ser_stream_source, expected);
/// println!("{:?}", ser_stream_source);
/// let stream_source = serde_json::from_value::<Vec<ArchiveUrl>>(expected).expect("Should deserialize");
/// assert_eq!(archive_urls, stream_source);
/// ```
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(from = "ArchiveUrlShort", into = "ArchiveUrlShort")]
pub struct ArchiveUrl {
    pub url: Url,
    /// File size (if known) in Bytes
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
}

impl fmt::Debug for ArchiveUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ArchiveUrl")
            .field("url", &self.url.as_str())
            .field("bytes", &self.bytes)
            .finish()
    }
}

impl From<ArchiveUrlShort> for ArchiveUrl {
    fn from(value: ArchiveUrlShort) -> Self {
        Self {
            url: value.0,
            bytes: value.1,
        }
    }
}
impl From<ArchiveUrl> for ArchiveUrlShort {
    fn from(value: ArchiveUrl) -> Self {
        Self(value.url, value.bytes)
    }
}

// TODO:
/// ```
/// use stremio_core::types::resource::ArchiveUrlShort;
///
/// let stream_source = serde_json::from_value::<Vec<ArchiveUrlShort>>(serde_json::json!([
///     ["https://example.com"],
///     ["https://example.com", 123]
/// ]))
/// .expect("Should deserialize");
/// ```
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ArchiveUrlShort(
    Url,
    #[serde(default, skip_serializing_if = "Option::is_none")] Option<u64>,
);

impl fmt::Debug for ArchiveUrlShort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ArchiveUrl")
            .field("url", &self.0.as_str())
            .field("bytes", &self.1)
            .finish()
    }
}

type ExternalStreamSource = (Option<Url>, Option<Url>, Option<String>, Option<String>);

pub(crate) fn deserialize_stream_source_external<'de, D>(
    deserializer: D,
) -> Result<ExternalStreamSource, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Helper {
        external_url: Option<Url>,
        android_tv_url: Option<Url>,
        tizen_url: Option<String>,
        webos_url: Option<String>,
    }
    let source = Helper::deserialize(deserializer)?;
    if source.external_url.is_none()
        && source.android_tv_url.is_none()
        && source.tizen_url.is_none()
        && source.webos_url.is_none()
    {
        return Err(D::Error::custom("Invalid StreamSource::External"));
    };
    Ok((
        source.external_url,
        source.android_tv_url,
        source.tizen_url,
        source.webos_url,
    ))
}

#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct StreamProxyHeaders {
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub request: HashMap<String, String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub response: HashMap<String, String>,
}

/// See <https://github.com/Stremio/stremio-addon-sdk/blob/master/docs/api/responses/stream.md#additional-properties-to-provide-information--behaviour-flags> for documentation
#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct StreamBehaviorHints {
    #[serde(default, skip_serializing_if = "is_default_value")]
    pub not_web_ready: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binge_group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub country_whitelist: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy_headers: Option<StreamProxyHeaders>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_size: Option<u64>,
    #[serde(flatten)]
    pub other: HashMap<String, serde_json::Value>,
}

fn is_default_value<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

#[derive(Clone, derivative::Derivative, Serialize, PartialEq, Eq)]
pub struct StreamUrls {
    #[serde(default)]
    pub magnet_url: Option<Url>,
    #[serde(default)]
    pub download_url: Option<Url>,
    #[serde(default)]
    pub streaming_url: Option<Url>,
    #[serde(default)]
    pub m3u_data_uri: Option<String>,
    /// The Stream for which the Urls were generated
    /// This is very important to have since the stream can change in a model
    /// and allows us it check if the Urls are generated for the same Stream.
    pub stream: Stream<ConvertedStreamSource>,
}

impl fmt::Debug for StreamUrls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamUrls")
            .field(
                "magnet_url",
                &self.magnet_url.as_ref().map(ToString::to_string),
            )
            .field(
                "download_url",
                &self.download_url.as_ref().map(ToString::to_string),
            )
            .field(
                "streaming_url",
                &self.streaming_url.as_ref().map(ToString::to_string),
            )
            .field("m3u_data_uri", &self.m3u_data_uri)
            .field("stream", &self.stream)
            .finish()
    }
}

impl StreamUrls {
    /// For a stream with an already converted source we can directly use the URL
    pub fn new(
        converted: Stream<ConvertedStreamSource>,
        streaming_server_url: Option<&Url>,
    ) -> Self {
        let streaming_url = get_streaming_url(&converted);
        let download_url = get_download_url(&converted, streaming_server_url);
        let magnet_url = get_magnet_url(&converted);

        let m3u_data_uri = streaming_url.as_ref().map(|url| get_m3u_data_uri(url));

        Self {
            magnet_url,
            download_url,
            streaming_url,
            m3u_data_uri,
            stream: converted,
        }
    }
}

pub(crate) fn build_magnet_uri(
    info_hash: &[u8],
    announce: &[String],
    name: Option<&String>,
) -> String {
    let trackers = magnet_trackers(announce);

    let dn = if let Some(name) = name {
        format!(
            "dn={}&",
            utf8_percent_encode(name, URI_COMPONENT_ENCODE_SET)
        )
    } else {
        String::new()
    };

    format!(
        "magnet:?{dn}xt=urn:btih:{hash}{trackers}",
        hash = hex::encode(info_hash),
    )
}

fn magnet_trackers(announce: &[String]) -> String {
    announce
        .iter()
        .map(|tracker| {
            tracker
                .strip_prefix("tracker:")
                .unwrap_or(tracker)
                .strip_prefix("dht:")
                .unwrap_or(tracker)
        })
        .fold(String::new(), |mut trackers, tracker| {
            trackers.push_str("&tr=");
            trackers.extend(utf8_percent_encode(tracker, URI_COMPONENT_ENCODE_SET));
            trackers
        })
}

pub(crate) fn get_magnet_url(converted: &Stream<ConvertedStreamSource>) -> Option<Url> {
    match &converted.source {
        ConvertedStreamSource::Url { url } if url.scheme() == "magnet" => Magnet::new(url.as_str())
            .as_ref()
            .map(ToString::to_string)
            .ok()
            .and_then(|url_string| url_string.parse().ok()),
        //Current Stream::download_url gets the magnet link and returns it as a download_url
        ConvertedStreamSource::Torrent {
            info_hash,
            announce,
            ..
        } => {
            let dn = converted
                .name
                .as_ref()
                .map(|name| {
                    format!(
                        "&dn={}",
                        utf8_percent_encode(name, URI_COMPONENT_ENCODE_SET)
                    )
                })
                .unwrap_or_default();
            format!(
                "magnet:?xt=urn:btih:{hash}{dn}{trackers}",
                hash = hex::encode(info_hash.as_ref()),
                trackers = magnet_trackers(announce),
            )
            .parse()
            .ok()
        }
        _ => None,
    }
}

pub(crate) fn get_m3u_data_uri(streaming_url: &Url) -> String {
    format!(
        "data:application/octet-stream;charset=utf-8;base64,{}",
        BASE64.encode(format!("#EXTM3U\n#EXTINF:0\n{streaming_url}"))
    )
}

pub(crate) fn get_download_url(
    converted: &Stream<ConvertedStreamSource>,
    streaming_server_url: Option<&Url>,
) -> Option<Url> {
    match &converted.source {
        ConvertedStreamSource::Url { url } if url.scheme() == "magnet" => None,
        ConvertedStreamSource::Url { url } => Some(url.to_owned()),
        ConvertedStreamSource::Torrent { url, .. } => {
            // we just need to know that the server is running
            streaming_server_url.as_ref().map(|_| {
                let mut torrent_stream_url = url.clone();
                {
                    let mut query_pairs = torrent_stream_url.query_pairs_mut();
                    query_pairs
                        // clear any existing query parameters!
                        .clear()
                        .append_pair("external", "1")
                        .append_pair("download", "1");
                }
                torrent_stream_url
            })
        }
        // generate the Youtube video URL instead of providing the streaming url
        ConvertedStreamSource::YouTube { yt_id, .. } => Some(
            format!(
                "https://youtube.com/watch?v={}",
                utf8_percent_encode(yt_id.as_str(), URI_COMPONENT_ENCODE_SET)
            )
            .parse()
            .expect("Should always be a valid URL"),
        ),
        ConvertedStreamSource::External { external_url, .. } => external_url.as_ref().cloned(),
        ConvertedStreamSource::PlayerFrame { player_frame_url } => {
            Some(player_frame_url.to_owned())
        }
    }
}

/// generate url from source without conversion (no server running)
pub fn get_download_url_from_source(stream: &Stream) -> Option<Url> {
    match &stream.source {
        StreamSource::Url { url } => Some(url.clone()),
        StreamSource::Torrent {
            info_hash,
            announce,
            ..
        } => build_magnet_uri(info_hash, announce, stream.name.as_ref())
            .parse()
            .ok(),
        StreamSource::YouTube { yt_id } => format!(
            "https://youtube.com/watch?v={}",
            utf8_percent_encode(yt_id, URI_COMPONENT_ENCODE_SET)
        )
        .parse()
        .ok(),
        StreamSource::External { external_url, .. } => external_url.clone(),
        StreamSource::PlayerFrame { player_frame_url } => Some(player_frame_url.clone()),
        _ => None,
    }
}

pub(crate) fn get_streaming_url(converted: &Stream<ConvertedStreamSource>) -> Option<Url> {
    match &converted.source {
        ConvertedStreamSource::Url { url } if url.scheme() == "magnet" => None,
        ConvertedStreamSource::Url { url: streaming_url } => Some(streaming_url.to_owned()),
        ConvertedStreamSource::Torrent {
            url: streaming_url, ..
        } => Some(streaming_url.to_owned()),
        ConvertedStreamSource::YouTube {
            url: streaming_url, ..
        } => Some(streaming_url.clone()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{ArchiveUrl, Stream, StreamBehaviorHints, StreamProxyHeaders, StreamSource};
    use crate::runtime::EnvError;
    use std::collections::HashMap;
    use url::Url;

    fn stream(source: StreamSource) -> Stream {
        Stream {
            source,
            name: None,
            description: None,
            thumbnail: None,
            badges: vec![],
            subtitles: vec![],
            behavior_hints: StreamBehaviorHints::default(),
        }
    }

    fn archive_url() -> ArchiveUrl {
        ArchiveUrl {
            url: Url::parse("https://example.com/archive.zip").unwrap(),
            bytes: None,
        }
    }

    fn assert_convert_error(source_name: &str, source: StreamSource) {
        let streaming_server_url = Url::parse("data:text/plain,server").unwrap();
        let result = stream(source).convert(Some(&streaming_server_url));

        assert!(
            matches!(result, Err(EnvError::Other(_))),
            "{source_name} conversion should return EnvError::Other, got {result:?}"
        );
    }

    #[test]
    fn stream_convert_returns_error_for_invalid_archive_server_base() {
        assert_convert_error(
            "rar",
            StreamSource::Rar {
                urls: vec![archive_url()],
                file_idx: None,
                file_must_include: vec![],
            },
        );
        assert_convert_error(
            "zip",
            StreamSource::Zip {
                urls: vec![archive_url()],
                file_idx: None,
                file_must_include: vec![],
            },
        );
        assert_convert_error(
            "7zip",
            StreamSource::Zip7 {
                urls: vec![archive_url()],
                file_idx: None,
                file_must_include: vec![],
            },
        );
        assert_convert_error(
            "tgz",
            StreamSource::Tgz {
                urls: vec![archive_url()],
                file_idx: None,
                file_must_include: vec![],
            },
        );
        assert_convert_error(
            "tar",
            StreamSource::Tar {
                urls: vec![archive_url()],
                file_idx: None,
                file_must_include: vec![],
            },
        );
    }

    #[test]
    fn stream_convert_returns_error_for_invalid_nzb_ftp_proxy_base() {
        assert_convert_error(
            "nzb",
            StreamSource::Nzb {
                url: Some(Url::parse("ftp://example.com/file.nzb").unwrap()),
                urls: vec![Url::parse("ftp://example.com/backup.nzb").unwrap()],
                servers: vec![Url::parse("nntps://news.example.com").unwrap()],
            },
        );
    }

    #[test]
    fn stream_convert_returns_error_for_invalid_segment_server_base() {
        assert_convert_error(
            "youtube",
            StreamSource::YouTube {
                yt_id: "video_id".to_owned(),
            },
        );
        assert_convert_error(
            "torrent",
            StreamSource::Torrent {
                info_hash: [1; 20],
                file_idx: None,
                announce: vec![],
                file_must_include: vec![],
            },
        );
    }

    #[test]
    fn stream_convert_returns_error_for_invalid_proxy_server_base() {
        let streaming_server_url = Url::parse("data:text/plain,server").unwrap();
        let mut stream = stream(StreamSource::Url {
            url: Url::parse("https://example.com/video.mp4").unwrap(),
        });
        stream.behavior_hints.proxy_headers = Some(StreamProxyHeaders {
            request: HashMap::new(),
            response: HashMap::new(),
        });

        let result = stream.convert(Some(&streaming_server_url));

        assert!(
            matches!(result, Err(EnvError::Other(_))),
            "proxied URL conversion should return EnvError::Other, got {result:?}"
        );
    }

    #[test]
    fn test_lz_string_decompress() {
        let url = "http://127.0.0.1:11470/nzb/create?lz=N4IgdgXgRgqgTgGxALhACwC4YA4GdkD0BAJnAK5gDWApmLgmQOYB0AxgPYC2Bj1GkUAgEMAjAA4RAdlYBOSQFYx1GQBYAZqwDMa6cXmyha6spmbRalWM0A2KBOYCAZAEsAvFIAM16x8dxX8tZqHjLUrFBCUAZCmqyRYqxiPvIATB4qItRQ1EIgADQguNRwAG7FuCgA2uBgOPhEUACekpweYNjU1sgAQswpMABqAPpiAEoeUACk8gCiAI4AAmDUAO64zGRFyxhFpcVsXMgqKpoEKvk1dYQEAFZC5BHIMAAilCsDalBqC0WsZHDUByrdY5XCNZZrA6cI4nM4XMC1PDXCjYSQpTSSFQeESaE7IZ4qFZiGSTdEARRUAC1GAANMQAYVJ3Umkm6AA8ABSklTTGZiFIAWlJmmmzxuC2oZA2Wz42Dgzk4gI40OOp3OBQRVyIrDiKhS1E0gREevkeigyEmmgAggB5STEXnsSmW%2BnWGRWoRLYHMVbUShCBwIZCBNUgAC6AF8gA".parse::<url::Url>().unwrap();
        let lz_str = url
            .query_pairs()
            .find_map(|(key, value)| {
                if key == "lz" {
                    Some(value.to_string())
                } else {
                    None
                }
            })
            .unwrap();
        let decomp =
            lz_str::decompress_from_encoded_uri_component(&lz_str).expect("Should decompress");

        let decomp_string =
            String::from_utf16(&decomp).expect("Decompressed data is not valid UTF-16");

        println!(
            "Compressed string length: {}\nServer Url total Length: {}\n\t{decomp_string}",
            decomp_string.len(),
            url.as_str().len(),
        );
    }
}
