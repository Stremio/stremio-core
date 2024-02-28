use enclose::enclose;
use futures::FutureExt;
use itertools::Itertools;

use crate::constants::{ADDONS_SETTINGS_STORAGE_KEY, CATALOG_RESOURCE_NAME, STREAM_RESOURCE_NAME};
use crate::models::ctx::{CtxError, CtxStatus};
use crate::runtime::msg::{Action, ActionCtx, CtxAuthResponse, Event, Internal, Msg};
use crate::runtime::{Effect, EffectFuture, Effects, Env, EnvFutureExt};
use crate::types::addon::ManifestResource;
use crate::types::addons_settings::{
    AddonSettings, AddonSettingsKey, AddonsSettingsBucket, AddonsSettingsCategory,
};
use crate::types::profile::Profile;

pub fn update_addons_settings<E: Env + 'static>(
    addons_settings: &mut AddonsSettingsBucket,
    profile: &mut Profile,
    status: &CtxStatus,
    msg: &Msg,
) -> Effects {
    match msg {
        Msg::Action(Action::Ctx(ActionCtx::Logout)) | Msg::Internal(Internal::Logout) => {
            let next_addons_settings = AddonsSettingsBucket::default();
            *addons_settings = next_addons_settings;
            Effects::msg(Msg::Internal(Internal::AddonsSettingsChanged))
        }
        Msg::Action(Action::Ctx(ActionCtx::UpdateAddonPosition(category, key, position))) if profile.has_premium::<E>() => {
            addons_settings
                .items
                .get(category)
                .map(|items| {
                    items
                        .iter()
                        .sorted_by(|a, b| Ord::cmp(&a.1.position, &b.1.position))
                        .map(|(k, ..)| k.to_owned())
                        .filter(|k| k != key)
                        .collect_vec()
                })
                .map(|mut sorted_keys| {
                    sorted_keys.insert(position.to_owned(), key.to_owned());

                    sorted_keys.iter().enumerate().for_each(|(index, key)| {
                        addons_settings.modify_item_from(category, key, |item| {
                            item.position = index;
                        });
                    });
                });

            Effects::msg(Msg::Internal(Internal::AddonsSettingsChanged))
        }
        Msg::Action(Action::Ctx(ActionCtx::UpdateAddonVisibility(category, key, state))) if profile.has_premium::<E>() => {
            addons_settings.modify_item_from(category, key, |item| {
                item.hidden = !state;
            });

            Effects::msg(Msg::Internal(Internal::AddonsSettingsChanged))
        }
        Msg::Internal(Internal::UninstallAddon(addon)) => {
            addons_settings.retain_items_from(&AddonsSettingsCategory::All, |key, _| {
                key.transport_url != addon.transport_url
            });

            Effects::msg(Msg::Internal(Internal::AddonsSettingsChanged))
        }
        Msg::Internal(Internal::ProfileChanged) if profile.has_premium::<E>() => {
            profile
                .addons
                .iter()
                .filter(|addon| {
                    addon
                        .manifest
                        .resources
                        .iter()
                        .any(|resource| match resource {
                            ManifestResource::Short(name) => *name == CATALOG_RESOURCE_NAME,
                            ManifestResource::Full { name, .. } => *name == CATALOG_RESOURCE_NAME,
                        })
                })
                .flat_map(|addon| {
                    addon
                        .manifest
                        .catalogs
                        .iter()
                        .map(|catalog| (addon.to_owned(), catalog.to_owned()))
                })
                .enumerate()
                .for_each(|(index, (descriptor, manifest_catalog))| {
                    addons_settings.add_item_to(
                        AddonsSettingsCategory::Board,
                        AddonSettingsKey::from((&descriptor, &manifest_catalog)),
                        AddonSettings {
                            position: index,
                            hidden: false,
                        },
                    );
                });

            profile
                .addons
                .iter()
                .flat_map(|addon| {
                    addon
                        .manifest
                        .catalogs
                        .iter()
                        .filter(|catalog| catalog.are_extra_names_supported(&["search".to_owned()]))
                        .map(|catalog| (addon.to_owned(), catalog.to_owned()))
                })
                .enumerate()
                .for_each(|(index, (descriptor, manifest_catalog))| {
                    addons_settings.add_item_to(
                        AddonsSettingsCategory::Search,
                        AddonSettingsKey::from((&descriptor, &manifest_catalog)),
                        AddonSettings {
                            position: index,
                            hidden: false,
                        },
                    );
                });

            profile
                .addons
                .iter()
                .filter(|addon| {
                    addon
                        .manifest
                        .resources
                        .iter()
                        .any(|resource| match resource {
                            ManifestResource::Short(name) => *name == STREAM_RESOURCE_NAME,
                            ManifestResource::Full { name, .. } => *name == STREAM_RESOURCE_NAME,
                        })
                })
                .enumerate()
                .for_each(|(index, descriptor)| {
                    addons_settings.add_item_to(
                        AddonsSettingsCategory::Streams,
                        AddonSettingsKey::from(descriptor),
                        AddonSettings {
                            position: index,
                            hidden: false,
                        },
                    );
                });

            Effects::msg(Msg::Internal(Internal::AddonsSettingsChanged))
        }
        Msg::Internal(Internal::AddonsSettingsChanged) => {
            Effects::one(push_catalogs_order_to_storage::<E>(addons_settings)).unchanged()
        }
        Msg::Internal(Internal::CtxAuthResult(auth_request, result)) => match (status, result) {
            (CtxStatus::Loading(loading_auth_request), Ok(CtxAuthResponse { auth, .. }))
                if loading_auth_request == auth_request =>
            {
                let next_addons_settings = AddonsSettingsBucket::new(Some(auth.user.id.to_owned()));
                *addons_settings = next_addons_settings;
                Effects::msg(Msg::Internal(Internal::AddonsSettingsChanged))
            }
            _ => Effects::none().unchanged(),
        },
        _ => Effects::none().unchanged(),
    }
}

fn push_catalogs_order_to_storage<E: Env + 'static>(
    addons_settings: &AddonsSettingsBucket,
) -> Effect {
    EffectFuture::Sequential(
        E::set_storage(ADDONS_SETTINGS_STORAGE_KEY, Some(&addons_settings))
            .map(
                enclose!((addons_settings.uid => uid) move |result| match result {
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
