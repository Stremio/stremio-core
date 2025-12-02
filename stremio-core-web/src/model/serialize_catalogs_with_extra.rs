use itertools::Itertools;
use serde::Serialize;
use stremio_core::{
    constants::{
        CALENDAR_VIDEOS_IDS_EXTRA_NAME, CATALOG_RESOURCE_NAME, LAST_VIDEOS_IDS_EXTRA_NAME,
        META_RESOURCE_NAME, SEARCH_EXTRA_NAME,
    },
    types::content_settings::ContentSettingsGroup,
};

#[cfg(feature = "wasm")]
use {gloo_utils::format::JsValueSerdeExt, wasm_bindgen::JsValue};

use crate::model::deep_links_ext::DeepLinksExt;

pub use stremio_core::{
    deep_links::{DiscoverDeepLinks, MetaItemDeepLinks, StreamDeepLinks},
    models::{catalogs_with_extra::Selected, common::Loadable, ctx::Ctx},
    types::resource::PosterShape,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestPreview<'a> {
    pub id: &'a str,
    pub name: &'a str,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DescriptorPreview<'a> {
    pub manifest: ManifestPreview<'a>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stream<'a> {
    #[serde(flatten)]
    pub stream: &'a stremio_core::types::resource::Stream,
    pub deep_links: StreamDeepLinks,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MetaItemPreview<'a> {
    #[serde(flatten)]
    pub meta_item: &'a stremio_core::types::resource::MetaItemPreview,
    pub poster_shape: &'a PosterShape,
    pub trailer_streams: Vec<Stream<'a>>,
    pub watched: bool,
    pub in_library: bool,
    pub deep_links: MetaItemDeepLinks,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceLoadable<'a> {
    pub id: String,
    pub name: String,
    pub r#type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub addon: DescriptorPreview<'a>,
    pub content: Option<Loadable<Vec<MetaItemPreview<'a>>, String>>,
    pub deep_links: DiscoverDeepLinks,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogsWithExtra<'a> {
    pub selected: &'a Option<Selected>,
    pub catalogs: Vec<ResourceLoadable<'a>>,
}

impl<'a> CatalogsWithExtra<'a> {
    pub fn new(
        catalogs_with_extra: &'a stremio_core::models::catalogs_with_extra::CatalogsWithExtra,
        ctx: &'a Ctx,
        streaming_server: &stremio_core::models::streaming_server::StreamingServer,
    ) -> Self {
        let content_settings_group = catalogs_with_extra
            .selected
            .as_ref()
            .and_then(|selected| {
                selected
                    .extra
                    .iter()
                    .find(|extra_value| extra_value.name == SEARCH_EXTRA_NAME)
            })
            .map_or(ContentSettingsGroup::Board, |_| {
                ContentSettingsGroup::Search
            });

        Self {
            selected: &catalogs_with_extra.selected,
            catalogs: catalogs_with_extra
                .catalogs
                .iter()
                .filter_map(|catalog| catalog.first())
                .filter_map(|catalog| {
                    ctx.profile
                        .addons
                        .iter()
                        .find(|addon| addon.transport_url == catalog.request.base)
                        .and_then(|addon| {
                            addon
                                .manifest
                                .catalogs
                                .iter()
                                .find(|manifest_catalog| {
                                    manifest_catalog.id == catalog.request.path.id
                                        && manifest_catalog.r#type == catalog.request.path.r#type
                                })
                                .map(|manifest_catalog| (addon, manifest_catalog, catalog))
                        })
                })
                .filter(|(addon, manifest_catalog, ..)| {
                    let is_in_group = match content_settings_group {
                        ContentSettingsGroup::Board => {
                            let has_catalog_or_meta =
                                addon.manifest.resources.iter().any(|resource| {
                                    let name = resource.name();
                                    name == CATALOG_RESOURCE_NAME || name == META_RESOURCE_NAME
                                });

                            let supports_last_or_calendar =
                                manifest_catalog.extra.iter().any(|extra_prop| {
                                    extra_prop.name == LAST_VIDEOS_IDS_EXTRA_NAME
                                        || extra_prop.name == CALENDAR_VIDEOS_IDS_EXTRA_NAME
                                });

                            let requires_search = manifest_catalog.extra.iter().any(|extra_prop| {
                                extra_prop.name == SEARCH_EXTRA_NAME && extra_prop.is_required
                            });

                            has_catalog_or_meta && !supports_last_or_calendar && !requires_search
                        }
                        ContentSettingsGroup::Search => manifest_catalog
                            .extra
                            .iter()
                            .any(|extra_prop| extra_prop.name == SEARCH_EXTRA_NAME),
                        _ => true,
                    };

                    is_in_group
                        && !ctx.content_settings.catalog_hidden(
                            &content_settings_group,
                            addon.to_owned(),
                            manifest_catalog.to_owned(),
                        )
                })
                .sorted_by(|a, b| {
                    let a_position =
                        ctx.content_settings
                            .catalog_position(&content_settings_group, a.0, a.1);

                    let b_position =
                        ctx.content_settings
                            .catalog_position(&content_settings_group, b.0, b.1);

                    Ord::cmp(&a_position, &b_position)
                })
                .map(|(addon, manifest_catalog, catalog)| ResourceLoadable {
                    id: manifest_catalog.id.to_string(),
                    name: manifest_catalog
                        .name
                        .as_ref()
                        .unwrap_or(&addon.manifest.name)
                        .to_string(),
                    r#type: manifest_catalog.r#type.to_string(),
                    title: ctx.content_settings.catalog_title(
                        &ContentSettingsGroup::Board,
                        addon,
                        manifest_catalog,
                    ),
                    addon: DescriptorPreview {
                        manifest: ManifestPreview {
                            id: &addon.manifest.id,
                            name: &addon.manifest.name,
                        },
                    },
                    content: match &catalog.content {
                        Some(Loadable::Ready(meta_items)) => {
                            let poster_shape =
                                meta_items.first().map(|meta_item| &meta_item.poster_shape);
                            Some(Loadable::Ready(
                                meta_items
                                    .iter()
                                    .unique_by(|meta_item| &meta_item.id)
                                    .take(10)
                                    .map(|meta_item| MetaItemPreview {
                                        meta_item,
                                        poster_shape: poster_shape
                                            .unwrap_or(&meta_item.poster_shape),
                                        trailer_streams: meta_item
                                            .trailer_streams
                                            .iter()
                                            .take(1)
                                            .map(|stream| Stream {
                                                stream,
                                                deep_links: StreamDeepLinks::from((
                                                    stream,
                                                    streaming_server.base_url.as_ref(),
                                                    &ctx.profile.settings,
                                                ))
                                                .into_web_deep_links(),
                                            })
                                            .collect::<Vec<_>>(),
                                        watched: ctx
                                            .library
                                            .items
                                            .get(&meta_item.id)
                                            .map(|library_item| library_item.watched())
                                            .unwrap_or_default(),
                                        in_library: ctx
                                            .library
                                            .items
                                            .get(&meta_item.id)
                                            .map(|library_item| !library_item.removed)
                                            .unwrap_or_default(),
                                        deep_links: MetaItemDeepLinks::from((
                                            meta_item,
                                            &catalog.request,
                                        ))
                                        .into_web_deep_links(),
                                    })
                                    .collect::<Vec<_>>(),
                            ))
                        }
                        Some(Loadable::Loading) => Some(Loadable::Loading),
                        Some(Loadable::Err(error)) => Some(Loadable::Err(error.to_string())),
                        None => None,
                    },
                    deep_links: DiscoverDeepLinks::from(&catalog.request).into_web_deep_links(),
                })
                .collect::<Vec<_>>(),
        }
    }
}

#[cfg(feature = "wasm")]
impl super::SerializeModel<wasm_bindgen::JsValue> for CatalogsWithExtra<'_> {
    type Error = serde_json::Error;

    fn serialize_model(&self) -> Result<wasm_bindgen::JsValue, Self::Error> {
        wasm_bindgen::JsValue::try_from(self)
    }
}

#[cfg(feature = "wasm")]
impl<'a> TryFrom<&CatalogsWithExtra<'a>> for JsValue {
    type Error = serde_json::Error;

    fn try_from(catalogs: &CatalogsWithExtra<'a>) -> Result<Self, Self::Error> {
        <JsValue as JsValueSerdeExt>::from_serde(&catalogs)
    }
}
