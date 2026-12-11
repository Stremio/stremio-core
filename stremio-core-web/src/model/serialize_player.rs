use std::borrow::Cow;

use semver::Version;
use serde::Serialize;
use url::Url;
#[cfg(feature = "wasm")]
use {gloo_utils::format::JsValueSerdeExt, wasm_bindgen::JsValue};

use stremio_core::deep_links::{StreamDeepLinks, VideoDeepLinks};
use stremio_core::models::common::{Loadable, ResourceError, ResourceLoadable};
use stremio_core::models::ctx::Ctx;
use stremio_core::models::player::Player;
use stremio_core::models::streaming_server::StreamingServer;
use stremio_core::types::{
    addon::{Descriptor, ResourcePath, ResourceRequest},
    streams::StreamItemState,
};

use crate::model::deep_links_ext::DeepLinksExt;

mod model {
    use std::borrow::Cow;

    use stremio_core::{
        runtime::EnvError,
        types::{
            resource::StreamSource,
            streams::{ConvertedStreamSource, StreamSourceTrait},
        },
    };

    use super::*;
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Stream<'a, S: StreamSourceTrait + Clone = StreamSource> {
        #[serde(flatten)]
        pub stream: Cow<'a, stremio_core::types::resource::Stream<S>>,
        pub deep_links: StreamDeepLinks,
    }
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct ManifestPreview<'a> {
        pub id: &'a String,
        pub name: &'a String,
        pub version: &'a Version,
        pub description: &'a Option<String>,
        pub logo: &'a Option<Url>,
        pub background: &'a Option<Url>,
        pub types: &'a Vec<String>,
    }
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct DescriptorPreview<'a> {
        pub manifest: ManifestPreview<'a>,
        pub transport_url: &'a Url,
    }
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Video<'a> {
        #[serde(flatten)]
        pub video: &'a stremio_core::types::resource::Video,
        pub upcoming: bool,
        pub watched: bool,
        pub progress: Option<f64>,
        pub scheduled: bool,
        pub deep_links: VideoDeepLinks,
    }
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct MetaItem<'a> {
        #[serde(flatten)]
        pub preview: &'a stremio_core::types::resource::MetaItemPreview,
        pub videos: Vec<Video<'a>>,
    }
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Subtitles<'a> {
        #[serde(flatten)]
        pub subtitles: &'a stremio_core::types::resource::Subtitles,
        #[serde(rename = "label", skip_serializing_if = "Option::is_none")]
        pub filename_label: Option<Cow<'a, str>>,
        // overrides the id of the subtitles in a format that avoids
        // conflicts with other subtitle ids
        pub id: String,
        pub addon_subtitle_id: &'a String,
        pub addon_transport_url: &'a Url,
        pub origin: &'a String,
    }

    impl<'a> Subtitles<'a> {
        pub fn new(
            subtitles: &'a stremio_core::types::resource::Subtitles,
            addon: &'a Descriptor,
        ) -> Self {
            Self {
                subtitles,
                filename_label: if subtitles.label.is_none() {
                    subtitles.filename()
                } else {
                    None
                },
                id: format!("{}_{}", addon.transport_url, subtitles.id),
                addon_subtitle_id: &subtitles.id,
                addon_transport_url: &addon.transport_url,
                origin: &addon.manifest.name,
            }
        }
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct SupporterSubtitlesAutoSync<'a> {
        pub request_id: u64,
        pub result: Loadable<
            &'a stremio_core::models::player::SupporterSubtitlesAutoSyncSummary,
            &'a stremio_core::models::ctx::CtxError,
        >,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct SupporterSubtitles<'a> {
        pub ready: bool,
        pub auto_sync: Option<SupporterSubtitlesAutoSync<'a>>,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct LibraryItemState<'a> {
        pub time_offset: &'a u64,
        #[serde(rename = "video_id")]
        pub video_id: &'a Option<String>,
    }
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct LibraryItem<'a> {
        #[serde(rename = "_id")]
        pub id: &'a String,
        pub state: LibraryItemState<'a>,
    }
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Selected<'a> {
        pub stream: Stream<'a>,
        pub stream_request: &'a Option<ResourceRequest>,
        pub meta_request: &'a Option<ResourceRequest>,
        pub subtitles_path: &'a Option<ResourcePath>,
    }
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Player<'a> {
        pub selected: Option<Selected<'a>>,
        pub stream: Option<Loadable<Stream<'a, ConvertedStreamSource>, &'a EnvError>>,
        pub meta_item: Option<Loadable<model::MetaItem<'a>, &'a ResourceError>>,
        pub subtitles: Vec<model::Subtitles<'a>>,
        pub next_video: Option<Video<'a>>,
        pub live: &'a Option<stremio_core::models::player::LiveChannel>,
        pub series_info: Option<&'a stremio_core::types::resource::SeriesInfo>,
        pub library_item: Option<LibraryItem<'a>>,
        pub stream_state: Option<&'a StreamItemState>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub intro_outro: Option<&'a stremio_core::types::player::IntroOutro>,
        pub supporter_subtitles: SupporterSubtitles<'a>,
        pub title: Option<String>,
        pub addon: Option<model::DescriptorPreview<'a>>,
    }
}

#[cfg(feature = "wasm")]
pub fn serialize_player<E: stremio_core::runtime::Env + 'static>(
    player: &Player,
    ctx: &Ctx,
    streaming_server: &StreamingServer,
) -> JsValue {
    let now = E::now();
    let selected_video_id = player
        .selected
        .as_ref()
        .and_then(|selected| selected.stream_request.as_ref())
        .map(|stream_request| &stream_request.path.id);
    <JsValue as JsValueSerdeExt>::from_serde(&model::Player {
        live: &player.live,
        selected: player.selected.as_ref().map(|selected| model::Selected {
            stream: model::Stream {
                stream: Cow::Borrowed(&selected.stream),
                deep_links: StreamDeepLinks::from((
                    &selected.stream,
                    streaming_server.base_url.as_ref(),
                    &ctx.profile.settings,
                ))
                .into_web_deep_links(),
            },
            stream_request: &selected.stream_request,
            meta_request: &selected.meta_request,
            subtitles_path: &selected.subtitles_path,
        }),
        stream: player.stream.as_ref().map(|stream| {
            stream.as_ref().map(|(_urls, stream)| {
                let mut url_stream = stream.clone();
                // make sure we clear any proxy_headers as they have already been applied by core
                // stremio-video can apply them a second time if they exist.
                url_stream.behavior_hints.proxy_headers = None;

                model::Stream {
                    stream: Cow::Owned(url_stream),
                    deep_links: StreamDeepLinks::from((
                        stream,
                        streaming_server.base_url.as_ref(),
                        &ctx.profile.settings,
                    ))
                    .into_web_deep_links(),
                }
            })
        }),
        meta_item: player
            .meta_item
            .as_ref()
            .map(|ResourceLoadable { request, content }| match &content {
                Some(Loadable::Loading) | None => Loadable::Loading,
                Some(Loadable::Err(error)) => Loadable::Err(error),
                Some(Loadable::Ready(meta_item)) => {
                    let has_scheduled_videos =
                        meta_item.preview.behavior_hints.has_scheduled_videos;
                    let library_item = ctx.library.items.get(&meta_item.preview.id);
                    Loadable::Ready(model::MetaItem {
                        preview: &meta_item.preview,
                        videos: meta_item
                            .videos
                            .iter()
                            .map(|video| model::Video {
                                video,
                                upcoming: has_scheduled_videos && video.released > Some(now),
                                watched: player
                                    .watched
                                    .as_ref()
                                    .map(|watched| watched.get_video(&video.id))
                                    .unwrap_or_default(),
                                progress: library_item
                                    .filter(|_| selected_video_id == Some(&video.id))
                                    .map(|library_item| library_item.progress()),
                                scheduled: has_scheduled_videos,
                                deep_links: VideoDeepLinks::from((
                                    video,
                                    request,
                                    &streaming_server.base_url,
                                    &ctx.profile.settings,
                                ))
                                .into_web_deep_links(),
                            })
                            .collect(),
                    })
                }
            }),
        subtitles: player
            .subtitles
            .iter()
            .filter_map(|subtitles| {
                ctx.profile
                    .addons
                    .iter()
                    .find(|addon| addon.transport_url == subtitles.request.base)
                    .map(|addon| (addon, subtitles))
            })
            .filter_map(|(addon, subtitles)| match subtitles {
                ResourceLoadable {
                    content: Some(Loadable::Ready(subtitles)),
                    ..
                } => Some((addon, subtitles)),
                _ => None,
            })
            .flat_map(|(addon, subtitles)| {
                subtitles
                    .iter()
                    // renames the subtitle id to avoid conflicts
                    .map(move |subtitles| model::Subtitles::new(subtitles, addon))
            })
            .collect(),
        next_video: player
            .selected
            .as_ref()
            .and_then(|selected| {
                selected
                    .meta_request
                    .as_ref()
                    .zip(selected.stream_request.as_ref())
            })
            .zip(player.next_video.as_ref())
            .map(|((meta_request, stream_request), video)| model::Video {
                video,
                upcoming: player
                    .meta_item
                    .as_ref()
                    .and_then(|meta_item| match meta_item {
                        ResourceLoadable {
                            content: Some(Loadable::Ready(meta_item)),
                            ..
                        } => Some(meta_item),
                        _ => None,
                    })
                    .map(|meta_item| {
                        meta_item.preview.behavior_hints.has_scheduled_videos
                            && video.released > Some(now)
                    })
                    .unwrap_or_default(),
                watched: player
                    .meta_item
                    .as_ref()
                    .and_then(|meta_item| match meta_item {
                        ResourceLoadable {
                            content: Some(Loadable::Ready(meta_item)),
                            ..
                        } => Some(meta_item),
                        _ => None,
                    })
                    .and_then(|meta_item| {
                        ctx.library
                            .items
                            .get(&meta_item.preview.id)
                            .map(|library_item| {
                                library_item
                                    .state
                                    .watched_bitfield(&meta_item.videos)
                                    .get_video(&video.id)
                            })
                    })
                    .unwrap_or_default(),
                // We do not have information about other videos in the LibraryItem
                // apart from the currently playing one.
                // We could eventually use e.g. StreamsBucket to get local streams
                // and match the next video with existing stream, however, we only use this next_video
                // for generating the Deep links
                // Will always be None!
                progress: None,
                scheduled: player
                    .meta_item
                    .as_ref()
                    .and_then(|meta_item| match meta_item {
                        ResourceLoadable {
                            content: Some(Loadable::Ready(meta_item)),
                            ..
                        } => Some(meta_item.preview.behavior_hints.has_scheduled_videos),
                        _ => None,
                    })
                    .unwrap_or_default(),
                deep_links: VideoDeepLinks::from((
                    video,
                    stream_request,
                    meta_request,
                    &streaming_server.base_url,
                    &ctx.profile.settings,
                ))
                .into_web_deep_links(),
            }),
        series_info: player.series_info.as_ref(),
        library_item: player
            .library_item
            .as_ref()
            .map(|library_item| model::LibraryItem {
                id: &library_item.id,
                state: model::LibraryItemState {
                    time_offset: &library_item.state.time_offset,
                    video_id: &library_item.state.video_id,
                },
            }),
        stream_state: player.stream_state.as_ref(),
        intro_outro: player.intro_outro.as_ref(),
        supporter_subtitles: model::SupporterSubtitles {
            ready: player.auto_sync_ready(&ctx.profile),
            auto_sync: player
                .supporter_subtitles
                .auto_sync
                .as_ref()
                .map(|auto_sync| model::SupporterSubtitlesAutoSync {
                    request_id: auto_sync.request_id,
                    result: auto_sync.result.as_ref(),
                }),
        },
        title: player.selected.as_ref().and_then(|selected| {
            player
                .meta_item
                .as_ref()
                .and_then(|meta_item| match meta_item {
                    ResourceLoadable {
                        content: Some(Loadable::Ready(meta_item)),
                        ..
                    } => Some(meta_item),
                    _ => None,
                })
                .zip(selected.stream_request.as_ref())
                .map(|(meta_item, stream_request)| {
                    if let Some(live) = &player.live {
                        return live
                            .current_program
                            .as_ref()
                            .map(|program| {
                                format!("{} - {}", meta_item.preview.name, program.title)
                            })
                            .unwrap_or_else(|| meta_item.preview.name.clone());
                    }
                    match meta_item
                        .videos
                        .iter()
                        .find(|video| video.id == stream_request.path.id)
                    {
                        Some(video)
                            if meta_item.preview.behavior_hints.default_video_id.is_none() =>
                        {
                            match &video.series_info {
                                Some(series_info) => format!(
                                    "{} - {} ({}x{})",
                                    &meta_item.preview.name,
                                    &video.title,
                                    &series_info.season,
                                    &series_info.episode
                                ),
                                _ => format!("{} - {}", &meta_item.preview.name, &video.title),
                            }
                        }
                        _ => meta_item.preview.name.to_owned(),
                    }
                })
                .or_else(|| selected.stream.name.to_owned())
        }),
        addon: player
            .selected
            .as_ref()
            .and_then(|selected| selected.stream_request.as_ref())
            .and_then(|stream_request| {
                ctx.profile
                    .addons
                    .iter()
                    .find(|addon| addon.transport_url == stream_request.base)
            })
            .map(|addon| model::DescriptorPreview {
                transport_url: &addon.transport_url,
                manifest: model::ManifestPreview {
                    id: &addon.manifest.id,
                    name: &addon.manifest.name,
                    version: &addon.manifest.version,
                    description: &addon.manifest.description,
                    logo: &addon.manifest.logo,
                    background: &addon.manifest.background,
                    types: &addon.manifest.types,
                },
            }),
    })
    .expect("JsValue from model::Player")
}

#[cfg(test)]
mod tests {
    use serde_json::{from_value, json, to_value};
    use stremio_core::types::{addon::Descriptor, resource::Subtitles};

    use super::model;

    #[test]
    fn web_subtitle_labels_fall_back_to_a_filename() {
        let addon: Descriptor = from_value(json!({
            "transportUrl": "https://addon.example/manifest.json",
            "manifest": {
                "id": "example.subtitles",
                "version": "1.0.0",
                "name": "Example Subtitles",
                "types": ["movie"],
                "resources": ["subtitles"],
            },
        }))
        .unwrap();
        let cases = [
            (
                "https://addon.example/subs/Movie%20WEB-DL.SRT?token=test",
                None,
                Some("Movie WEB-DL.SRT"),
            ),
            (
                "https://addon.example/subs/Movie%20WEB-DL.SRT",
                Some("Corrected timing"),
                Some("Corrected timing"),
            ),
            (
                "https://addon.example/download?filename=Movie.srt",
                None,
                None,
            ),
        ];
        for (url, label, expected_label) in cases {
            let subtitle: Subtitles = from_value(json!({
                "id": "subtitle-1", "lang": "eng", "url": url, "label": label,
            }))
            .unwrap();
            let value = to_value(model::Subtitles::new(&subtitle, &addon)).unwrap();
            assert_eq!(
                value.get("label").and_then(|label| label.as_str()),
                expected_label
            );
            assert_eq!(value["lang"], "eng");
            assert_eq!(
                value["id"],
                "https://addon.example/manifest.json_subtitle-1"
            );
            assert_eq!(
                value["addonTransportUrl"],
                "https://addon.example/manifest.json"
            );
            assert_eq!(value["addonSubtitleId"], "subtitle-1");
        }
    }
}
