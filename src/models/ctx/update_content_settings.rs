use enclose::enclose;
use futures::FutureExt;
use itertools::Itertools;

use crate::constants::{CATALOG_RESOURCE_NAME, CONTENT_SETTINGS_STORAGE_KEY, STREAM_RESOURCE_NAME};
use crate::models::ctx::{CtxError, CtxStatus};
use crate::runtime::msg::{Action, ActionCtx, CtxAuthResponse, Event, Internal, Msg};
use crate::runtime::{Effect, EffectFuture, Effects, Env, EnvFutureExt};
use crate::types::addon::ManifestResource;
use crate::types::content_settings::{
    ContentSettings, ContentSettingsBucket, ContentSettingsCategory, ContentSettingsKey,
};
use crate::types::profile::Profile;

pub fn update_content_settings<E: Env + 'static>(
    content_settings: &mut ContentSettingsBucket,
    profile: &mut Profile,
    status: &CtxStatus,
    msg: &Msg,
) -> Effects {
    match msg {
        Msg::Action(Action::Ctx(ActionCtx::Logout)) | Msg::Internal(Internal::Logout) => {
            let next_content_settings = ContentSettingsBucket::default();
            *content_settings = next_content_settings;
            Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
        }
        Msg::Action(Action::Ctx(ActionCtx::UpdateAddonPosition(category, key, position)))
            if profile.has_premium::<E>() =>
        {
            let filtered_keys = content_settings.items.get(category).map(|items| {
                items
                    .iter()
                    .sorted_by(|a, b| Ord::cmp(&a.1.position, &b.1.position))
                    .map(|(k, ..)| k.to_owned())
                    .filter(|k| k != key)
                    .collect_vec()
            });

            if let Some(mut filtered_keys) = filtered_keys {
                filtered_keys.insert(position.to_owned(), key.to_owned());

                filtered_keys.iter().enumerate().for_each(|(index, key)| {
                    content_settings.modify_item_from(category, key, |item| {
                        item.position = index;
                    });
                });
            }

            Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
        }
        Msg::Action(Action::Ctx(ActionCtx::UpdateAddonVisibility(category, key, state)))
            if profile.has_premium::<E>() =>
        {
            content_settings.modify_item_from(category, key, |item| {
                item.hidden = !state;
            });

            Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
        }
        Msg::Internal(Internal::UninstallAddon(addon)) => {
            content_settings.retain_items_from(&ContentSettingsCategory::All, |key, _| {
                key.transport_url != addon.transport_url
            });

            Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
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
                    content_settings.add_item_to(
                        ContentSettingsCategory::Board,
                        ContentSettingsKey::from((&descriptor, &manifest_catalog)),
                        ContentSettings {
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
                    content_settings.add_item_to(
                        ContentSettingsCategory::Search,
                        ContentSettingsKey::from((&descriptor, &manifest_catalog)),
                        ContentSettings {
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
                    content_settings.add_item_to(
                        ContentSettingsCategory::Streams,
                        ContentSettingsKey::from(descriptor),
                        ContentSettings {
                            position: index,
                            hidden: false,
                        },
                    );
                });

            Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
        }
        Msg::Internal(Internal::ContentSettingsChanged) => {
            Effects::one(push_catalogs_order_to_storage::<E>(content_settings)).unchanged()
        }
        Msg::Internal(Internal::CtxAuthResult(auth_request, result)) => match (status, result) {
            (CtxStatus::Loading(loading_auth_request), Ok(CtxAuthResponse { auth, .. }))
                if loading_auth_request == auth_request =>
            {
                let next_content_settings =
                    ContentSettingsBucket::new(Some(auth.user.id.to_owned()));
                *content_settings = next_content_settings;
                Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
            }
            _ => Effects::none().unchanged(),
        },
        _ => Effects::none().unchanged(),
    }
}

fn push_catalogs_order_to_storage<E: Env + 'static>(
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
