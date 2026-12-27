use crate::model::deep_links_ext::DeepLinksExt;

use std::borrow::Cow;

use itertools::Itertools;
use serde::Serialize;
use url::Url;
#[cfg(feature = "wasm")]
use {gloo_utils::format::JsValueSerdeExt, stremio_core::runtime::Env, wasm_bindgen::JsValue};

use stremio_core::runtime::EnvError;
use stremio_core::{
    deep_links::{MetaItemDeepLinks, StreamDeepLinks, VideoDeepLinks},
    models::{
        common::{Loadable, ResourceError, ResourceLoadable},
        ctx::Ctx,
        meta_details::{MetaDetails, Selected as MetaDetailsSelected},
        streaming_server::StreamingServer,
    },
    types::{library::LibraryItem, rating::RatingInfo, resource::MetaItemPreview},
};

mod model {
    use super::*;
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct ManifestPreview<'a> {
        pub id: &'a String,
        pub name: &'a String,
        pub logo: &'a Option<Url>,
    }
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct DescriptorPreview<'a> {
        pub manifest: ManifestPreview<'a>,
        pub transport_url: &'a Url,
    }
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Stream<'a> {
        #[serde(flatten)]
        pub stream: &'a stremio_core::types::resource::Stream,
        /// Watch progress percentage
        pub progress: Option<f64>,
        pub deep_links: StreamDeepLinks,
        /// Whether or not this is a stream the user has already played
        /// Only 1 stream can be the last used one!
        ///
        /// Find out more about how we select it from the StreamsBucket in the core's model.
        pub last_used: Option<bool>,
    }
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Video<'a> {
        #[serde(flatten)]
        pub video: &'a stremio_core::types::resource::Video,
        pub upcoming: bool,
        pub watched: bool,
        // Watch progress percentage
        pub progress: Option<f64>,
        pub scheduled: bool,
        pub deep_links: VideoDeepLinks,
    }
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct MetaItem<'a> {
        #[serde(flatten)]
        pub preview: Cow<'a, stremio_core::types::resource::MetaItemPreview>,
        pub videos: Vec<Video<'a>>,
        pub trailer_streams: Vec<Stream<'a>>,
        pub in_library: bool,
        pub watched: bool,
        pub deep_links: MetaItemDeepLinks,
    }
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct ResourceLoadable<'a, T> {
        pub content: Loadable<T, &'a ResourceError>,
        pub addon: DescriptorPreview<'a>,
    }
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct MetaDetails<'a> {
        pub selected: &'a Option<MetaDetailsSelected>,
        pub meta_item: Option<ResourceLoadable<'a, MetaItem<'a>>>,
        pub library_item: &'a Option<LibraryItem>,
        pub streams: Vec<ResourceLoadable<'a, Vec<Stream<'a>>>>,
        pub title: Option<String>,
        pub rating_info: &'a Option<Loadable<RatingInfo, EnvError>>,
    }
}

// Web adds and removes the library item by the id of the meta item,
// so it has to be the id the item is saved under.
#[cfg(any(feature = "wasm", test))]
fn library_preview<'a>(
    preview: &'a MetaItemPreview,
    library_item: Option<&LibraryItem>,
) -> Cow<'a, MetaItemPreview> {
    match library_item {
        Some(library_item) if library_item.id != preview.id => Cow::Owned(MetaItemPreview {
            id: library_item.id.to_owned(),
            ..preview.to_owned()
        }),
        _ => Cow::Borrowed(preview),
    }
}

/// For MetaDetails:
///
/// 1. If at least 1 item is ready we show the first ready item's data
/// 2. If all loaded resources have returned an error we show the first item's error
/// 3. We show a loading state
#[cfg(feature = "wasm")]
pub fn serialize_meta_details<E: Env + 'static>(
    meta_details: &MetaDetails,
    ctx: &Ctx,
    streaming_server: &StreamingServer,
) -> JsValue {
    use stremio_core::types::content_settings::ContentSettingsGroup;

    let meta_item = meta_details
        .meta_items
        .iter()
        .find(|meta_item| matches!(&meta_item.content, Some(Loadable::Ready(_))))
        .or_else(|| {
            if meta_details
                .meta_items
                .iter()
                .all(|meta_item| matches!(&meta_item.content, Some(Loadable::Err(_))))
            {
                meta_details.meta_items.first()
            } else {
                meta_details
                    .meta_items
                    .iter()
                    .find(|meta_item| matches!(&meta_item.content, Some(Loadable::Loading)))
            }
        });

    let library_item = meta_item.and_then(|ResourceLoadable { request, content }| {
        let meta_item = content.as_ref()?.ready()?;
        ctx.library
            .item_by_meta(&request.path.id, Some(&meta_item.preview))
    });

    let streams = if meta_details.meta_streams.is_empty() {
        meta_details.streams.iter()
    } else {
        meta_details.meta_streams.iter()
    };
    let resume_streams = std::cell::OnceCell::new();
    <JsValue as JsValueSerdeExt>::from_serde(&model::MetaDetails {
        selected: &meta_details.selected,
        meta_item: meta_item
            .and_then(|meta_item| {
                ctx.profile
                    .addons
                    .iter()
                    .find(|addon| addon.transport_url == meta_item.request.base)
                    .map(|addon| (meta_item, addon))
            })
            .map(|(meta_item, addon)| model::ResourceLoadable {
                content: match &meta_item {
                    ResourceLoadable {
                        request,
                        content: Some(Loadable::Ready(meta_item)),
                    } => Loadable::Ready(model::MetaItem {
                        preview: library_preview(&meta_item.preview, library_item),
                        videos: meta_item
                            .videos
                            .iter()
                            .map(|video| model::Video {
                                video,
                                upcoming: meta_item.preview.behavior_hints.has_scheduled_videos
                                    && video.released > Some(E::now()),
                                watched: meta_details
                                    .watched
                                    .as_ref()
                                    .map(|watched| watched.get_video(&video.id))
                                    .unwrap_or_default(),
                                progress: library_item
                                    .filter(|library_item| {
                                        Some(&video.id) == library_item.state.video_id.as_ref()
                                    })
                                    .map(|library_item| library_item.progress()),
                                scheduled: meta_item.preview.behavior_hints.has_scheduled_videos,
                                deep_links: VideoDeepLinks::from((
                                    video,
                                    request,
                                    &streaming_server.base_url,
                                    &ctx.profile.settings,
                                ))
                                .into_web_deep_links(),
                            })
                            .collect::<Vec<_>>(),
                        trailer_streams: meta_item
                            .preview
                            .trailer_streams
                            .iter()
                            .map(|stream| model::Stream {
                                stream,
                                progress: None,
                                deep_links: StreamDeepLinks::from((
                                    stream,
                                    streaming_server.base_url.as_ref(),
                                    &ctx.profile.settings,
                                ))
                                .into_web_deep_links(),
                                last_used: None,
                            })
                            .collect::<Vec<_>>(),
                        in_library: library_item
                            .map(|library_item| !library_item.removed)
                            .unwrap_or_default(),
                        watched: library_item
                            .map(|library_item| library_item.watched())
                            .unwrap_or_default(),
                        deep_links: MetaItemDeepLinks::from((meta_item, request))
                            .into_web_deep_links(),
                    }),
                    ResourceLoadable {
                        content: Some(Loadable::Loading),
                        ..
                    }
                    | ResourceLoadable { content: None, .. } => Loadable::Loading,
                    ResourceLoadable {
                        content: Some(Loadable::Err(error)),
                        ..
                    } => Loadable::Err(error),
                },
                addon: model::DescriptorPreview {
                    transport_url: &addon.transport_url,
                    manifest: model::ManifestPreview {
                        id: &addon.manifest.id,
                        name: &addon.manifest.name,
                        logo: &addon.manifest.logo,
                    },
                },
            }),
        library_item: &meta_details.library_item,
        streams: streams
            .filter_map(|streams| {
                ctx.profile
                    .addons
                    .iter()
                    .find(|addon| addon.transport_url == streams.request.base)
                    .map(|addon| (streams, addon))
            })
            .filter(|(.., addon)| {
                !ctx.content_settings
                    .addon_hidden(&ContentSettingsGroup::Streams, addon.to_owned())
            })
            .sorted_by(|a, b| {
                let a_position = ctx
                    .content_settings
                    .addon_position(&ContentSettingsGroup::Streams, a.1);

                let b_position = ctx
                    .content_settings
                    .addon_position(&ContentSettingsGroup::Streams, b.1);

                Ord::cmp(&a_position, &b_position)
            })
            .map(|(streams, addon)| model::ResourceLoadable {
                content: match streams {
                    ResourceLoadable {
                        request,
                        content: Some(Loadable::Ready(streams)),
                    } => Loadable::Ready(
                        streams
                            .iter()
                            .map(|stream| model::Stream {
                                stream,
                                progress: meta_details.library_item.as_ref().and_then(
                                    |library_item| {
                                        let video_id = library_item.state.video_id.as_ref()?;
                                        let candidates = resume_streams.get_or_init(|| {
                                            ctx.streams
                                                .items
                                                .values()
                                                .filter(|item| &item.video_id == video_id)
                                                .map(|item| &item.stream)
                                                .collect::<Vec<_>>()
                                        });
                                        candidates
                                            .iter()
                                            .any(|candidate| candidate.is_playback_match(stream))
                                            .then(|| library_item.progress())
                                    },
                                ),
                                deep_links: meta_item
                                    .map_or_else(
                                        || {
                                            StreamDeepLinks::from((
                                                stream,
                                                streaming_server.base_url.as_ref(),
                                                &ctx.profile.settings,
                                            ))
                                        },
                                        |meta_item| {
                                            StreamDeepLinks::from((
                                                stream,
                                                request,
                                                &meta_item.request,
                                                streaming_server.base_url.as_ref(),
                                                &ctx.profile.settings,
                                                meta_details.library_item.as_ref(),
                                            ))
                                        },
                                    )
                                    .into_web_deep_links(),
                                last_used: meta_details.last_used_stream.as_ref().and_then(
                                    |resource| match resource.content.as_ref() {
                                        Some(Loadable::Ready(Some(suggested_stream))) => {
                                            Some(suggested_stream == stream)
                                        }
                                        Some(Loadable::Ready(None)) => Some(false),
                                        _ => None,
                                    },
                                ),
                            })
                            .collect::<Vec<_>>(),
                    ),
                    ResourceLoadable {
                        content: Some(Loadable::Loading),
                        ..
                    }
                    | ResourceLoadable { content: None, .. } => Loadable::Loading,
                    ResourceLoadable {
                        content: Some(Loadable::Err(error)),
                        ..
                    } => Loadable::Err(error),
                },
                addon: model::DescriptorPreview {
                    transport_url: &addon.transport_url,
                    manifest: model::ManifestPreview {
                        id: &addon.manifest.id,
                        name: &addon.manifest.name,
                        logo: &addon.manifest.logo,
                    },
                },
            })
            .collect::<Vec<_>>(),
        title: meta_item
            .as_ref()
            .and_then(|meta_item| match meta_item {
                ResourceLoadable {
                    content: Some(Loadable::Ready(meta_item)),
                    ..
                } => Some(meta_item),
                _ => None,
            })
            .map(|meta_item| {
                meta_details
                    .selected
                    .as_ref()
                    .and_then(|selected| selected.stream_path.as_ref())
                    .and_then(|stream_path| {
                        match meta_item
                            .videos
                            .iter()
                            .find(|video| video.id == stream_path.id)
                        {
                            Some(video)
                                if meta_item.preview.behavior_hints.default_video_id.is_none() =>
                            {
                                match &video.series_info {
                                    Some(series_info) => Some(format!(
                                        "{} - {} ({}x{})",
                                        &meta_item.preview.name,
                                        &video.title,
                                        &series_info.season,
                                        &series_info.episode
                                    )),
                                    _ => Some(format!(
                                        "{} - {}",
                                        &meta_item.preview.name, &video.title
                                    )),
                                }
                            }
                            _ => None,
                        }
                    })
                    .unwrap_or_else(|| meta_item.preview.name.to_owned())
            }),
        rating_info: &meta_details.rating_info,
    })
    .expect("JsValue from model::MetaDetails")
}

#[cfg(test)]
mod tests {
    use stremio_core::types::{library::LibraryItem, resource::MetaItemPreview};

    use super::library_preview;

    #[test]
    fn meta_item_uses_the_id_it_is_saved_under_in_the_library() {
        let preview: MetaItemPreview =
            serde_json::from_value(serde_json::json!({ "id": "tt1", "type": "series" })).unwrap();
        let library_item = |id: &str| -> LibraryItem {
            serde_json::from_value(serde_json::json!({
                "_id": id, "name": "Series", "type": "series", "removed": false, "temp": false,
                "_mtime": "2026-01-01T00:00:00Z",
                "state": {
                    "timeWatched": 0, "timeOffset": 0, "overallTimeWatched": 0, "timesWatched": 0,
                    "flaggedWatched": 0, "duration": 0
                }
            }))
            .unwrap()
        };

        assert_eq!(library_preview(&preview, None).id, "tt1");
        assert_eq!(
            library_preview(&preview, Some(&library_item("tt1"))).id,
            "tt1"
        );
        let saved_under_requested_id = library_preview(&preview, Some(&library_item("tmdb:1")));
        assert_eq!(saved_under_requested_id.id, "tmdb:1");
        assert_eq!(saved_under_requested_id.r#type, "series");
    }
}
