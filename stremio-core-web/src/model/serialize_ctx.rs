use gloo_utils::format::JsValueSerdeExt;
use wasm_bindgen::JsValue;

use stremio_core::models::ctx::Ctx;

pub fn serialize_ctx(ctx: &Ctx) -> JsValue {
    <JsValue as JsValueSerdeExt>::from_serde(&model::Ctx::from(ctx)).expect("JsValue from Ctx")
}

mod model {
    use std::collections::HashMap;

    use chrono::{DateTime, Utc};
    use itertools::Itertools;
    use serde::Serialize;

    use crate::env::WebEnv;
    use crate::model::deep_links_ext::DeepLinksExt;
    use stremio_core::deep_links::SearchHistoryItemDeepLinks;
    use stremio_core::types::addon::{Descriptor, ManifestCatalog};
    use stremio_core::types::content_settings::{
        ContentSettings, ContentSettingsCategory, ContentSettingsKey,
    };
    use stremio_core::types::{
        events::Events, notifications::NotificationItem, profile::Profile, resource::MetaItemId,
    };

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct SerializedProfile<'a> {
        #[serde(flatten)]
        pub profile: &'a Profile,
        pub has_premium: bool,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct CtxContentSettings<'a> {
        pub key: &'a ContentSettingsKey,
        pub addon: &'a Descriptor,
        pub catalog: Option<&'a ManifestCatalog>,
        #[serde(flatten)]
        pub settings: &'a ContentSettings,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Ctx<'a> {
        pub profile: SerializedProfile<'a>,
        pub content_settings: HashMap<&'a ContentSettingsCategory, Vec<CtxContentSettings<'a>>>,
        pub notifications: Notifications<'a>,
        pub search_history: Vec<SearchHistoryItem<'a>>,
        pub events: &'a Events,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Notifications<'a> {
        /// Override the notifications to simplify the mapping
        pub items: HashMap<MetaItemId, Vec<&'a NotificationItem>>,
        pub last_updated: Option<DateTime<Utc>>,
        pub created: DateTime<Utc>,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct SearchHistoryItem<'a> {
        pub query: &'a String,
        pub deep_links: SearchHistoryItemDeepLinks,
    }

    impl<'a> From<&'a stremio_core::models::ctx::Ctx> for Ctx<'a> {
        fn from(ctx: &'a stremio_core::models::ctx::Ctx) -> Self {
            Self {
                profile: SerializedProfile {
                    profile: &ctx.profile,
                    has_premium: ctx.profile.has_premium::<WebEnv>(),
                },
                content_settings: ctx
                    .content_settings
                    .items
                    .iter()
                    .map(|(category, items)| {
                        (
                            category,
                            items
                                .iter()
                                .sorted_by(|a, b| Ord::cmp(&a.1.position, &b.1.position))
                                .filter_map(|(key, value)| {
                                    ctx.profile
                                        .find_addon(&key.transport_url)
                                        .map(|addon| (key, value, addon))
                                })
                                .filter_map(|(key, settings, addon)| match (&key.id, &key.r#type) {
                                    (Some(id), Some(r#type)) => addon
                                        .manifest
                                        .find_catalog(id, r#type)
                                        .map(|catalog| (key, settings, addon, Some(catalog))),
                                    _ => Some((key, settings, addon, None)),
                                })
                                .map(|(key, settings, addon, catalog)| CtxContentSettings {
                                    key,
                                    addon,
                                    catalog,
                                    settings,
                                })
                                .collect_vec(),
                        )
                    })
                    .collect(),
                notifications: Notifications {
                    items: ctx
                        .notifications
                        .items
                        .iter()
                        .map(|(meta_id, notifications)| {
                            (meta_id.to_owned(), notifications.values().collect())
                        })
                        .collect(),
                    last_updated: ctx.notifications.last_updated,
                    created: ctx.notifications.created,
                },
                search_history: ctx
                    .search_history
                    .items
                    .iter()
                    .sorted_by(|(_, a_date), (_, b_date)| Ord::cmp(b_date, a_date))
                    .map(|(query, ..)| SearchHistoryItem {
                        query,
                        deep_links: SearchHistoryItemDeepLinks::from(query).into_web_deep_links(),
                    })
                    .collect(),
                events: &ctx.events,
            }
        }
    }
}
