use std::collections::HashMap;

use url::Url;

use crate::types::{
    downloads::{Download, DownloadAssetStatus, DownloadLocation, DownloadStatus},
    profile::UID,
    resource::{MetaItem, Stream, StreamBehaviorHints, StreamSource, Subtitles},
    streams::StreamsItem,
};

#[derive(Default, Clone, PartialEq, Debug)]
pub struct DownloadsIndex {
    pub location: Option<DownloadLocation>,
    pub items: Vec<Download>,
    pub loaded: bool,
    pub failed: bool,
    pub meta_items: HashMap<String, MetaItem>,
    // Per-package sampling time for running transfers only, in milliseconds.
    pub(crate) progress_at: HashMap<String, i64>,
}

impl DownloadsIndex {
    pub fn visible<'a>(&'a self, uid: &'a UID) -> impl Iterator<Item = &'a Download> {
        self.items.iter().filter(move |download| {
            download.owner().is_none_or(|owner| {
                uid.as_ref()
                    .is_some_and(|uid| owner.profile_id == *uid || owner.account_id == *uid)
            })
        })
    }

    pub fn asset_url(&self, download: &Download, key: &str) -> Option<Url> {
        let file = download.finished_asset(key)?.local_file.as_ref()?;
        let location = self.location.as_ref()?;
        if cfg!(target_arch = "wasm32") {
            file.playback_url(location)
        } else {
            file.file_url(location)
        }
    }

    pub fn local_stream(&self, download: &Download) -> Option<Stream> {
        if download.status != DownloadStatus::Finished {
            return None;
        }
        let url = download
            .local_file
            .as_ref()?
            .playback_url(self.location.as_ref()?)?;
        let subtitles = download
            .assets
            .iter()
            .filter(|asset| {
                asset.key.starts_with("subtitles-") && asset.status == DownloadAssetStatus::Finished
            })
            .filter_map(|asset| {
                Some(Subtitles {
                    id: asset.id.clone()?,
                    lang: asset.lang.clone()?,
                    url: self.asset_url(download, &asset.key)?,
                    label: asset.label.clone(),
                    sub_group: None,
                    sub_group_offset: None,
                    fonts: vec![],
                })
            })
            .collect();
        let original = download.package.as_ref().map(|package| &package.stream);
        Some(Stream {
            source: StreamSource::Url { url },
            name: original.map_or_else(|| download.file_name.clone(), |stream| stream.name.clone()),
            description: original.and_then(|stream| stream.description.clone()),
            thumbnail: None,
            subtitles,
            behavior_hints: original
                .map(|stream| StreamBehaviorHints {
                    proxy_headers: None,
                    ..stream.behavior_hints.clone()
                })
                .unwrap_or_default(),
        })
    }

    pub fn meta_item(&self, meta_id: &str) -> Option<&MetaItem> {
        self.meta_items.get(meta_id)
    }

    pub fn streams_item(&self, uid: &UID, meta_id: &str, video_id: &str) -> Option<StreamsItem> {
        let download = self
            .visible(uid)
            .filter(|download| {
                download.status == DownloadStatus::Finished
                    && download.meta_id() == Some(meta_id)
                    && download.video_id() == Some(video_id)
            })
            .max_by_key(|download| {
                (
                    download
                        .owner()
                        .is_none_or(|owner| Some(&owner.profile_id) == uid.as_ref()),
                    download.created_at,
                )
            })?;
        let package = download.package.as_ref()?;
        Some(StreamsItem {
            stream: self.local_stream(download)?,
            r#type: package.meta_request.path.r#type.to_owned(),
            meta_id: meta_id.to_owned(),
            video_id: video_id.to_owned(),
            meta_transport_url: package.meta_request.base.to_owned(),
            stream_transport_url: package.stream_request.base.to_owned(),
            state: None,
            mtime: download.created_at.unwrap_or_default(),
        })
    }

    pub fn is_local_stream(&self, stream: &Stream) -> bool {
        let (Some(location), StreamSource::Url { url }) = (&self.location, &stream.source) else {
            return false;
        };
        self.items
            .iter()
            .filter_map(|item| item.local_file.as_ref())
            .any(|file| {
                let local = if url.scheme() == "file" {
                    file.file_url(location)
                } else {
                    file.playback_url(location)
                };
                local.is_some_and(|local| {
                    // Local playback links can outlive the server port used at launch.
                    local.scheme() == url.scheme()
                        && local.host() == url.host()
                        && local.path() == url.path()
                })
            })
    }
}
