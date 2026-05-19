// Copyright (C) 2017-2025 Smart code 203358507

use futures::{future, FutureExt, TryFutureExt};
use itertools::Itertools;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::constants::{
    CALENDAR_VIDEOS_IDS_EXTRA_NAME, CATALOG_RESOURCE_NAME, LAST_VIDEOS_IDS_EXTRA_NAME,
    META_RESOURCE_NAME, SEARCH_EXTRA_NAME, STREAM_RESOURCE_NAME,
};
use crate::models::{
    common::eq_update,
    ctx::{Ctx, CtxError, CtxStatus, OtherError},
};
use crate::runtime::{
    msg::{Action, ActionLoad, ActionProfilesManager, Event, Internal, Msg},
    Effect, EffectFuture, Effects, Env, EnvFutureExt, UpdateWithCtx,
};
use crate::types::api::AuthenticateProfileResponse;
use crate::types::profile::Auth;
use crate::types::{
    addon::{Descriptor, ManifestCatalog},
    api::{fetch_api, APIRequest, APIResult, AddonAction, ProfilesAddonsResponse, SuccessResponse},
    content_settings::{
        CatalogWeights, ContentSettings, ContentSettingsBucket, ContentSettingsGroup,
        ContentSettingsKey,
    },
    profile::{AuthKey, Profile, ProfileData, User, UserId, UserProfile},
};

/// Selected state for the ProfilesManager model
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub struct Selected {
    pub profile_id: Option<UserId>,
}

/// Content settings item with computed display data
#[derive(Clone, PartialEq, Eq, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ContentSettingsItem {
    pub key: ContentSettingsKey,
    pub title: Option<String>,
    pub position: usize,
    pub hidden: bool,
    pub group: String,
    pub addon: Option<Descriptor>,
    pub catalog: Option<ManifestCatalog>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct ProfileDataView {
    pub profile: Option<UserProfile>,
    pub content_settings: Vec<ContentSettingsItem>,
}

#[derive(Default, Clone, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ProfilesManager {
    /// The list of user profiles with addons and content settings
    pub profiles: Vec<UserProfile>,
    /// Currently selected profile for editing
    pub selected: Option<Selected>,
    /// Profile data for the selected profile
    pub profile_data: ProfileDataView,
}

impl ProfilesManager {
    pub fn new() -> (Self, Effects) {
        (Self::default(), Effects::none().unchanged())
    }

    fn clear(&mut self) {
        self.profiles.clear();
        self.selected = None;
        self.profile_data = ProfileDataView::default();
    }

    fn update_profile_data(&mut self) {
        let profile = self
            .selected
            .as_ref()
            .and_then(|s| match &s.profile_id {
                Some(id) => self.profiles.iter().find(|p| p.id == *id),
                None => self.profiles.iter().find(|p| p.is_master == Some(true)),
            })
            .or_else(|| self.profiles.iter().find(|p| p.is_master == Some(true)));

        let content_settings = profile
            .map(|p| match &p.content_settings {
                Some(bucket) => build_content_settings_items(bucket, p),
                None => vec![],
            })
            .unwrap_or_default();

        self.profile_data = ProfileDataView {
            profile: profile.cloned(),
            content_settings,
        };
    }

    fn update_content_position(
        &mut self,
        profile_id: &UserId,
        key: &ContentSettingsKey,
        position: usize,
    ) {
        if let Some(target) = self.profiles.iter_mut().find(|p| &p.id == profile_id) {
            if let Some(content_settings) = &mut target.content_settings {
                if let Some(group) = content_settings.items.get(key).map(|item| &item.group) {
                    let mut ordered_keys = content_settings
                        .items
                        .iter()
                        .filter(|(k, item)| item.group == *group && *k != key)
                        .sorted_by_key(|(.., item)| item.position)
                        .map(|(k, ..)| k.to_owned())
                        .collect_vec();

                    ordered_keys.insert(position, key.to_owned());

                    for (index, k) in ordered_keys.iter().enumerate() {
                        content_settings.modify(k, |item| {
                            item.position = index;
                        });
                    }
                }
            }
        }
    }

    fn sync_catalog_weights_to_api<E: Env + 'static>(
        &self,
        profile: &Profile,
        profile_id: &UserId,
    ) -> Effects {
        profile
            .auth_key()
            .and_then(|auth_key| {
                self.profiles
                    .iter()
                    .find(|p| &p.id == profile_id)
                    .and_then(|p| p.content_settings.as_ref())
                    .map(|cs| {
                        let catalog_weights = cs.to_catalog_weights();
                        Effects::one(save_profile_catalog_weights::<E>(
                            auth_key,
                            profile_id.clone(),
                            catalog_weights,
                        ))
                        .unchanged()
                    })
            })
            .unwrap_or_else(|| Effects::none().unchanged())
    }

    /// Lower the amount of requests to the API
    fn should_fetch_profiles(&self) -> bool {
        if self.profiles.is_empty() {
            return false;
        }
        if self.profiles.len() == 1 && self.profiles.iter().all(|p| p.is_master == Some(true)) {
            return false;
        }

        self.profiles.iter().any(|p| {
            p.is_master != Some(true)
                && match &p.addons {
                    None => true,
                    Some(addons) => addons.is_empty(),
                }
        })
    }
}

impl<E: Env + 'static> UpdateWithCtx<E> for ProfilesManager {
    fn update(&mut self, msg: &Msg, ctx: &Ctx) -> Effects {
        match msg {
            Msg::Action(Action::ProfilesManager(ActionProfilesManager::SwitchProfile {
                profile_id,
                pin,
            })) => {
                match (&ctx.profile.master_key, profile_id) {
                    // Switch to any profile (from master or from another profile)
                    (master_key_opt, Some(pid)) => {
                        // Get the master key: either stored or current auth_key if we're master
                        let master_key = match master_key_opt {
                            Some(mk) => mk,
                            None => match ctx.profile.auth_key() {
                                Some(auth_key) => auth_key,
                                None => {
                                    return Effects::msg(Msg::Event(Event::Error {
                                        error: CtxError::from(OtherError::UserNotLoggedIn),
                                        source: Box::new(Event::Error {
                                            error: CtxError::from(OtherError::UserNotLoggedIn),
                                            source: Box::new(Event::UserPushedToAPI {
                                                uid: ctx.profile.uid(),
                                            }),
                                        }),
                                    }))
                                    .unchanged();
                                }
                            },
                        };

                        Effects::one(authenticate_profile::<E>(
                            master_key,
                            pid.to_owned(),
                            pin.to_owned().unwrap_or_default(),
                            Some(master_key.to_owned()),
                        ))
                        .unchanged()
                    }
                    // Switch back to master account from profile
                    (Some(master_key), None) => Effects::one(switch_to_master_account::<E>(
                        master_key,
                        pin.to_owned().unwrap_or_default(),
                    ))
                    .unchanged(),
                    _ => Effects::msg(Msg::Event(Event::Error {
                        error: CtxError::from(OtherError::UserNotLoggedIn),
                        source: Box::new(Event::Error {
                            error: CtxError::from(OtherError::UserNotLoggedIn),
                            source: Box::new(Event::UserPushedToAPI {
                                uid: ctx.profile.uid(),
                            }),
                        }),
                    }))
                    .unchanged(),
                }
            }
            Msg::Action(Action::ProfilesManager(ActionProfilesManager::CreateProfile {
                name,
                clone_addons,
                pin,
                can_manage_addons,
                avatar,
            })) => match ctx.profile.auth_key() {
                Some(auth_key) => Effects::one(create_profile_api::<E>(
                    auth_key,
                    name.to_owned(),
                    *clone_addons,
                    pin.to_owned(),
                    *can_manage_addons,
                    *avatar,
                )),
                _ => Effects::msg(Msg::Event(Event::Error {
                    error: CtxError::from(OtherError::UserNotLoggedIn),
                    source: Box::new(Event::UserPushedToAPI {
                        uid: ctx.profile.uid(),
                    }),
                }))
                .unchanged(),
            },
            Msg::Action(Action::ProfilesManager(ActionProfilesManager::UpdateProfile {
                profile_id,
                name,
                pin,
                can_manage_addons,
                avatar,
            })) => match ctx.profile.auth_key() {
                Some(auth_key) => Effects::one(update_profile_api::<E>(
                    auth_key,
                    profile_id.to_owned(),
                    name.to_owned(),
                    pin.to_owned(),
                    *can_manage_addons,
                    *avatar,
                )),
                _ => Effects::msg(Msg::Event(Event::Error {
                    error: CtxError::from(OtherError::UserNotLoggedIn),
                    source: Box::new(Event::UserPushedToAPI {
                        uid: ctx.profile.uid(),
                    }),
                }))
                .unchanged(),
            },

            Msg::Action(Action::ProfilesManager(ActionProfilesManager::DeleteProfile {
                profile_id,
            })) => match ctx.profile.auth_key() {
                Some(auth_key) => {
                    Effects::one(delete_profile_api::<E>(auth_key, profile_id.to_owned()))
                }
                _ => Effects::msg(Msg::Event(Event::Error {
                    error: CtxError::from(OtherError::UserNotLoggedIn),
                    source: Box::new(Event::UserPushedToAPI {
                        uid: ctx.profile.uid(),
                    }),
                }))
                .unchanged(),
            },
            Msg::Action(Action::ProfilesManager(
                ActionProfilesManager::InstallAddonForProfile { profile_id, addon },
            )) => {
                if let Some(target) = self.profiles.iter_mut().find(|p| &p.id == profile_id) {
                    let addons = target.addons.get_or_insert_with(Vec::new);
                    if !addons
                        .iter()
                        .any(|a| a.transport_url == addon.transport_url)
                    {
                        addons.push(addon.clone());

                        // Also update content settings for the new addon
                        let content_settings = target.content_settings.get_or_insert_with(|| {
                            ContentSettingsBucket::new(Some(target.id.clone()))
                        });

                        let new_catalogs = generate_content_settings_for_addons(&[addon.clone()]);
                        content_settings.add_new_catalogs_with_weights(new_catalogs);
                    }
                }

                let api_sync = ctx
                    .profile
                    .auth_key()
                    .map(|auth_key| {
                        Effects::one(install_addon_for_profile::<E>(
                            auth_key,
                            profile_id.clone(),
                            addon.clone(),
                        ))
                        .unchanged()
                    })
                    .unwrap_or_else(|| Effects::none().unchanged());

                self.update_profile_data();
                Effects::msg(Msg::Internal(Internal::ProfilesManagerChanged)).join(api_sync)
            }

            Msg::Action(Action::ProfilesManager(
                ActionProfilesManager::UninstallAddonForProfile { profile_id, addon },
            )) => {
                if let Some(target) = self.profiles.iter_mut().find(|p| &p.id == profile_id) {
                    if let Some(addons) = &mut target.addons {
                        addons.retain(|a| a.transport_url != addon.transport_url);
                    }
                    // Remove catalog entries for the uninstalled addon
                    if let Some(content_settings) = &mut target.content_settings {
                        content_settings.remove_catalogs_by_transport_url(&addon.transport_url);
                    }
                }

                let api_sync = ctx
                    .profile
                    .auth_key()
                    .map(|auth_key| {
                        Effects::one(uninstall_addon_for_profile::<E>(
                            auth_key,
                            profile_id.clone(),
                            addon.clone(),
                        ))
                        .unchanged()
                    })
                    .unwrap_or_else(|| Effects::none().unchanged());

                self.update_profile_data();
                Effects::msg(Msg::Internal(Internal::ProfilesManagerChanged)).join(api_sync)
            }

            // Content settings updates
            Msg::Action(Action::ProfilesManager(
                ActionProfilesManager::UpdateContentSettingsForProfile {
                    profile_id,
                    catalog_weights,
                },
            )) => {
                if let Some(target) = self.profiles.iter_mut().find(|p| &p.id == profile_id) {
                    if let Some(content_settings) = &mut target.content_settings {
                        content_settings.update_from_catalog_weights(catalog_weights.clone());
                    }
                }

                let api_sync = ctx
                    .profile
                    .auth_key()
                    .map(|auth_key| {
                        Effects::one(save_profile_catalog_weights::<E>(
                            auth_key,
                            profile_id.clone(),
                            catalog_weights.clone(),
                        ))
                        .unchanged()
                    })
                    .unwrap_or_else(|| Effects::none().unchanged());

                self.update_profile_data();
                Effects::msg(Msg::Internal(Internal::ProfilesManagerChanged)).join(api_sync)
            }

            Msg::Action(Action::ProfilesManager(
                ActionProfilesManager::UpdateContentPositionForProfile {
                    profile_id,
                    key,
                    position,
                },
            )) => {
                self.update_content_position(profile_id, key, *position);
                let api_sync = self.sync_catalog_weights_to_api::<E>(&ctx.profile, profile_id);
                self.update_profile_data();
                Effects::msg(Msg::Internal(Internal::ProfilesManagerChanged)).join(api_sync)
            }

            Msg::Action(Action::ProfilesManager(
                ActionProfilesManager::UpdateContentVisibilityForProfile {
                    profile_id,
                    key,
                    state,
                },
            )) => {
                if let Some(target) = self.profiles.iter_mut().find(|p| &p.id == profile_id) {
                    if let Some(content_settings) = &mut target.content_settings {
                        content_settings.modify(key, |item| {
                            item.hidden = !state;
                        });
                    }
                }
                let api_sync = self.sync_catalog_weights_to_api::<E>(&ctx.profile, profile_id);
                self.update_profile_data();
                Effects::msg(Msg::Internal(Internal::ProfilesManagerChanged)).join(api_sync)
            }

            Msg::Action(Action::ProfilesManager(
                ActionProfilesManager::UpdateContentTitleForProfile {
                    profile_id,
                    key,
                    title,
                },
            )) => {
                if let Some(target) = self.profiles.iter_mut().find(|p| &p.id == profile_id) {
                    if let Some(content_settings) = &mut target.content_settings {
                        content_settings.modify(key, |item| {
                            item.title = title.clone();
                        });
                    }
                }
                let api_sync = self.sync_catalog_weights_to_api::<E>(&ctx.profile, profile_id);
                self.update_profile_data();
                Effects::msg(Msg::Internal(Internal::ProfilesManagerChanged)).join(api_sync)
            }
            Msg::Internal(Internal::Logout(_)) => {
                self.profiles.clear();
                self.selected = None;
                self.update_profile_data();
                Effects::msg(Msg::Internal(Internal::ProfilesManagerChanged))
            }

            Msg::Internal(Internal::ProfileSwitched { auth, .. }) => {
                self.profiles = build_profiles_from_user(&auth.user, &auth.user.id);
                self.update_profile_data();
                Effects::msg(Msg::Internal(Internal::ProfilesManagerChanged))
            }

            Msg::Internal(Internal::CtxAuthResult(auth_request, result)) => {
                match (&ctx.status, result) {
                    (CtxStatus::Loading(loading_auth_request), Ok(auth_response))
                        if loading_auth_request == auth_request =>
                    {
                        self.profiles = build_profiles_from_user(
                            &auth_response.auth.user,
                            &auth_response.auth.user.id,
                        );
                        self.update_profile_data();
                        Effects::msg(Msg::Internal(Internal::ProfilesManagerChanged))
                    }
                    _ => Effects::none().unchanged(),
                }
            }

            Msg::Internal(Internal::ProfileChanged) => {
                if let Some(auth) = &ctx.profile.auth {
                    let new_profiles = build_profiles_from_user(&auth.user, &auth.user.id);
                    if self.profiles != new_profiles {
                        for new_profile in &new_profiles {
                            if let Some(existing) =
                                self.profiles.iter_mut().find(|p| p.id == new_profile.id)
                            {
                                existing.name = new_profile.name.clone();
                                existing.has_pin = new_profile.has_pin;
                                existing.can_manage_addons = new_profile.can_manage_addons;
                                existing.avatar = new_profile.avatar;
                                existing.is_master = new_profile.is_master;
                                existing.selected = new_profile.selected;
                            }
                        }
                        self.profiles
                            .retain(|p| new_profiles.iter().any(|np| np.id == p.id));
                        for new_profile in new_profiles {
                            if !self.profiles.iter().any(|p| p.id == new_profile.id) {
                                self.profiles.push(new_profile);
                            }
                        }
                        self.update_profile_data();
                        Effects::msg(Msg::Internal(Internal::ProfilesManagerChanged))
                    } else {
                        Effects::none().unchanged()
                    }
                } else {
                    if !self.profiles.is_empty() {
                        self.profiles.clear();
                        self.update_profile_data();
                        Effects::msg(Msg::Internal(Internal::ProfilesManagerChanged))
                    } else {
                        Effects::none().unchanged()
                    }
                }
            }

            Msg::Internal(Internal::ProfilesAddonsResult(_request, result)) => match result {
                Ok(response) => {
                    for (profile_id_str, profile_data) in &response.profiles {
                        if let Some(profile) =
                            self.profiles.iter_mut().find(|p| p.id.0 == *profile_id_str)
                        {
                            profile.addons = Some(profile_data.addons.clone());

                            let mut content_settings =
                                ContentSettingsBucket::new(Some(profile.id.clone()));
                            let new_catalogs =
                                generate_content_settings_for_addons(&profile_data.addons);
                            content_settings.add_new_catalogs_with_weights(new_catalogs);

                            if let Some(ref catalog_weights) = profile_data.catalog_weights {
                                content_settings
                                    .update_from_catalog_weights(catalog_weights.clone());
                            }

                            profile.content_settings = Some(content_settings);
                        }
                    }

                    self.update_profile_data();
                    Effects::msg(Msg::Internal(Internal::ProfilesManagerChanged))
                }
                Err(error) => Effects::msg(Msg::Event(Event::Error {
                    error: error.to_owned(),
                    source: Box::new(Event::UserPushedToAPI {
                        uid: ctx.profile.uid(),
                    }),
                }))
                .unchanged(),
            },

            Msg::Internal(Internal::ProfileModificationResult { request, result }) => {
                // first update before ctx update
                if let Ok(user) = result {
                    let current_user_id = ctx.profile.uid().unwrap_or_else(|| user.id.clone());
                    let new_profiles = build_profiles_from_user(user, &current_user_id);
                    for new_profile in &new_profiles {
                        if let Some(existing) =
                            self.profiles.iter_mut().find(|p| p.id == new_profile.id)
                        {
                            existing.name = new_profile.name.clone();
                            existing.has_pin = new_profile.has_pin;
                            existing.can_manage_addons = new_profile.can_manage_addons;
                            existing.avatar = new_profile.avatar;
                            existing.is_master = new_profile.is_master;
                            existing.selected = new_profile.selected;
                        } else {
                            self.profiles.push(new_profile.clone());
                        }
                    }
                    self.profiles
                        .retain(|p| new_profiles.iter().any(|np| np.id == p.id));
                    self.update_profile_data();
                }

                let update_user_msg = Msg::Internal(Internal::UserAPIResult {
                    request: request.clone(),
                    result: result.clone(),
                    overwritten: false,
                });

                // always fetch after profile modification
                let fetch_effect = ctx
                    .profile
                    .auth_key()
                    .map(|auth_key| Effects::one(fetch_all_profiles_data::<E>(auth_key)))
                    .unwrap_or_else(|| Effects::none().unchanged());

                Effects::msg(update_user_msg)
                    .join(Effects::msg(Msg::Internal(
                        Internal::ProfilesManagerChanged,
                    )))
                    .join(fetch_effect)
            }
            Msg::Action(Action::Load(ActionLoad::ProfilesManager(selected))) => {
                if self.profiles.is_empty() {
                    if let Some(auth) = &ctx.profile.auth {
                        self.profiles = build_profiles_from_user(&auth.user, &auth.user.id);
                    }
                }
                let selected_effects = eq_update(&mut self.selected, selected.clone());
                self.update_profile_data();

                let fetch_effects = if self.should_fetch_profiles() {
                    ctx.profile
                        .auth_key()
                        .map(|auth_key| Effects::one(fetch_all_profiles_data::<E>(auth_key)))
                        .unwrap_or_else(|| Effects::none().unchanged())
                } else {
                    Effects::none().unchanged()
                };

                selected_effects.join(fetch_effects)
            }

            Msg::Action(Action::Unload) => {
                let selected_effects = eq_update(&mut self.selected, None);
                self.clear();
                self.update_profile_data();
                selected_effects
            }
            Msg::Action(Action::ProfilesManager(ActionProfilesManager::ProfileSelected {
                profile_id,
            })) => {
                let next_selected = Some(Selected {
                    profile_id: profile_id.clone(),
                });
                let selected_effects = eq_update(&mut self.selected, next_selected);
                self.update_profile_data();
                selected_effects
            }

            _ => Effects::none().unchanged(),
        }
    }
}

fn build_profiles_from_user(user: &User, current_user_id: &UserId) -> Vec<UserProfile> {
    let user_profiles_map = match &user.premium_prefs {
        Some(prefs) => match &prefs.user_profiles {
            Some(profiles) => profiles,
            None => return vec![],
        },
        None => return vec![],
    };

    let master_id_ref: &UserId = match &user.parent_id {
        Some(parent) => parent,
        None => &user.id,
    };

    let mut profiles: Vec<UserProfile> = user_profiles_map
        .iter()
        .map(|(id_str, profile_data): (&String, &ProfileData)| {
            let profile_id = UserId(id_str.clone());
            let is_selected = profile_id.as_ref() == current_user_id.as_ref();
            let is_master = profile_id.as_ref() == master_id_ref.as_ref();

            UserProfile {
                id: profile_id.clone(),
                name: profile_data
                    .name
                    .clone()
                    .unwrap_or_else(|| "Profile".to_string()),
                has_pin: profile_data.has_pin.unwrap_or(false),
                can_manage_addons: profile_data.can_manage_addons.unwrap_or(true),
                avatar: profile_data.avatar.clone(),
                is_master: Some(is_master),
                selected: Some(is_selected),
                addons: None,
                content_settings: None,
            }
        })
        .collect();

    // Sort: master first, then by ID
    profiles.sort_by(|a, b| {
        if a.is_master == Some(true) {
            return std::cmp::Ordering::Less;
        }
        if b.is_master == Some(true) {
            return std::cmp::Ordering::Greater;
        }
        a.id.0.cmp(&b.id.0)
    });

    profiles
}

fn build_content_settings_items(
    bucket: &ContentSettingsBucket,
    profile: &UserProfile,
) -> Vec<ContentSettingsItem> {
    bucket
        .items
        .iter()
        .filter_map(|(key, settings)| {
            let addon = profile
                .addons
                .as_ref()
                .and_then(|addons| addons.iter().find(|a| a.transport_url == key.transport_url))
                .cloned();

            match addon {
                Some(addon) => {
                    let catalog = match (&key.id, &key.r#type) {
                        (Some(id), Some(r#type)) => {
                            addon.manifest.find_catalog(id, r#type).cloned()
                        }
                        _ => None,
                    };

                    Some(ContentSettingsItem {
                        key: key.clone(),
                        title: settings.title.clone(),
                        position: settings.position,
                        hidden: settings.hidden,
                        group: settings.group.to_string(),
                        addon: Some(addon),
                        catalog,
                    })
                }
                None => None,
            }
        })
        .sorted_by(|a, b| a.group.cmp(&b.group).then(a.position.cmp(&b.position)))
        .collect()
}

fn authenticate_profile<E: Env + 'static>(
    auth_key: &AuthKey,
    profile_id: UserId,
    pin: String,
    master_key: Option<AuthKey>,
) -> Effect {
    let request = APIRequest::AuthenticateProfile {
        auth_key: auth_key.to_owned(),
        profile_id,
        pin,
    };
    EffectFuture::Concurrent(
        fetch_api::<E, _, _, AuthenticateProfileResponse>(&request)
            .map_err(CtxError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => future::ok(result),
                APIResult::Err(error) => future::err(CtxError::from(error)),
            })
            .map(
                move |result: Result<AuthenticateProfileResponse, CtxError>| match result {
                    Ok(response) => Msg::Internal(Internal::ProfileSwitched {
                        auth: Auth {
                            key: response.auth_key,
                            user: response.user,
                        },
                        master_key,
                    }),
                    Err(error) => Msg::Event(Event::Error {
                        error,
                        source: Box::new(Event::Error {
                            error: CtxError::from(OtherError::UserNotLoggedIn),
                            source: Box::new(Event::UserPushedToAPI { uid: None }),
                        }),
                    }),
                },
            )
            .boxed_env(),
    )
    .into()
}

fn switch_to_master_account<E: Env + 'static>(master_key: &AuthKey, pin: String) -> Effect {
    let master_key_clone = master_key.to_owned();
    let request_user = APIRequest::GetUser {
        auth_key: master_key.to_owned(),
    };

    EffectFuture::Concurrent(
        fetch_api::<E, _, _, User>(&request_user)
            .map_err(CtxError::from)
            .and_then(|result| match result {
                APIResult::Ok(user) => future::ok(user),
                APIResult::Err(error) => future::err(CtxError::from(error)),
            })
            .and_then(move |user| {
                // Get the master profile ID from the user
                let master_id = user.parent_id.clone().unwrap_or_else(|| user.id.clone());

                // Authenticate the master profile with PIN
                let auth_request = APIRequest::AuthenticateProfile {
                    auth_key: master_key_clone.clone(),
                    profile_id: master_id,
                    pin,
                };

                fetch_api::<E, _, _, AuthenticateProfileResponse>(&auth_request)
                    .map_err(CtxError::from)
                    .and_then(|result| match result {
                        APIResult::Ok(response) => future::ok(response),
                        APIResult::Err(error) => future::err(CtxError::from(error)),
                    })
            })
            .map(move |result| match result {
                Ok(response) => Msg::Internal(Internal::ProfileSwitched {
                    auth: Auth {
                        key: response.auth_key,
                        user: response.user,
                    },
                    master_key: None, // Clear master_key when switching back to master
                }),
                Err(error) => Msg::Event(Event::Error {
                    error,
                    source: Box::new(Event::Error {
                        error: CtxError::from(OtherError::UserNotLoggedIn),
                        source: Box::new(Event::UserPushedToAPI { uid: None }),
                    }),
                }),
            })
            .boxed_env(),
    )
    .into()
}

fn create_profile_api<E: Env + 'static>(
    auth_key: &AuthKey,
    name: Option<String>,
    clone_addons: bool,
    pin: Option<String>,
    can_manage_addons: Option<bool>,
    avatar: Option<i32>,
) -> Effect {
    let create_request = APIRequest::CreateProfile {
        auth_key: auth_key.to_owned(),
        name,
        clone_addons,
        pin,
        can_manage_addons,
        avatar,
    };
    let get_user_request = APIRequest::GetUser {
        auth_key: auth_key.to_owned(),
    };
    let get_user_request_for_fetch = get_user_request.clone();
    EffectFuture::Concurrent(
        fetch_api::<E, _, _, SuccessResponse>(&create_request)
            .map_err(CtxError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => futures::future::ok(result),
                APIResult::Err(error) => futures::future::err(CtxError::from(error)),
            })
            .and_then(move |_| {
                fetch_api::<E, _, _, _>(&get_user_request_for_fetch)
                    .map_err(CtxError::from)
                    .and_then(|result| match result {
                        APIResult::Ok(result) => futures::future::ok(result),
                        APIResult::Err(error) => futures::future::err(CtxError::from(error)),
                    })
            })
            .map(move |result| {
                Msg::Internal(Internal::ProfileModificationResult {
                    request: get_user_request,
                    result,
                })
            })
            .boxed_env(),
    )
    .into()
}

fn update_profile_api<E: Env + 'static>(
    auth_key: &AuthKey,
    profile_id: UserId,
    name: Option<String>,
    pin: Option<String>,
    can_manage_addons: Option<bool>,
    avatar: Option<i32>,
) -> Effect {
    let update_request = APIRequest::UpdateProfile {
        auth_key: auth_key.to_owned(),
        profile_id,
        name,
        pin,
        can_manage_addons,
        avatar,
    };
    let get_user_request = APIRequest::GetUser {
        auth_key: auth_key.to_owned(),
    };
    let get_user_request_for_fetch = get_user_request.clone();
    EffectFuture::Concurrent(
        fetch_api::<E, _, _, SuccessResponse>(&update_request)
            .map_err(CtxError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => futures::future::ok(result),
                APIResult::Err(error) => futures::future::err(CtxError::from(error)),
            })
            .and_then(move |_| {
                fetch_api::<E, _, _, _>(&get_user_request_for_fetch)
                    .map_err(CtxError::from)
                    .and_then(|result| match result {
                        APIResult::Ok(result) => futures::future::ok(result),
                        APIResult::Err(error) => futures::future::err(CtxError::from(error)),
                    })
            })
            .map(move |result| {
                Msg::Internal(Internal::ProfileModificationResult {
                    request: get_user_request,
                    result,
                })
            })
            .boxed_env(),
    )
    .into()
}

fn delete_profile_api<E: Env + 'static>(auth_key: &AuthKey, profile_id: UserId) -> Effect {
    let delete_request = APIRequest::DeleteProfile {
        auth_key: auth_key.to_owned(),
        profile_id,
    };
    let get_user_request = APIRequest::GetUser {
        auth_key: auth_key.to_owned(),
    };
    let get_user_request_for_fetch = get_user_request.clone();
    EffectFuture::Concurrent(
        fetch_api::<E, _, _, SuccessResponse>(&delete_request)
            .map_err(CtxError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => futures::future::ok(result),
                APIResult::Err(error) => futures::future::err(CtxError::from(error)),
            })
            .and_then(move |_| {
                fetch_api::<E, _, _, _>(&get_user_request_for_fetch)
                    .map_err(CtxError::from)
                    .and_then(|result| match result {
                        APIResult::Ok(result) => futures::future::ok(result),
                        APIResult::Err(error) => futures::future::err(CtxError::from(error)),
                    })
            })
            .map(move |result| {
                Msg::Internal(Internal::ProfileModificationResult {
                    request: get_user_request,
                    result,
                })
            })
            .boxed_env(),
    )
    .into()
}

fn fetch_all_profiles_data<E: Env + 'static>(auth_key: &AuthKey) -> Effect {
    let request = APIRequest::GetProfilesAddons {
        auth_key: auth_key.to_owned(),
    };
    let request_for_msg = request.clone();

    EffectFuture::Concurrent(
        fetch_api::<E, _, _, ProfilesAddonsResponse>(&request)
            .map_err(CtxError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => futures::future::ok(result),
                APIResult::Err(error) => futures::future::err(CtxError::from(error)),
            })
            .map(move |result| {
                Msg::Internal(Internal::ProfilesAddonsResult(request_for_msg, result))
            })
            .boxed_env(),
    )
    .into()
}

fn save_profile_catalog_weights<E: Env + 'static>(
    auth_key: &AuthKey,
    profile_id: UserId,
    catalog_weights: CatalogWeights,
) -> Effect {
    let request = APIRequest::SaveProfileCatalogWeights {
        auth_key: auth_key.to_owned(),
        profile_id,
        catalog_weights,
    };

    EffectFuture::Concurrent(
        fetch_api::<E, _, _, SuccessResponse>(&request)
            .map_err(CtxError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => futures::future::ok(result),
                APIResult::Err(error) => futures::future::err(CtxError::from(error)),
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

fn generate_content_settings_for_addons(
    addons: &[Descriptor],
) -> HashMap<ContentSettingsKey, ContentSettings> {
    let mut new_catalogs = HashMap::new();

    let board_catalogs = addons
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
        .enumerate();

    for (position, (descriptor, manifest_catalog)) in board_catalogs {
        let key =
            ContentSettingsKey::from((&ContentSettingsGroup::Board, descriptor, manifest_catalog));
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

    let search_catalogs = addons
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
        .enumerate();

    for (position, (descriptor, manifest_catalog)) in search_catalogs {
        let key =
            ContentSettingsKey::from((&ContentSettingsGroup::Search, descriptor, manifest_catalog));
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

    // Build Streams group catalogs
    let stream_catalogs = addons
        .iter()
        .filter(|descriptor| {
            descriptor
                .manifest
                .resources
                .iter()
                .any(|resource| resource.name() == STREAM_RESOURCE_NAME)
        })
        .enumerate();

    for (position, descriptor) in stream_catalogs {
        let key = ContentSettingsKey::from((&ContentSettingsGroup::Streams, descriptor));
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
fn install_addon_for_profile<E: Env + 'static>(
    auth_key: &AuthKey,
    profile_id: UserId,
    addon: Descriptor,
) -> Effect {
    let request = APIRequest::SetProfileAddons {
        auth_key: auth_key.to_owned(),
        profile_id,
        action: AddonAction::AddAddon {
            add_addon: Box::new(addon.clone()),
        },
    };

    EffectFuture::Concurrent(
        fetch_api::<E, _, _, SuccessResponse>(&request)
            .map_err(CtxError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => futures::future::ok(result),
                APIResult::Err(error) => futures::future::err(CtxError::from(error)),
            })
            .map(move |result| match result {
                Ok(_) => Msg::Event(Event::AddonsPushedToAPI {
                    transport_urls: vec![addon.transport_url.to_owned()],
                }),
                Err(error) => Msg::Event(Event::Error {
                    error,
                    source: Box::new(Event::AddonsPushedToAPI {
                        transport_urls: vec![addon.transport_url.to_owned()],
                    }),
                }),
            })
            .boxed_env(),
    )
    .into()
}

fn uninstall_addon_for_profile<E: Env + 'static>(
    auth_key: &AuthKey,
    profile_id: UserId,
    addon: Descriptor,
) -> Effect {
    let request = APIRequest::SetProfileAddons {
        auth_key: auth_key.to_owned(),
        profile_id,
        action: AddonAction::RemoveAddon {
            remove_addon: addon.transport_url.clone(),
        },
    };

    EffectFuture::Concurrent(
        fetch_api::<E, _, _, SuccessResponse>(&request)
            .map_err(CtxError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => futures::future::ok(result),
                APIResult::Err(error) => futures::future::err(CtxError::from(error)),
            })
            .map(move |result| match result {
                Ok(_) => Msg::Event(Event::AddonsPushedToAPI {
                    transport_urls: vec![addon.transport_url.to_owned()],
                }),
                Err(error) => Msg::Event(Event::Error {
                    error,
                    source: Box::new(Event::AddonsPushedToAPI {
                        transport_urls: vec![addon.transport_url.to_owned()],
                    }),
                }),
            })
            .boxed_env(),
    )
    .into()
}
