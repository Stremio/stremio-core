use enclose::enclose;
use futures::{future, FutureExt, TryFutureExt};
use itertools::Itertools;
use tracing::{debug, error, trace};

use crate::constants::{
    CALENDAR_VIDEOS_IDS_EXTRA_NAME, CATALOG_RESOURCE_NAME, CONTENT_SETTINGS_STORAGE_KEY,
    LAST_VIDEOS_IDS_EXTRA_NAME, META_RESOURCE_NAME, SEARCH_EXTRA_NAME, STREAM_RESOURCE_NAME,
};
use crate::models::ctx::{CtxError, CtxStatus};
use crate::runtime::msg::{Action, ActionCtx, CtxAuthResponse, Event, Internal, Msg};
use crate::runtime::{Effect, EffectFuture, Effects, Env, EnvFutureExt};
use crate::types::api::{
    fetch_api, APIRequest, APIResult, CatalogSettingsResponse, SuccessResponse,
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
            debug!(
                "Updating content position: {:?} to position {}",
                key, position
            );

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
                    debug!(
                        "Content position changed, syncing catalog weights: {:?}",
                        catalog_weights
                    );
                    Effects::one(push_catalog_settings_to_api::<E>(catalog_weights, auth_key))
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
            debug!("Updating content visibility: {:?} to {}", key, state);

            content_settings.modify(key, |item| {
                item.hidden = !state;
            });

            let catalog_settings_sync_effects = match profile.auth_key() {
                Some(auth_key) => {
                    let catalog_weights = content_settings.to_catalog_weights();
                    debug!(
                        "Content visibility changed, syncing catalog weights: {:?}",
                        catalog_weights
                    );
                    Effects::one(push_catalog_settings_to_api::<E>(catalog_weights, auth_key))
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
            debug!("Updating content title: {:?} to {:?}", key, name);

            content_settings.modify(key, |item| {
                item.title = name.to_owned();
            });

            let catalog_settings_sync_effects = match profile.auth_key() {
                Some(auth_key) => {
                    let catalog_weights = content_settings.to_catalog_weights();
                    debug!(
                        "Content title changed, syncing catalog weights: {:?}",
                        catalog_weights
                    );
                    Effects::one(push_catalog_settings_to_api::<E>(catalog_weights, auth_key))
                        .unchanged()
                }
                _ => Effects::none().unchanged(),
            };

            Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
                .join(catalog_settings_sync_effects)
        }
        Msg::Internal(Internal::UninstallAddon(addon)) => {
            content_settings.retain(|key, _| key.transport_url != addon.transport_url);

            Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
        }
        Msg::Internal(Internal::ProfileChanged) if profile.has_premium::<E>() => {
            load_catalogs_into_content_settings(content_settings, profile);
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

                // Pull catalog settings first, then load catalogs in the response handler
                let pull_catalog_settings_effects =
                    Effects::one(pull_catalog_settings_from_api::<E>(&auth.key)).unchanged();

                pull_catalog_settings_effects
            }
            _ => Effects::none().unchanged(),
        },
        Msg::Internal(Internal::CatalogSettingsAPIResult(
            APIRequest::GetUserCatalogSettings { auth_key },
            result,
        )) if profile.auth_key() == Some(auth_key) => {
            match result {
                Ok(catalog_settings_response) => {
                    debug!(
                        "Received catalog settings from API: {:?}",
                        catalog_settings_response.catalog_weights
                    );
                    #[cfg(debug_assertions)]
                    E::log(format!(
                        "Received catalog weights: {:?}",
                        catalog_settings_response.catalog_weights
                    ));

                    // First load the catalogs with defaults
                    load_catalogs_into_content_settings(content_settings, profile);

                    // Then apply the catalog weights from API
                    content_settings.update_from_catalog_weights(
                        catalog_settings_response.catalog_weights.clone(),
                    );

                    debug!("Applied catalog weights to content settings after loading catalogs");
                    Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
                }
                Err(error) => {
                    error!("Failed to get catalog settings from API: {:?}", error);
                    // If API fails, load catalogs with default settings
                    load_catalogs_into_content_settings(content_settings, profile);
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

fn pull_catalog_settings_from_api<E: Env + 'static>(auth_key: &AuthKey) -> Effect {
    let request = APIRequest::GetUserCatalogSettings {
        auth_key: auth_key.to_owned(),
    };

    debug!("Pulling catalog settings from API");

    EffectFuture::Concurrent(
        fetch_api::<E, _, _, CatalogSettingsResponse>(&request)
            .inspect(enclose!((request) move |result| trace!(?result, request = ?request, "Get catalog settings request")))
            .map_err(CtxError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => {
                    debug!("Successfully pulled catalog settings: {:?}", result.catalog_weights);
                    future::ok(result)
                }
                APIResult::Err(error) => {
                    error!("Failed to pull catalog settings from API: {:?}", error);
                    future::err(CtxError::from(error))
                }
            })
            .map(move |result| Msg::Internal(Internal::CatalogSettingsAPIResult(request, result)))
            .boxed_env(),
    )
    .into()
}

fn push_catalog_settings_to_api<E: Env + 'static>(
    catalog_weights: CatalogWeights,
    auth_key: &AuthKey,
) -> Effect {
    let weights_json =
        serde_json::to_value(&catalog_weights).expect("Failed to serialize catalog weights");

    let request = APIRequest::SaveUserCatalogSettings {
        auth_key: auth_key.to_owned(),
        catalog_weights: weights_json.clone(),
    };

    debug!("Pushing catalog settings to API: {:?}", catalog_weights);
    #[cfg(debug_assertions)]
    E::log(format!("Catalog weights being sent: {}", weights_json));

    EffectFuture::Concurrent(
        fetch_api::<E, _, _, SuccessResponse>(&request)
            .inspect(enclose!((request) move |result| trace!(?result, request = ?request, "Save catalog settings request")))
            .map_err(CtxError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => {
                    debug!("Successfully pushed catalog settings to API");
                    future::ok(result)
                }
                APIResult::Err(error) => {
                    error!("Failed to push catalog settings to API: {:?}", error);
                    future::err(CtxError::from(error))
                }
            })
            .map(move |result| match result {
                Ok(_) => {
                    debug!("Catalog settings sync completed successfully");
                    Msg::Event(Event::CatalogSettingsPushedToAPI)
                }
                Err(error) => {
                    error!("Catalog settings sync failed: {:?}", error);
                    Msg::Event(Event::Error {
                        error,
                        source: Box::new(Event::CatalogSettingsPushedToAPI),
                    })
                }
            })
            .boxed_env(),
    )
    .into()
}

fn load_catalogs_into_content_settings(
    content_settings: &mut ContentSettingsBucket,
    profile: &Profile,
) {
    debug!("Loading catalogs into content settings");

    // Load Board catalogs
    profile
        .addons
        .iter()
        .filter(|addon| {
            addon.manifest.resources.iter().any(|resource| {
                [CATALOG_RESOURCE_NAME, META_RESOURCE_NAME].contains(&resource.name())
            })
        })
        .flat_map(|addon| {
            addon
                .manifest
                .catalogs
                .iter()
                .filter(|catalog| {
                    !catalog.any_extra_names_supported([
                        LAST_VIDEOS_IDS_EXTRA_NAME,
                        CALENDAR_VIDEOS_IDS_EXTRA_NAME,
                    ]) && !catalog.extra_name_required(SEARCH_EXTRA_NAME)
                })
                .map(|catalog| (addon.to_owned(), catalog.to_owned()))
        })
        .enumerate()
        .for_each(|(index, (descriptor, manifest_catalog))| {
            content_settings.add(
                ContentSettingsKey::from((
                    &ContentSettingsGroup::Board,
                    &descriptor,
                    &manifest_catalog,
                )),
                ContentSettings {
                    group: ContentSettingsGroup::Board,
                    position: index,
                    hidden: false,
                    title: None,
                },
            );
        });

    // Load Search catalogs
    profile
        .addons
        .iter()
        .flat_map(|addon| {
            addon
                .manifest
                .catalogs
                .iter()
                .filter(|catalog| catalog.are_extra_names_supported([SEARCH_EXTRA_NAME]))
                .map(|catalog| (addon.to_owned(), catalog.to_owned()))
        })
        .enumerate()
        .for_each(|(index, (descriptor, manifest_catalog))| {
            content_settings.add(
                ContentSettingsKey::from((
                    &ContentSettingsGroup::Search,
                    &descriptor,
                    &manifest_catalog,
                )),
                ContentSettings {
                    group: ContentSettingsGroup::Search,
                    position: index,
                    hidden: false,
                    title: None,
                },
            );
        });

    // Load Streams catalogs
    profile
        .addons
        .iter()
        .filter(|addon| {
            addon
                .manifest
                .resources
                .iter()
                .any(|resource| resource.name() == STREAM_RESOURCE_NAME)
        })
        .enumerate()
        .for_each(|(index, descriptor)| {
            content_settings.add(
                ContentSettingsKey::from((&ContentSettingsGroup::Streams, descriptor)),
                ContentSettings {
                    group: ContentSettingsGroup::Streams,
                    position: index,
                    hidden: false,
                    title: None,
                },
            );
        });

    debug!("Finished loading catalogs into content settings");
}
