use enclose::enclose;
use futures::{future, FutureExt, TryFutureExt};
use itertools::Itertools;
use std::collections::HashMap;

use crate::constants::{
    CALENDAR_VIDEOS_IDS_EXTRA_NAME, CATALOG_RESOURCE_NAME, CONTENT_SETTINGS_STORAGE_KEY,
    LAST_VIDEOS_IDS_EXTRA_NAME, META_RESOURCE_NAME, SEARCH_EXTRA_NAME, STREAM_RESOURCE_NAME,
};
use crate::models::ctx::{CtxError, CtxStatus, OtherError};
use crate::runtime::msg::{Action, ActionCtx, CtxAuthResponse, Event, Internal, Msg};
use crate::runtime::{Effect, EffectFuture, Effects, Env, EnvFutureExt};
use crate::types::api::{
    fetch_api, APIRequest, APIResult, SaveCatalogWeightsRequest, SuccessResponse,
};
use crate::types::content_settings::{
    CatalogWeights, ContentSettings, ContentSettingsBucket, ContentSettingsGroup,
    ContentSettingsKey,
};
use crate::types::profile::{AuthKey, Profile};

pub fn update_content_settings<E: Env + 'static>(
    content_settings: &mut ContentSettingsBucket,
    profile: &mut Profile,
    status: &CtxStatus,
    msg: &Msg,
) -> Effects {
    match msg {
        Msg::Action(Action::Ctx(ActionCtx::Logout))
        | Msg::Internal(Internal::Logout(_) | Internal::ProfileSwitched { .. }) => {
            let next_content_settings = ContentSettingsBucket::default();
            *content_settings = next_content_settings;
            Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
        }
        Msg::Action(Action::Ctx(ActionCtx::UpdateContentPosition { key, position }))
            if profile.has_premium::<E>() =>
        {
            if let Some(group) = content_settings.items.get(key).map(|item| &item.group) {
                let mut ordered_keys = content_settings
                    .items
                    .iter()
                    .filter(|(k, item)| item.group == *group && *k != key)
                    .sorted_by_key(|(.., item)| item.position)
                    .map(|(k, ..)| k.to_owned())
                    .collect_vec();

                ordered_keys.insert(*position, key.to_owned());

                for (index, key) in ordered_keys.iter().enumerate() {
                    content_settings.modify(key, |item| {
                        item.position = index;
                    });
                }
            }

            let catalog_settings_sync_effects = profile
                .auth_key()
                .map(|auth_key| {
                    let catalog_weights = content_settings.to_catalog_weights();
                    Effects::one(push_catalog_weights_to_api::<E>(catalog_weights, auth_key))
                        .unchanged()
                })
                .unwrap_or_else(|| Effects::none().unchanged());

            Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
                .join(catalog_settings_sync_effects)
        }
        Msg::Action(Action::Ctx(ActionCtx::UpdateContentVisibility { key, state }))
            if profile.has_premium::<E>() =>
        {
            content_settings.modify(key, |item| {
                item.hidden = !state;
            });

            let catalog_settings_sync_effects = profile
                .auth_key()
                .map(|auth_key| {
                    let catalog_weights = content_settings.to_catalog_weights();
                    Effects::one(push_catalog_weights_to_api::<E>(catalog_weights, auth_key))
                        .unchanged()
                })
                .unwrap_or_else(|| Effects::none().unchanged());

            Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
                .join(catalog_settings_sync_effects)
        }
        Msg::Action(Action::Ctx(ActionCtx::UpdateContentTitle { key, title }))
            if profile.has_premium::<E>() =>
        {
            content_settings.modify(key, |item| {
                item.title = title.to_owned();
            });

            let catalog_settings_sync_effects = profile
                .auth_key()
                .map(|auth_key| {
                    let catalog_weights = content_settings.to_catalog_weights();
                    Effects::one(push_catalog_weights_to_api::<E>(catalog_weights, auth_key))
                        .unchanged()
                })
                .unwrap_or_else(|| Effects::none().unchanged());

            Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
                .join(catalog_settings_sync_effects)
        }
        Msg::Action(Action::Ctx(ActionCtx::PushContentSettingsToAPI)) => profile
            .auth_key()
            .and_then(|auth_key| {
                profile.has_premium::<E>().then(|| {
                    let catalog_weights = content_settings.to_catalog_weights();
                    Effects::one(push_catalog_weights_to_api::<E>(catalog_weights, auth_key))
                        .unchanged()
                })
            })
            .unwrap_or_else(|| {
                if profile.auth_key().is_some() {
                    Effects::msg(Msg::Event(Event::Error {
                        error: CtxError::from(OtherError::PremiumAccessRequired),
                        source: Box::new(Event::ContentSettingsPushedToAPI),
                    }))
                    .unchanged()
                } else {
                    Effects::msg(Msg::Event(Event::Error {
                        error: CtxError::from(OtherError::UserNotLoggedIn),
                        source: Box::new(Event::ContentSettingsPushedToAPI),
                    }))
                    .unchanged()
                }
            }),
        Msg::Internal(Internal::ProfileChanged) => {
            profile
                .has_premium::<E>()
                .then(|| {
                    if let Some(prefs) = profile
                        .auth
                        .as_ref()
                        .and_then(|auth| auth.user.premium_prefs.as_ref())
                        .and_then(|prefs| prefs.catalog_weights.as_ref())
                    {
                        *content_settings = ContentSettingsBucket::new(profile.uid());
                        let new_catalogs =
                            collect_new_catalogs_from_profile(content_settings, profile);
                        content_settings.add_new_catalogs_with_weights(new_catalogs);
                        content_settings.update_from_catalog_weights(prefs.clone());
                    } else {
                        if content_settings.uid != profile.uid() {
                            *content_settings = ContentSettingsBucket::new(profile.uid());
                        }

                        remove_catalogs_from_uninstalled_addons(content_settings, profile);

                        let new_catalogs =
                            collect_new_catalogs_from_profile(content_settings, profile);
                        content_settings.add_new_catalogs_with_weights(new_catalogs);
                    }
                })
                .unwrap_or_else(|| {
                    let next_content_settings = ContentSettingsBucket::default();
                    *content_settings = next_content_settings;
                });

            Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
        }
        Msg::Internal(Internal::ContentSettingsChanged) => {
            Effects::one(push_content_settings_to_storage::<E>(content_settings)).unchanged()
        }
        Msg::Internal(Internal::CtxAuthResult(auth_request, result)) => match (status, result) {
            (CtxStatus::Loading(loading_auth_request), Ok(CtxAuthResponse { auth, .. }))
                if loading_auth_request == auth_request =>
            {
                let next_content_settings =
                    ContentSettingsBucket::new(Some(auth.user.id.to_owned()));
                *content_settings = next_content_settings;

                profile
                    .has_premium::<E>()
                    .then(|| {
                        // load the catalogs with defaults
                        let new_catalogs =
                            collect_new_catalogs_from_profile(content_settings, profile);
                        content_settings.add_new_catalogs_with_weights(new_catalogs);

                        // get catalog_weights from API
                        if let Some(prefs) = auth
                            .user
                            .premium_prefs
                            .as_ref()
                            .and_then(|prefs| prefs.catalog_weights.as_ref())
                        {
                            content_settings.update_from_catalog_weights(prefs.clone());
                        }

                        Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
                    })
                    .unwrap_or_else(|| Effects::none().unchanged())
            }
            _ => Effects::none().unchanged(),
        },

        _ => Effects::none().unchanged(),
    }
}

fn push_content_settings_to_storage<E: Env + 'static>(
    content_settings: &ContentSettingsBucket,
) -> Effect {
    EffectFuture::Sequential(
        E::set_storage(CONTENT_SETTINGS_STORAGE_KEY, Some(&content_settings))
            .map(
                enclose!((content_settings.uid => uid) move |result| match result {
                    Ok(_) => Msg::Event(Event::CatalogsPushedToStorage { uid }),
                    Err(error) => Msg::Event(Event::Error {
                        error: CtxError::from(error),
                        source: Box::new(Event::CatalogsPushedToStorage { uid }),
                    })
                }),
            )
            .boxed_env(),
    )
    .into()
}

fn push_catalog_weights_to_api<E: Env + 'static>(
    catalog_weights: CatalogWeights,
    auth_key: &AuthKey,
) -> Effect {
    let request = APIRequest::SaveCatalogWeights(SaveCatalogWeightsRequest {
        auth_key: auth_key.to_owned(),
        catalog_weights,
    });

    EffectFuture::Concurrent(
        fetch_api::<E, _, _, SuccessResponse>(&request)
            .map_err(CtxError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => future::ok(result),
                APIResult::Err(error) => future::err(CtxError::from(error)),
            })
            .map(move |result| match result {
                Ok(_) => Msg::Event(Event::ContentSettingsPushedToAPI),
                Err(error) => Msg::Event(Event::Error {
                    error,
                    source: Box::new(Event::ContentSettingsPushedToAPI),
                }),
            })
            .boxed_env(),
    )
    .into()
}
/// Removes catalogs from addons that are no longer present in the profile
fn remove_catalogs_from_uninstalled_addons(
    content_settings: &mut ContentSettingsBucket,
    profile: &Profile,
) {
    let current_addon_urls: std::collections::HashSet<_> = profile
        .addons
        .iter()
        .map(|addon| &addon.transport_url)
        .collect();

    let urls_to_remove: Vec<_> = content_settings
        .items
        .keys()
        .map(|key| &key.transport_url)
        .filter(|url| !current_addon_urls.contains(url))
        .cloned()
        .collect();

    for url in urls_to_remove {
        content_settings.remove_catalogs_by_transport_url(&url);
    }
}

/// Collects new catalogs from profile and adds them to content settings bucket
/// If a catalog already exists, it is not added again
fn collect_new_catalogs_from_profile(
    content_settings: &ContentSettingsBucket,
    profile: &Profile,
) -> HashMap<ContentSettingsKey, ContentSettings> {
    let mut new_catalogs = HashMap::new();

    // Board group catalogs
    let board_catalogs = profile
        .addons
        .iter()
        .filter(|descriptor| {
            descriptor.manifest.resources.iter().any(|resource| {
                [CATALOG_RESOURCE_NAME, META_RESOURCE_NAME].contains(&resource.name())
            })
        })
        .flat_map(|descriptor| {
            descriptor
                .manifest
                .catalogs
                .iter()
                .map(move |manifest_catalog| (descriptor, manifest_catalog))
        })
        .filter(|(_, manifest_catalog)| {
            !manifest_catalog.any_extra_names_supported([
                LAST_VIDEOS_IDS_EXTRA_NAME,
                CALENDAR_VIDEOS_IDS_EXTRA_NAME,
            ]) && !manifest_catalog.extra_name_required(SEARCH_EXTRA_NAME)
        })
        .filter_map(|(descriptor, manifest_catalog)| {
            let key = ContentSettingsKey::from((
                &ContentSettingsGroup::Board,
                descriptor,
                manifest_catalog,
            ));
            (!content_settings.items.contains_key(&key)).then_some(key)
        })
        .enumerate();

    for (position, key) in board_catalogs {
        new_catalogs.insert(
            key,
            ContentSettings {
                group: ContentSettingsGroup::Board,
                position,
                hidden: false,
                title: None,
            },
        );
    }

    // Search group catalogs
    let search_catalogs = profile
        .addons
        .iter()
        .flat_map(|descriptor| {
            descriptor
                .manifest
                .catalogs
                .iter()
                .map(move |manifest_catalog| (descriptor, manifest_catalog))
        })
        .filter(|(_, manifest_catalog)| {
            manifest_catalog.are_extra_names_supported([SEARCH_EXTRA_NAME])
        })
        .filter_map(|(descriptor, manifest_catalog)| {
            let key = ContentSettingsKey::from((
                &ContentSettingsGroup::Search,
                descriptor,
                manifest_catalog,
            ));
            (!content_settings.items.contains_key(&key)).then_some(key)
        })
        .enumerate();

    for (position, key) in search_catalogs {
        new_catalogs.insert(
            key,
            ContentSettings {
                group: ContentSettingsGroup::Search,
                position,
                hidden: false,
                title: None,
            },
        );
    }

    // Streams group catalogs
    let stream_catalogs = profile
        .addons
        .iter()
        .filter(|descriptor| {
            descriptor
                .manifest
                .resources
                .iter()
                .any(|resource| resource.name() == STREAM_RESOURCE_NAME)
        })
        .filter_map(|descriptor| {
            let key = ContentSettingsKey::from((&ContentSettingsGroup::Streams, descriptor));
            (!content_settings.items.contains_key(&key)).then_some(key)
        })
        .enumerate();

    for (position, key) in stream_catalogs {
        new_catalogs.insert(
            key,
            ContentSettings {
                group: ContentSettingsGroup::Streams,
                position,
                hidden: false,
                title: None,
            },
        );
    }

    new_catalogs
}
