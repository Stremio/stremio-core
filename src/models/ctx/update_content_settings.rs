use enclose::enclose;
use futures::FutureExt;
use itertools::Itertools;

use crate::constants::{
    CALENDAR_VIDEOS_IDS_EXTRA_NAME, CATALOG_RESOURCE_NAME, CONTENT_SETTINGS_STORAGE_KEY,
    LAST_VIDEOS_IDS_EXTRA_NAME, META_RESOURCE_NAME, SEARCH_EXTRA_NAME, STREAM_RESOURCE_NAME,
};
use crate::models::ctx::{CtxError, CtxStatus};
use crate::runtime::msg::{Action, ActionCtx, CtxAuthResponse, Event, Internal, Msg};
use crate::runtime::{Effect, EffectFuture, Effects, Env, EnvFutureExt};
use crate::types::content_settings::{
    ContentSettings, ContentSettingsBucket, ContentSettingsGroup, ContentSettingsKey,
};
use crate::types::profile::Profile;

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

            Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
        }
        Msg::Action(Action::Ctx(ActionCtx::UpdateContentVisibility(key, state)))
            if profile.has_premium::<E>() =>
        {
            content_settings.modify(key, |item| {
                item.hidden = !state;
            });

            Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
        }
        Msg::Action(Action::Ctx(ActionCtx::UpdateContentTitle(key, name)))
            if profile.has_premium::<E>() =>
        {
            content_settings.modify(key, |item| {
                item.title = name.to_owned();
            });

            Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
        }
        Msg::Internal(Internal::UninstallAddon(addon)) => {
            content_settings.retain(|key, _| key.transport_url != addon.transport_url);

            Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
        }
        Msg::Internal(Internal::ProfileChanged) if profile.has_premium::<E>() => {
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
                Effects::msg(Msg::Internal(Internal::ContentSettingsChanged))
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
