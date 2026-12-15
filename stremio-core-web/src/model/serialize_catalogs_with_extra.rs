use std::collections::HashSet;

use serde::Serialize;
use stremio_core::{constants::SKIP_EXTRA_PROP, types::content_settings::ContentSettingsGroup};

#[cfg(feature = "wasm")]
use {gloo_utils::format::JsValueSerdeExt, wasm_bindgen::JsValue};

use crate::model::deep_links_ext::DeepLinksExt;

pub use stremio_core::{
    deep_links::{DiscoverDeepLinks, MetaItemDeepLinks, StreamDeepLinks},
    models::{
        catalogs_with_extra::Selected,
        common::{spotlight_items, spotlight_page_answered, CatalogPage, Loadable},
        ctx::Ctx,
        streaming_server::StreamingServer,
    },
    types::{addon::ResourceRequest, resource::PosterShape},
};

const CATALOG_ITEMS_COUNT: usize = 10;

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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_page: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub loading_next_page: Option<bool>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogsWithExtra<'a> {
    pub selected: &'a Option<Selected>,
    pub catalogs: Vec<ResourceLoadable<'a>>,
    pub spotlight: Option<Loadable<Vec<MetaItemPreview<'a>>, String>>,
}

fn serialize_item<'a>(
    meta_item: &'a stremio_core::types::resource::MetaItemPreview,
    poster_shape: &'a PosterShape,
    request: &ResourceRequest,
    ctx: &'a Ctx,
    streaming_server: &StreamingServer,
) -> MetaItemPreview<'a> {
    MetaItemPreview {
        meta_item,
        poster_shape,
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
        deep_links: MetaItemDeepLinks::from((meta_item, request)).into_web_deep_links(),
    }
}

fn serialize_catalog<'a>(
    pages: &'a [CatalogPage<stremio_core::types::resource::MetaItemPreview>],
    ctx: &'a Ctx,
    streaming_server: &StreamingServer,
    paginate: bool,
) -> Option<ResourceLoadable<'a>> {
    let first_page = pages.first()?;
    let request = &first_page.request;
    let addon = ctx
        .profile
        .addons
        .iter()
        .find(|addon| addon.transport_url == request.base)?;
    let manifest_catalog =
        addon.manifest.catalogs.iter().find(|catalog| {
            catalog.id == request.path.id && catalog.r#type == request.path.r#type
        })?;

    let mut last_page_grew = false;
    let content = match &first_page.content {
        Some(Loadable::Ready(first_items)) => {
            let poster_shape = first_items.first().map(|item| &item.poster_shape);
            let mut seen = HashSet::new();
            let mut items = Vec::new();
            for page in pages {
                let previous_len = items.len();
                let ready = page.content.as_ref().and_then(Loadable::ready);
                let unique_items = ready
                    .into_iter()
                    .flatten()
                    .filter(|item| seen.insert(&item.id))
                    .map(|item| {
                        serialize_item(
                            item,
                            poster_shape.unwrap_or(&item.poster_shape),
                            request,
                            ctx,
                            streaming_server,
                        )
                    });
                if !paginate {
                    items.extend(unique_items.take(CATALOG_ITEMS_COUNT));
                    break;
                }
                items.extend(unique_items);
                last_page_grew = items.len() > previous_len;
            }
            Some(Loadable::Ready(items))
        }
        Some(Loadable::Loading) => Some(Loadable::Loading),
        Some(Loadable::Err(error)) => Some(Loadable::Err(error.to_string())),
        None => None,
    };

    Some(ResourceLoadable {
        id: manifest_catalog.id.clone(),
        name: manifest_catalog
            .name
            .as_ref()
            .unwrap_or(&addon.manifest.name)
            .clone(),
        r#type: manifest_catalog.r#type.clone(),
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
        content,
        deep_links: DiscoverDeepLinks::from(request).into_web_deep_links(),
        next_page: paginate.then(|| {
            last_page_grew
                && manifest_catalog
                    .extra
                    .iter()
                    .any(|extra| extra.name == SKIP_EXTRA_PROP.name)
        }),
        loading_next_page: paginate.then(|| {
            pages.len() > 1
                && matches!(
                    pages.last().and_then(|page| page.content.as_ref()),
                    Some(Loadable::Loading)
                )
        }),
    })
}

fn serialize_spotlight<'a>(
    pages: &'a [CatalogPage<stremio_core::types::resource::MetaItemPreview>],
    ctx: &'a Ctx,
    streaming_server: &StreamingServer,
) -> Option<Loadable<Vec<MetaItemPreview<'a>>, String>> {
    if pages.is_empty() {
        return None;
    }

    let items = spotlight_items(pages.iter());
    if items.is_empty() && !pages.iter().all(spotlight_page_answered) {
        return Some(Loadable::Loading);
    }

    Some(Loadable::Ready(
        items
            .into_iter()
            .map(|(request, meta_item)| {
                serialize_item(
                    meta_item,
                    &meta_item.poster_shape,
                    request,
                    ctx,
                    streaming_server,
                )
            })
            .collect::<Vec<_>>(),
    ))
}

impl<'a> CatalogsWithExtra<'a> {
    pub fn new(
        catalogs_with_extra: &'a stremio_core::models::catalogs_with_extra::CatalogsWithExtra,
        ctx: &'a Ctx,
        streaming_server: &StreamingServer,
        paginate: bool,
    ) -> Self {
        Self {
            selected: &catalogs_with_extra.selected,
            catalogs: catalogs_with_extra
                .catalogs
                .iter()
                .filter_map(|pages| serialize_catalog(pages, ctx, streaming_server, paginate))
                .collect::<Vec<_>>(),
            spotlight: serialize_spotlight(&catalogs_with_extra.spotlight, ctx, streaming_server),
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

#[cfg(test)]
mod tests;
