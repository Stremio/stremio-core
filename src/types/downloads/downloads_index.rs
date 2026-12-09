use std::collections::HashMap;

use url::Url;

use crate::{
    models::common::Loadable,
    runtime::EnvError,
    types::{
        downloads::{Download, DownloadAssetStatus, DownloadStatus},
        resource::{MetaItem, Stream, StreamBehaviorHints, StreamSource, Subtitles},
    },
};

#[derive(Default, Clone, PartialEq, Debug)]
pub struct DownloadsIndex {
    pub ipc_key: Option<String>,
    pub items: Vec<Download>,
    pub failed: bool,
    pub meta_items: HashMap<String, Loadable<MetaItem, EnvError>>,
}

impl DownloadsIndex {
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
}

pub fn downloader_url(server_url: &Url, ipc_key: &str, route: &str, query: &[(&str, &str)]) -> Url {
    let mut url = server_url
        .join(&format!("/{ipc_key}/downloader/{route}"))
        .expect("url builder failed");
    if !query.is_empty() {
        url.query_pairs_mut().extend_pairs(query);
    }
    url
}
