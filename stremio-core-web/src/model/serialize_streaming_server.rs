#[cfg(feature = "wasm")]
use gloo_utils::format::JsValueSerdeExt;
use model::DownloadInfoWithDeepLinks;
use serde::Serialize;
use stremio_core::deep_links::{DownloadDeepLinks, MetaItemDeepLinks};
use stremio_core::models::common::Loadable;
use stremio_core::models::streaming_server::{CastingSession, PlaybackDevice, Selected};
use stremio_core::runtime::EnvError;
use stremio_core::types::addon::ResourcePath;
use stremio_core::types::resource::Stream;
use stremio_core::types::streaming_server::{
    DeviceInfo, NetworkInfo, Settings, SettingsOption, Statistics,
};
use url::Url;
#[cfg(feature = "wasm")]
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
    pub struct DownloadInfoWithDeepLinks<'a> {
        #[serde(flatten)]
        pub download_info: &'a DownloadInfo,
        pub deep_links: DownloadDeepLinks,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct StreamingServer<'a> {
        pub selected: &'a Selected,
        pub settings: &'a Loadable<Settings, EnvError>,
        pub settings_options: &'a Vec<SettingsOption>,
        pub cache_root_update: &'a Option<Loadable<String, EnvError>>,
        pub base_url: &'a Option<Url>,
        pub ipc_key: &'a Option<String>,
        pub remote_url: &'a Option<Url>,
        pub playback_devices: &'a Loadable<Vec<PlaybackDevice>, EnvError>,
        pub casting: &'a Option<CastingSession>,
        pub network_info: &'a Loadable<NetworkInfo, EnvError>,
        pub device_info: &'a Loadable<DeviceInfo, EnvError>,
        pub torrent: Option<(&'a InfoHash, TorrentLoadable<'a>)>,
        pub statistics: Option<&'a Loadable<Statistics, EnvError>>,
        pub downloads: Option<&'a Loadable<Vec<DownloadInfoWithDeepLinks<'a>>, EnvError>>,
    }
}
#[cfg(feature = "wasm")]
pub fn serialize_streaming_server(
    streaming_server: &stremio_core::models::streaming_server::StreamingServer,
) -> JsValue {
    use crate::model::deep_links_ext::DeepLinksExt;

    let downloads_loadable_with_deep_links =
        streaming_server
            .downloads
            .as_ref()
            .map(|downloads_loadable| match downloads_loadable {
                Loadable::Ready(downloads) => {
                    let downloads_with_deep_links: Vec<DownloadInfoWithDeepLinks> = downloads
                        .iter()
                        .map(|download_info| {
                            let stream = streaming_server.ipc_key.as_ref().map(|ipc_key| {
                                Stream::from((
                                    download_info,
                                    &streaming_server.selected.transport_url,
                                    ipc_key.as_str(),
                                ))
                            });
                            let deep_links =
                                DownloadDeepLinks::from(stream.as_ref()).into_web_deep_links();
                            DownloadInfoWithDeepLinks {
                                download_info,
                                deep_links,
                            }
                        })
                        .collect();
                    Loadable::Ready(downloads_with_deep_links)
                }
                Loadable::Loading => Loadable::Loading,
                Loadable::Err(err) => Loadable::Err(err.clone()),
            });

    <JsValue as JsValueSerdeExt>::from_serde(&model::StreamingServer {
        selected: &streaming_server.selected,
        settings: &streaming_server.settings,
        settings_options: &streaming_server.settings_options,
        ipc_key: &streaming_server.ipc_key,
        cache_root_update: &streaming_server.cache_root_update,
        base_url: &streaming_server.base_url,
        remote_url: &streaming_server.remote_url,
        playback_devices: &streaming_server.playback_devices,
        casting: &streaming_server.casting,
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
