use std::collections::HashMap;

use url::Url;

use crate::{
    models::common::Loadable,
    runtime::EnvError,
    types::{
        downloads::{Download, DownloadAssetStatus, DownloadStatus},
        profile::UID,
        resource::{MetaItem, Stream, StreamBehaviorHints, StreamSource, Subtitles},
        streaming_server::join_path_with_query,
        streams::StreamsItem,
    },
};

#[derive(Default, Clone, PartialEq, Debug)]
pub struct DownloadsIndex {
    pub ipc_key: Option<String>,
    pub items: Vec<Download>,
    pub loaded: bool,
    pub failed: bool,
    pub meta_items: HashMap<String, Loadable<MetaItem, EnvError>>,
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

    pub fn asset_url(&self, server_url: &Url, download: &Download, key: &str) -> Option<Url> {
        download.finished_asset(key)?;
        Some(downloader_url(
            server_url,
            self.ipc_key.as_ref()?,
            "asset",
            &[("id", &download.id), ("key", key)],
        ))
    }

    pub fn local_stream(&self, server_url: &Url, download: &Download) -> Option<Stream> {
        if download.status != DownloadStatus::Finished {
            return None;
        }
        let ipc_key = self.ipc_key.as_ref()?;
        let url = downloader_url(
            server_url,
            ipc_key,
            "stream",
            &[("id", &download.id), ("external", "1")],
        );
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
                    url: downloader_url(
                        server_url,
                        ipc_key,
                        "asset",
                        &[("id", &download.id), ("key", &asset.key)],
                    ),
                    label: asset.label.clone(),
                    release_label: None,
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
            badges: original
                .map(|stream| stream.badges.clone())
                .unwrap_or_default(),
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
        self.meta_items.get(meta_id).and_then(Loadable::ready)
    }

    pub fn streams_item(
        &self,
        server_url: &Url,
        uid: &UID,
        meta_id: &str,
        video_id: &str,
    ) -> Option<StreamsItem> {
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
            stream: self.local_stream(server_url, download)?,
            r#type: package.meta_request.path.r#type.to_owned(),
            meta_id: meta_id.to_owned(),
            video_id: video_id.to_owned(),
            meta_transport_url: package.meta_request.base.to_owned(),
            stream_transport_url: package.stream_request.base.to_owned(),
            state: None,
            mtime: download.created_at.unwrap_or_default(),
        })
    }

    pub fn is_local_stream(stream: &Stream) -> bool {
        matches!(
            &stream.source,
            StreamSource::Url { url } if url.path().ends_with("/downloader/stream")
        )
    }
}

pub fn downloader_url(server_url: &Url, ipc_key: &str, route: &str, query: &[(&str, &str)]) -> Url {
    join_path_with_query(
        server_url,
        [ipc_key, "downloader", route],
        query.iter().copied(),
    )
    .expect("url builder failed")
}
