#[cfg(feature = "wasm")]
use {
    gloo_utils::format::JsValueSerdeExt, stremio_core::models::ctx::Ctx, url::Url,
    wasm_bindgen::JsValue,
};

pub use model::*;

mod model {
    use chrono::{DateTime, Utc};
    use itertools::Itertools;
    use serde::Serialize;
    use url::Url;

    use stremio_core::{
        deep_links::{MetaItemDeepLinks, StreamDeepLinks},
        models::{
            ctx::Ctx,
            downloads::{DownloadsItem, DownloadsTitle},
        },
        types::{
            downloads::{DownloadAssetStatus, DownloadStatus},
            profile::UserId,
            resource::{MetaItemPreview, Stream, StreamSource},
        },
    };

    use crate::model::deep_links_ext::DeepLinksExt;

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Downloads<'a> {
        pub titles: Vec<Title<'a>>,
        pub loaded: bool,
        pub failed: bool,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Title<'a> {
        pub meta: Option<&'a MetaItemPreview>,
        pub owner_profile_id: Option<&'a UserId>,
        pub images: Images,
        pub size: u64,
        pub items: Vec<Item<'a>>,
        pub deep_links: Option<MetaItemDeepLinks>,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Images {
        pub poster: Option<Url>,
        pub background: Option<Url>,
        pub logo: Option<Url>,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Video<'a> {
        pub id: &'a str,
        pub title: &'a str,
        pub released: Option<&'a DateTime<Utc>>,
        pub season: Option<u32>,
        pub episode: Option<u32>,
        pub thumbnail: Option<Url>,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Item<'a> {
        pub id: &'a str,
        pub video_id: Option<&'a str>,
        pub video: Option<Video<'a>>,
        pub status: DownloadStatus,
        pub progress: f64,
        pub total: u64,
        pub downloaded: u64,
        pub speed: u64,
        pub error: Option<&'a str>,
        pub file_name: Option<&'a str>,
        pub local_file: Option<LocalFile<'a>>,
        pub file_deep_links: Option<StreamDeepLinks>,
        pub created_at: Option<&'a DateTime<Utc>>,
        pub subtitles_languages: Vec<&'a str>,
        pub watched: bool,
        pub playback_progress: f64,
        pub playback_time_left: u64,
        pub deep_links: Option<StreamDeepLinks>,
    }

    impl<'a> Downloads<'a> {
        pub fn new(
            downloads: &'a stremio_core::models::downloads::Downloads,
            ctx: &'a Ctx,
            streaming_server_url: Option<&Url>,
        ) -> Self {
            Self {
                titles: downloads
                    .titles
                    .iter()
                    .map(|title| Title::new(title, ctx, streaming_server_url))
                    .collect(),
                loaded: downloads.loaded,
                failed: downloads.failed,
            }
        }
    }

    impl<'a> Title<'a> {
        fn new(
            title: &'a DownloadsTitle,
            ctx: &'a Ctx,
            streaming_server_url: Option<&Url>,
        ) -> Self {
            let image = |key: &str, remote: Option<&Url>| {
                title
                    .items
                    .iter()
                    .find_map(|item| ctx.downloads.asset_url(&item.download, key))
                    .or_else(|| remote.cloned())
            };
            let package = title
                .items
                .iter()
                .max_by_key(|item| item.download.created_at)
                .and_then(|item| item.download.package.as_ref());
            let meta = package.map(|package| &package.meta);
            Self {
                meta,
                owner_profile_id: title.owner_profile_id.as_ref(),
                images: Images {
                    poster: image("poster", meta.and_then(|meta| meta.poster.as_ref())),
                    background: image("background", meta.and_then(|meta| meta.background.as_ref())),
                    logo: image("logo", meta.and_then(|meta| meta.logo.as_ref())),
                },
                size: title.size,
                items: title
                    .items
                    .iter()
                    .map(|item| Item::new(item, ctx, streaming_server_url))
                    .collect(),
                deep_links: package.map(|package| {
                    MetaItemDeepLinks::from((&package.meta, &package.meta_request))
                        .into_web_deep_links()
                }),
            }
        }
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct LocalFile<'a> {
        pub relative: &'a str,
        pub file_url: Url,
        pub playback_url: Url,
    }

    impl<'a> Item<'a> {
        fn new(item: &'a DownloadsItem, ctx: &'a Ctx, streaming_server_url: Option<&Url>) -> Self {
            let download = &item.download;
            let package = download.package.as_ref();
            let stream = ctx.downloads.local_stream(download);
            let local_file = download.local_file.as_ref().and_then(|file| {
                let location = ctx.downloads.location.as_ref()?;
                Some(LocalFile {
                    relative: &file.relative,
                    file_url: file.file_url(location)?,
                    playback_url: file.playback_url(location)?,
                })
            });
            let links = |stream: &Stream| {
                match package {
                    Some(package) => StreamDeepLinks::from((
                        stream,
                        &package.stream_request,
                        &package.meta_request,
                        streaming_server_url,
                        &ctx.profile.settings,
                    )),
                    None => {
                        StreamDeepLinks::from((stream, streaming_server_url, &ctx.profile.settings))
                    }
                }
                .into_web_deep_links()
            };
            Self {
                id: &download.id,
                video_id: download.video_id(),
                video: package
                    .and_then(|package| package.video.as_ref())
                    .map(|video| Video {
                        id: &video.id,
                        title: &video.title,
                        released: video.released.as_ref(),
                        season: video.series_info.as_ref().map(|info| info.season),
                        episode: video.series_info.as_ref().map(|info| info.episode),
                        thumbnail: ctx.downloads.asset_url(download, "thumbnail").or_else(|| {
                            video
                                .thumbnail
                                .as_deref()
                                .and_then(|thumbnail| Url::parse(thumbnail).ok())
                        }),
                    }),
                status: download.status,
                progress: download.progress,
                total: download.total,
                downloaded: download.downloaded,
                speed: download.speed,
                error: download.error.as_deref(),
                file_name: download.file_name.as_deref(),
                file_deep_links: stream
                    .as_ref()
                    .zip(local_file.as_ref())
                    .map(|(stream, file)| {
                        links(&Stream {
                            source: StreamSource::Url {
                                url: file.file_url.clone(),
                            },
                            ..stream.clone()
                        })
                    }),
                local_file,
                created_at: download.created_at.as_ref(),
                subtitles_languages: download
                    .assets
                    .iter()
                    .filter(|asset| {
                        asset.key.starts_with("subtitles-")
                            && asset.status == DownloadAssetStatus::Finished
                    })
                    .filter_map(|asset| asset.lang.as_deref())
                    .unique()
                    .collect(),
                watched: item.watched,
                playback_progress: item.playback_progress,
                playback_time_left: item.playback_time_left,
                deep_links: stream.as_ref().map(links),
            }
        }
    }
}

#[cfg(feature = "wasm")]
pub fn serialize_downloads(
    downloads: &stremio_core::models::downloads::Downloads,
    ctx: &Ctx,
    streaming_server_url: Option<&Url>,
) -> JsValue {
    <JsValue as JsValueSerdeExt>::from_serde(&model::Downloads::new(
        downloads,
        ctx,
        streaming_server_url,
    ))
    .expect("JsValue from model::Downloads")
}
