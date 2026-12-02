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
        // overrides the id of the subtitles in a format that avoids
        // conflicts with other subtitle ids
        pub id: String,
        pub addon_subtitle_id: &'a String,
        pub addon_transport_url: &'a Url,
        pub origin: &'a String,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct SupporterSubtitlesAutoSync<'a> {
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
        subtitles: subtitles_model(&player.subtitles, &ctx.profile.addons),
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

fn subtitles_model<'a>(
    subtitles: &'a [ResourceLoadable<Vec<stremio_core::types::resource::Subtitles>>],
    addons: &'a [Descriptor],
) -> Vec<model::Subtitles<'a>> {
    subtitles
        .iter()
        .filter_map(|subtitles| {
            addons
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
            subtitles.iter().map(move |subtitles| model::Subtitles {
                subtitles,
                id: format!("{}_{}", addon.transport_url, subtitles.id),
                addon_subtitle_id: &subtitles.id,
                addon_transport_url: &addon.transport_url,
                origin: &addon.manifest.name,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use itertools::Itertools;
    use stremio_core::{
        models::common::{Loadable, ResourceLoadable},
        types::{
            addon::{Descriptor, ResourcePath, ResourceRequest},
            resource::Subtitles,
        },
    };
    use url::Url;

    use super::subtitles_model;

    #[test]
    fn subtitles_ids_do_not_depend_on_position() {
        let addon_a = Url::parse("https://a.example.com/manifest.json").unwrap();
        let addon_b = Url::parse("https://b.example.com/manifest.json").unwrap();
        let addons = [&addon_a, &addon_b].map(|transport_url| {
            serde_json::from_value::<Descriptor>(serde_json::json!({
                "manifest": {
                    "id": transport_url.host_str(),
                    "version": "1.0.0",
                    "name": "Subtitles",
                    "types": [],
                    "resources": []
                },
                "transportUrl": transport_url
            }))
            .unwrap()
        });
        let subtitles = |base: &Url, ids: &[&str]| ResourceLoadable {
            request: ResourceRequest::new(
                base.clone(),
                ResourcePath::without_extra("subtitles", "movie", "tt0000001"),
            ),
            content: Some(Loadable::Ready(
                ids.iter()
                    .map(|id| Subtitles {
                        id: id.to_string(),
                        lang: "eng".to_owned(),
                        url: base.join(&format!("{id}.srt")).unwrap(),
                        label: None,
                        sub_group: None,
                        sub_group_offset: None,
                        fonts: vec![],
                    })
                    .collect(),
            )),
        };
        let ids_by_url = |subtitles: &[ResourceLoadable<Vec<Subtitles>>]| {
            serde_json::to_value(subtitles_model(subtitles, &addons))
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .map(|subtitles| (subtitles["url"].to_string(), subtitles["id"].to_string()))
                .collect::<BTreeMap<_, _>>()
        };

        let first = ids_by_url(&[
            subtitles(&addon_a, &["1", "2"]),
            subtitles(&addon_b, &["1"]),
        ]);
        let reordered = ids_by_url(&[
            subtitles(&addon_a, &["2", "1"]),
            subtitles(&addon_b, &["1"]),
        ]);

        assert_eq!(first, reordered, "ids survive a reordered refetch");
        assert_eq!(
            first.values().unique().count(),
            3,
            "the same addon subtitle id from two addons stays distinct"
        );
    }
}
