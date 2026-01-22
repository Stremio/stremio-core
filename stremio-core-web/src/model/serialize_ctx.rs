#[cfg(feature = "wasm")]
use {gloo_utils::format::JsValueSerdeExt, wasm_bindgen::JsValue};

pub use model::*;

#[cfg(feature = "wasm")]
pub fn serialize_ctx(ctx: &stremio_core::models::ctx::Ctx) -> JsValue {
    <JsValue as JsValueSerdeExt>::from_serde(&model::Ctx::from(ctx)).expect("JsValue from Ctx")
}

mod model {
    use crate::model::deep_links_ext::DeepLinksExt;
    use chrono::{DateTime, Utc};
    use itertools::Itertools;
    use serde::Serialize;
    use std::collections::HashMap;
    use stremio_core::deep_links::SearchHistoryItemDeepLinks;
    use stremio_core::types::addon::{Descriptor, ManifestCatalog};
    use stremio_core::types::content_settings::{ContentSettings, ContentSettingsKey};
    use stremio_core::types::{
        events::Events, notifications::NotificationItem, resource::MetaItemId,
    };

    use crate::env::WebEnv;
    use url::Url;

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct SerializedProfile<'a> {
        #[serde(flatten)]
        pub profile: &'a Profile<'a>,
        pub has_premium: bool,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Ctx<'a> {
        pub profile: Profile<'a>,
        pub content_settings: Vec<CtxContentSettings<'a>>,
        pub stream_presets: Vec<CtxStreamPreset<'a>>,
        pub notifications: Notifications<'a>,
        pub search_history: Vec<SearchHistoryItem<'a>>,
        pub events: &'a Events,
        pub streaming_server_urls: Vec<StreamingServerUrlItem>,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct CtxStreamPreset<'a> {
        pub id: &'a String,
        pub name: &'a String,
        pub include: &'a Vec<String>,
        pub exclude: &'a Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub selected: Option<bool>,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct StreamingServerUrlItem {
        pub url: Url,
        pub mtime: DateTime<Utc>,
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

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Profile<'a> {
        #[serde(flatten)]
        profile: &'a stremio_core::types::profile::Profile,
        has_premium: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        auth: Option<Auth<'a>>,
    }

    #[derive(Serialize)]
    pub struct Auth<'a> {
        pub key: stremio_core::types::profile::AuthKey,
        pub user: User<'a>,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct User<'a> {
        #[serde(flatten)]
        pub user: &'a stremio_core::types::profile::User,
        pub is_new_user: bool,
    }

    impl<'a> From<&'a stremio_core::models::ctx::Ctx> for Ctx<'a> {
        fn from(ctx: &'a stremio_core::models::ctx::Ctx) -> Self {
            Self {
                profile: Profile {
                    profile: &ctx.profile,
                    has_premium: ctx.profile.has_premium::<WebEnv>(),
                    auth: ctx.profile.auth.as_ref().map(|auth| Auth {
                        key: auth.key.clone(),
                        user: User {
                            user: &auth.user,
                            is_new_user: auth.user.is_new_user::<WebEnv>(),
                        },
                    }),
                },
                content_settings: ctx
                    .content_settings
                    .items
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
                stream_presets: ctx
                    .stream_presets
                    .presets
                    .iter()
                    .sorted_by(|(_, a), (_, b)| Ord::cmp(&a.name, &b.name))
                    .map(|(id, preset)| CtxStreamPreset {
                        id,
                        name: &preset.name,
                        include: &preset.include,
                        exclude: &preset.exclude,
                        selected: Some(preset.selected),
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
                streaming_server_urls: ctx
                    .streaming_server_urls
                    .items
                    .iter()
                    .map(|(url, mtime)| StreamingServerUrlItem {
                        url: url.clone(),
                        mtime: *mtime,
                    })
                    .sorted_by(|a, b| Ord::cmp(&a.mtime, &b.mtime))
                    .collect(),
            }
        }
    }
}
