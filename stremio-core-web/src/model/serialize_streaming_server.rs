use crate::model::deep_links_ext::DeepLinksExt;
use gloo_utils::format::JsValueSerdeExt;
use model::DownloadInfoWithDeepLinks;
use serde::Serialize;
use stremio_core::deep_links::{DownloadDeepLinks, MetaItemDeepLinks};
use stremio_core::models::common::Loadable;
use stremio_core::models::streaming_server::{PlaybackDevice, Selected, StreamingServer};
use stremio_core::runtime::EnvError;
use stremio_core::types::addon::ResourcePath;
use stremio_core::types::resource::Stream;
use stremio_core::types::streaming_server::{DeviceInfo, NetworkInfo, Settings, Statistics};
use url::Url;
use wasm_bindgen::JsValue;

mod model {
    use stremio_core::{
        deep_links::DownloadDeepLinks,
        types::{streaming_server::DownloadInfo, torrent::InfoHash},
    };

    use super::*;
    type TorrentLoadable<'a> = Loadable<(&'a ResourcePath, MetaItemDeepLinks), &'a EnvError>;

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct DownloadInfoWithDeepLinks {
        #[serde(flatten)]
        pub download_info: DownloadInfo,
        pub deep_links: DownloadDeepLinks,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct StreamingServer<'a> {
        pub selected: &'a Selected,
        pub settings: &'a Loadable<Settings, EnvError>,
        pub base_url: &'a Option<Url>,
        pub remote_url: &'a Option<Url>,
        pub playback_devices: &'a Loadable<Vec<PlaybackDevice>, EnvError>,
        pub network_info: &'a Loadable<NetworkInfo, EnvError>,
        pub device_info: &'a Loadable<DeviceInfo, EnvError>,
        pub torrent: Option<(&'a InfoHash, TorrentLoadable<'a>)>,
        pub statistics: Option<&'a Loadable<Statistics, EnvError>>,
        pub downloads: Option<&'a Loadable<Vec<DownloadInfoWithDeepLinks>, EnvError>>,
    }
}

pub fn serialize_streaming_server(streaming_server: &StreamingServer) -> JsValue {
    let downloads_loadable_with_deep_links =
        streaming_server
            .downloads
            .as_ref()
            .map(|downloads_loadable| match downloads_loadable {
                Loadable::Ready(download_infos) => {
                    let streaming_server_url = match &streaming_server.base_url {
                        Some(url) => url.clone(),
                        None => {
                            return Loadable::Err(EnvError::Other(
                                "No streaming server base URL".into(),
                            ))
                        }
                    };
                    let download_infos_with_deep_links: Vec<DownloadInfoWithDeepLinks> =
                        download_infos
                            .iter()
                            .map(|download_info| {
                                let stream =
                                    Stream::from((download_info, streaming_server_url.clone()));
                                let deep_links =
                                    DownloadDeepLinks::from(&stream).into_web_deep_links();
                                DownloadInfoWithDeepLinks {
                                    download_info: download_info.clone(),
                                    deep_links,
                                }
                            })
                            .collect();
                    Loadable::Ready(download_infos_with_deep_links)
                }
                Loadable::Loading => Loadable::Loading,
                Loadable::Err(err) => Loadable::Err(err.clone()),
            });

    <JsValue as JsValueSerdeExt>::from_serde(&model::StreamingServer {
        selected: &streaming_server.selected,
        settings: &streaming_server.settings,
        base_url: &streaming_server.base_url,
        remote_url: &streaming_server.remote_url,
        playback_devices: &streaming_server.playback_devices,
        network_info: &streaming_server.network_info,
        device_info: &streaming_server.device_info,
        torrent: streaming_server
            .torrent
            .as_ref()
            .map(|(info_hash, loadable)| {
                let loadable = match loadable {
                    Loadable::Ready(resource_path) => Loadable::Ready((
                        resource_path,
                        MetaItemDeepLinks::from(resource_path).into_web_deep_links(),
                    )),
                    Loadable::Loading => Loadable::Loading,
                    Loadable::Err(error) => Loadable::Err(error),
                };
                (info_hash, loadable)
            }),
        statistics: streaming_server.statistics.as_ref(),
        downloads: downloads_loadable_with_deep_links.as_ref(),
    })
    .expect("JsValue from model::StreamingServer")
}
