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
    fetch_api, APIRequest, APIResult, ContentSettingsResponse, SuccessResponse,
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
        Msg::Action(Action::Ctx(ActionCtx::Logout)) | Msg::Internal(Internal::Logout(_)) => {
            let next_content_settings = ContentSettingsBucket::default();
            *content_settings = next_content_settings;
            Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
        }
        Msg::Action(Action::Ctx(ActionCtx::UpdateContentPosition(key, position)))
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

            let catalog_settings_sync_effects = match profile.auth_key() {
                Some(auth_key) => {
                    let catalog_weights = content_settings.to_catalog_weights();
                    Effects::one(push_content_settings_to_api::<E>(catalog_weights, auth_key))
                        .unchanged()
                }
                _ => Effects::none().unchanged(),
            };

            Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
                .join(catalog_settings_sync_effects)
        }
        Msg::Action(Action::Ctx(ActionCtx::UpdateContentVisibility(key, state)))
            if profile.has_premium::<E>() =>
        {
            content_settings.modify(key, |item| {
                item.hidden = !state;
            });

            let catalog_settings_sync_effects = match profile.auth_key() {
                Some(auth_key) => {
                    let catalog_weights = content_settings.to_catalog_weights();
                    Effects::one(push_content_settings_to_api::<E>(catalog_weights, auth_key))
                        .unchanged()
                }
                _ => Effects::none().unchanged(),
            };

            Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
                .join(catalog_settings_sync_effects)
        }
        Msg::Action(Action::Ctx(ActionCtx::UpdateContentTitle(key, name)))
            if profile.has_premium::<E>() =>
        {
            content_settings.modify(key, |item| {
                item.title = name.to_owned();
            });

            let catalog_settings_sync_effects = match profile.auth_key() {
                Some(auth_key) => {
                    let catalog_weights = content_settings.to_catalog_weights();
                    Effects::one(push_content_settings_to_api::<E>(catalog_weights, auth_key))
                        .unchanged()
                }
                _ => Effects::none().unchanged(),
            };

            Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
                .join(catalog_settings_sync_effects)
        }
        Msg::Action(Action::Ctx(ActionCtx::PullContentSettingsFromAPI)) => {
            match profile.auth_key() {
                Some(auth_key) if profile.has_premium::<E>() => {
                    Effects::one(pull_content_settings_from_api::<E>(auth_key)).unchanged()
                }
                _ => Effects::msg(Msg::Event(Event::Error {
                    error: CtxError::from(OtherError::UserNotLoggedIn),
                    source: Box::new(Event::ContentSettingsPushedToAPI),
                }))
                .unchanged(),
            }
        }
        Msg::Action(Action::Ctx(ActionCtx::PushContentSettingsToAPI)) => match profile.auth_key() {
            Some(auth_key) if profile.has_premium::<E>() => {
                let catalog_weights = content_settings.to_catalog_weights();
                Effects::one(push_content_settings_to_api::<E>(catalog_weights, auth_key))
                    .unchanged()
            }
            _ => Effects::msg(Msg::Event(Event::Error {
                error: CtxError::from(OtherError::UserNotLoggedIn),
                source: Box::new(Event::ContentSettingsPushedToAPI),
            }))
            .unchanged(),
        },
        Msg::Internal(Internal::UninstallAddon(addon)) => {
            content_settings.remove_catalogs_by_transport_url(&addon.transport_url);

            let catalog_settings_sync_effects = match profile.auth_key() {
                Some(auth_key) if profile.has_premium::<E>() => {
                    let catalog_weights = content_settings.to_catalog_weights();
                    Effects::one(push_content_settings_to_api::<E>(catalog_weights, auth_key))
                        .unchanged()
                }
                _ => Effects::none().unchanged(),
            };

            Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
                .join(catalog_settings_sync_effects)
        }
        Msg::Internal(Internal::ProfileChanged) if profile.has_premium::<E>() => {
            let new_catalogs = collect_new_catalogs_from_profile(content_settings, profile);
            content_settings.add_new_catalogs_with_weights(new_catalogs);
            Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
        }
        Msg::Internal(Internal::ContentSettingsChanged) => {
            Effects::one(push_content_settings_to_storage::<E>(content_settings)).unchanged()
        }
        Msg::Internal(Internal::CtxAuthResult(auth_request, result)) => match (status, result) {
            (
                CtxStatus::Loading(loading_auth_request),
                Ok(CtxAuthResponse {
                    auth,
                    content_settings_result,
                    ..
                }),
            ) if loading_auth_request == auth_request => {
                let next_content_settings =
                    ContentSettingsBucket::new(Some(auth.user.id.to_owned()));
                *content_settings = next_content_settings;

                // Only process content settings for premium users
                if auth
                    .user
                    .premium_expire
                    .map_or(false, |expire| expire > E::now())
                {
                    // Process content settings result if available
                    if let Ok(catalog_settings_response) = content_settings_result {
                        // First load the catalogs with defaults
                        let new_catalogs =
                            collect_new_catalogs_from_profile(content_settings, profile);
                        content_settings.add_new_catalogs_with_weights(new_catalogs);

                        // Then apply the catalog weights from API
                        content_settings.update_from_catalog_weights(
                            catalog_settings_response.catalog_weights.clone(),
                        );

                        Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
                    } else {
                        // If no content settings from API, just load catalogs with defaults
                        let new_catalogs =
                            collect_new_catalogs_from_profile(content_settings, profile);
                        content_settings.add_new_catalogs_with_weights(new_catalogs);
                        Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
                    }
                } else {
                    // For non-premium users, just create empty bucket
                    Effects::none().unchanged()
                }
            }
            _ => Effects::none().unchanged(),
        },
        Msg::Internal(Internal::ContentSettingsAPIResult(
            APIRequest::GetUserCatalogSettings { auth_key },
            result,
        )) if profile.auth_key() == Some(auth_key) && profile.has_premium::<E>() => {
            match result {
                Ok(catalog_settings_response) => {
                    // First load the catalogs with defaults
                    let new_catalogs = collect_new_catalogs_from_profile(content_settings, profile);
                    content_settings.add_new_catalogs_with_weights(new_catalogs);

                    // Then apply the catalog weights from API
                    content_settings.update_from_catalog_weights(
                        catalog_settings_response.catalog_weights.clone(),
                    );

                    Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
                }
                Err(_) => {
                    // If API fails, load catalogs with default settings
                    let new_catalogs = collect_new_catalogs_from_profile(content_settings, profile);
                    content_settings.add_new_catalogs_with_weights(new_catalogs);
                    Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
                }
            }
        }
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

fn pull_content_settings_from_api<E: Env + 'static>(auth_key: &AuthKey) -> Effect {
    let request = APIRequest::GetUserCatalogSettings {
        auth_key: auth_key.to_owned(),
    };

    EffectFuture::Concurrent(
        fetch_api::<E, _, _, ContentSettingsResponse>(&request)
            .map_err(CtxError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => future::ok(result),
                APIResult::Err(error) => future::err(CtxError::from(error)),
            })
            .map(move |result| Msg::Internal(Internal::ContentSettingsAPIResult(request, result)))
            .boxed_env(),
    )
    .into()
}

fn push_content_settings_to_api<E: Env + 'static>(
    catalog_weights: CatalogWeights,
    auth_key: &AuthKey,
) -> Effect {
    let weights_json =
        serde_json::to_value(&catalog_weights).expect("Failed to serialize catalog weights");

    let request = APIRequest::SaveUserCatalogSettings {
        auth_key: auth_key.to_owned(),
        catalog_weights: weights_json.clone(),
    };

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

fn collect_new_catalogs_from_profile(
    content_settings: &ContentSettingsBucket,
    profile: &Profile,
) -> HashMap<ContentSettingsKey, ContentSettings> {
    use std::collections::HashMap;
    let mut new_catalogs = HashMap::new();
    let mut position_counter = 0;

    // Collect Board catalogs - iterate by addon order, then by catalogs
    for descriptor in profile.addons.iter() {
        if descriptor.manifest.resources.iter().any(|resource| {
            [CATALOG_RESOURCE_NAME, META_RESOURCE_NAME].contains(&resource.name())
        }) {
            for manifest_catalog in descriptor.manifest.catalogs.iter() {
                if !manifest_catalog.any_extra_names_supported([
                    LAST_VIDEOS_IDS_EXTRA_NAME,
                    CALENDAR_VIDEOS_IDS_EXTRA_NAME,
                ]) && !manifest_catalog.extra_name_required(SEARCH_EXTRA_NAME) {
                    let key = ContentSettingsKey::from((
                        &ContentSettingsGroup::Board,
                        descriptor,
                        manifest_catalog,
                    ));
                    if !content_settings.items.contains_key(&key) {
                        new_catalogs.insert(
                            key,
                            ContentSettings {
                                group: ContentSettingsGroup::Board,
                                position: position_counter,
                                hidden: false,
                                title: None,
                            },
                        );
                        position_counter += 1;
                    }
                }
            }
        }
    }

    // Reset counter for Search catalogs
    position_counter = 0;

    // Collect Search catalogs - iterate by addon order, then by catalogs
    for descriptor in profile.addons.iter() {
        for manifest_catalog in descriptor.manifest.catalogs.iter() {
            if manifest_catalog.are_extra_names_supported([SEARCH_EXTRA_NAME]) {
                let key = ContentSettingsKey::from((
                    &ContentSettingsGroup::Search,
                    descriptor,
                    manifest_catalog,
                ));
                if !content_settings.items.contains_key(&key) {
                    new_catalogs.insert(
                        key,
                        ContentSettings {
                            group: ContentSettingsGroup::Search,
                            position: position_counter,
                            hidden: false,
                            title: None,
                        },
                    );
                    position_counter += 1;
                }
            }
        }
    }

    // Reset counter for Streams catalogs
    position_counter = 0;

    // Collect Streams catalogs - iterate by addon order
    for descriptor in profile.addons.iter() {
        if descriptor.manifest.resources.iter().any(|resource| resource.name() == STREAM_RESOURCE_NAME) {
            let key = ContentSettingsKey::from((&ContentSettingsGroup::Streams, descriptor));
            if !content_settings.items.contains_key(&key) {
                new_catalogs.insert(
                    key,
                    ContentSettings {
                        group: ContentSettingsGroup::Streams,
                        position: position_counter,
                        hidden: false,
                        title: None,
                    },
                );
                position_counter += 1;
            }
        }
    }

    new_catalogs
}
