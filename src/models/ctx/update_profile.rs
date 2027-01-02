use std::collections::HashSet;

use enclose::enclose;
use futures::{future, FutureExt, TryFutureExt};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    constants::{
        OFFICIAL_ADDONS, PROFILE_PIN_STORAGE_KEY, PROFILE_STORAGE_KEY, STREAMING_SERVER_URL,
    },
    models::ctx::{CtxError, CtxStatus, OtherError},
    runtime::{
        msg::{Action, ActionCtx, CtxAuthResponse, Event, Internal, Msg},
        Effect, EffectFuture, Effects, Env, EnvError, EnvFuture, EnvFutureExt, TryEnvFuture,
    },
    types::{
        addon::Descriptor,
        api::{
            fetch_api, APIError, APIRequest, APIResult, AddonAction,
            AddonCollectionRestoreResponse, AuthenticateProfileResponse, CollectionResponse,
            SuccessResponse,
        },
        profile::{Auth, AuthKey, Password, Profile, Settings, User, UserId},
        streams::StreamsBucket,
    },
};

pub fn update_profile<E: Env + 'static>(
    profile: &mut Profile,
    streams: &mut StreamsBucket,
    addons_generation: &mut u64,
    status: &CtxStatus,
    msg: &Msg,
) -> Effects {
    match msg {
        Msg::Internal(Internal::Logout(deleted)) => {
            let (mut settings, mut inactive_settings) =
                profile.settings_for(None, Settings::default());
            // The saved streaming server URLs are reset on logout as well
            settings.streaming_server_url = STREAMING_SERVER_URL.to_owned();
            if let (true, Some(Auth { user, .. })) = (*deleted, &profile.auth) {
                inactive_settings.remove(&user.id.0);
            }
            let next_profile = Profile {
                settings,
                inactive_settings,
                ..Profile::default()
            };
            if *profile != next_profile {
                *profile = next_profile;
                *addons_generation += 1;
                Effects::msg(Msg::Internal(Internal::ProfileChanged))
            } else {
                Effects::none().unchanged()
            }
        }
        Msg::Action(Action::Ctx(ActionCtx::DeleteAccount(password))) => match profile.auth_key() {
            Some(auth_key) => Effects::one(delete_account::<E>(auth_key, password)).unchanged(),
            _ => Effects::msg(Msg::Event(Event::Error {
                error: CtxError::from(OtherError::UserNotLoggedIn),
                source: Box::new(Event::UserAccountDeleted { uid: profile.uid() }),
            }))
            .unchanged(),
        },
        Msg::Action(Action::Ctx(ActionCtx::PushUserToAPI)) => match &profile.auth {
            Some(Auth { key, user }) => {
                Effects::one(push_user_to_api::<E>(user.to_owned(), key)).unchanged()
            }
            _ => Effects::msg(Msg::Event(Event::Error {
                error: CtxError::from(OtherError::UserNotLoggedIn),
                source: Box::new(Event::UserPushedToAPI { uid: profile.uid() }),
            }))
            .unchanged(),
        },
        Msg::Action(Action::Ctx(ActionCtx::PullUserFromAPI {
            token: action_token,
        })) =>
        // the action token will take priority over the profile AuthKey
        {
            match action_token.as_ref().or(profile.auth_key()) {
                Some(auth_key) => {
                    Effects::one(pull_user_from_api::<E>(auth_key, action_token.is_some()))
                        .unchanged()
                }
                _ => Effects::msg(Msg::Event(Event::Error {
                    error: CtxError::from(OtherError::UserNotLoggedIn),
                    source: Box::new(Event::UserPulledFromAPI { uid: profile.uid() }),
                }))
                .unchanged(),
            }
        }
        Msg::Action(Action::Ctx(ActionCtx::PushAddonsToAPI)) => match profile.auth_key() {
            Some(auth_key) => {
                *addons_generation += 1;
                Effects::one(push_addons_to_api::<E>(profile.addons.to_owned(), auth_key))
                    .unchanged()
            }
            _ => Effects::msg(Msg::Event(Event::Error {
                error: CtxError::from(OtherError::UserNotLoggedIn),
                source: Box::new(Event::AddonsPushedToAPI {
                    transport_urls: profile
                        .addons
                        .iter()
                        .map(|addon| &addon.transport_url)
                        .cloned()
                        .collect(),
                }),
            }))
            .unchanged(),
        },
        Msg::Action(Action::Ctx(ActionCtx::PullAddonsFromAPI)) => match profile.auth_key() {
            Some(auth_key) => {
                *addons_generation += 1;
                Effects::one(pull_addons_from_api::<E>(
                    auth_key,
                    *addons_generation,
                    profile.addons.to_owned(),
                ))
                .unchanged()
            }
            _ => {
                let next_addons = profile
                    .addons
                    .iter()
                    .map(|profile_addon| {
                        OFFICIAL_ADDONS
                            .iter()
                            .find(|Descriptor { manifest, .. }| {
                                manifest.id == profile_addon.manifest.id
                                    && manifest.version > profile_addon.manifest.version
                            })
                            .map(|official_addon| Descriptor {
                                transport_url: official_addon.transport_url.to_owned(),
                                manifest: official_addon.manifest.to_owned(),
                                flags: profile_addon.flags.to_owned(),
                            })
                            .unwrap_or_else(|| profile_addon.to_owned())
                    })
                    .collect::<Vec<_>>();
                let prev_transport_urls = profile
                    .addons
                    .iter()
                    .map(|addon| &addon.transport_url)
                    .cloned()
                    .collect::<HashSet<_>>();
                let next_transport_urls = next_addons
                    .iter()
                    .map(|addon| &addon.transport_url)
                    .cloned()
                    .collect::<HashSet<_>>();
                let added_transport_urls = &next_transport_urls - &prev_transport_urls;
                let removed_transport_urls = &prev_transport_urls - &next_transport_urls;
                let transport_urls = added_transport_urls
                    .into_iter()
                    .chain(removed_transport_urls)
                    .collect();
                if profile.addons != next_addons {
                    profile.addons = next_addons;
                    *addons_generation += 1;
                    Effects::msg(Msg::Event(Event::AddonsPulledFromAPI { transport_urls }))
                        .join(Effects::msg(Msg::Internal(Internal::ProfileChanged)))
                } else {
                    Effects::msg(Msg::Event(Event::AddonsPulledFromAPI { transport_urls }))
                        .unchanged()
                }
            }
        },
        Msg::Action(Action::Ctx(ActionCtx::InstallAddon(addon))) => {
            Effects::msg(Msg::Internal(Internal::InstallAddon {
                addon: addon.to_owned(),
                update_all_profiles: false,
            }))
            .unchanged()
        }
        Msg::Action(Action::Ctx(ActionCtx::InstallAddonAllProfiles(addon))) => {
            Effects::msg(Msg::Internal(Internal::InstallAddon {
                addon: addon.to_owned(),
                update_all_profiles: true,
            }))
            .unchanged()
        }
        Msg::Action(Action::Ctx(ActionCtx::UninstallAddon(addon))) => {
            Effects::msg(Msg::Internal(Internal::UninstallAddon {
                addon: addon.to_owned(),
                update_all_profiles: false,
            }))
            .unchanged()
        }
        Msg::Action(Action::Ctx(ActionCtx::UninstallAddonAllProfiles(addon))) => {
            Effects::msg(Msg::Internal(Internal::UninstallAddon {
                addon: addon.to_owned(),
                update_all_profiles: true,
            }))
            .unchanged()
        }

        Msg::Action(Action::Ctx(ActionCtx::UpgradeAddon(addon))) => {
            if profile.addons_locked || !can_manage_addons(profile) {
                return addon_upgrade_error_effects(addon, OtherError::UserAddonsAreLocked);
            }

            if profile.addons.contains(addon) {
                return addon_upgrade_error_effects(addon, OtherError::AddonAlreadyInstalled);
            }
            if addon.manifest.behavior_hints.configuration_required {
                return addon_upgrade_error_effects(addon, OtherError::AddonConfigurationRequired);
            }
            let addon_position = match profile
                .addons
                .iter()
                .map(|addon| &addon.transport_url)
                .position(|transport_url| *transport_url == addon.transport_url)
            {
                Some(addon_position) => addon_position,
                None => return addon_upgrade_error_effects(addon, OtherError::AddonNotInstalled),
            };
            if addon.flags.protected || profile.addons[addon_position].flags.protected {
                return addon_upgrade_error_effects(addon, OtherError::AddonIsProtected);
            }
            addon.clone_into(&mut profile.addons[addon_position]);
            *addons_generation += 1;
            let push_to_api_effects = match profile.auth_key() {
                Some(auth_key) => {
                    Effects::one(push_addons_to_api::<E>(profile.addons.to_owned(), auth_key))
                        .unchanged()
                }
                _ => Effects::none().unchanged(),
            };
            Effects::msg(Msg::Event(Event::AddonUpgraded {
                transport_url: addon.transport_url.to_owned(),
                id: addon.manifest.id.to_owned(),
            }))
            .join(push_to_api_effects)
            .join(Effects::msg(Msg::Internal(Internal::ProfileChanged)))
        }
        Msg::Internal(Internal::UninstallAddon {
            addon,
            update_all_profiles,
        }) => {
            if profile.addons_locked || !can_manage_addons(profile) {
                return addon_uninstall_error_effects(addon, OtherError::UserAddonsAreLocked);
            }

            if *update_all_profiles && !profile.has_feature::<E>(|features| features.profiles > 1) {
                return Effects::msg(Msg::Event(Event::Error {
                    error: CtxError::from(OtherError::PremiumAccessRequired),
                    source: Box::new(Event::AddonUninstalled {
                        transport_url: addon.transport_url.to_owned(),
                        id: addon.manifest.id.to_owned(),
                    }),
                }))
                .unchanged();
            }

            let addon_position = profile
                .addons
                .iter()
                .map(|addon| &addon.transport_url)
                .position(|transport_url| *transport_url == addon.transport_url);
            if let Some(addon_position) = addon_position {
                if !profile.addons[addon_position].flags.protected && !addon.flags.protected {
                    profile.addons.remove(addon_position);
                    *addons_generation += 1;

                    // Remove stream related to this addon from the streams bucket
                    streams
                        .items
                        .retain(|_key, item| item.stream_transport_url != addon.transport_url);

                    let push_to_api_effects = match profile.auth_key() {
                        Some(auth_key) => {
                            if *update_all_profiles {
                                Effects::one(uninstall_addon_all_profiles::<E>(
                                    addon.clone(),
                                    auth_key,
                                ))
                            } else {
                                Effects::one(push_addons_to_api::<E>(
                                    profile.addons.to_owned(),
                                    auth_key,
                                ))
                                .unchanged()
                            }
                        }
                        _ => Effects::none().unchanged(),
                    };
                    Effects::msg(Msg::Event(Event::AddonUninstalled {
                        transport_url: addon.transport_url.to_owned(),
                        id: addon.manifest.id.to_owned(),
                    }))
                    .join(push_to_api_effects)
                    .join(Effects::msg(Msg::Internal(Internal::ProfileChanged)))
                } else {
                    addon_uninstall_error_effects(addon, OtherError::AddonIsProtected)
                }
            } else if *update_all_profiles {
                let push_to_api_effects = match profile.auth_key() {
                    Some(auth_key) => {
                        *addons_generation += 1;
                        Effects::one(uninstall_addon_all_profiles::<E>(addon.clone(), auth_key))
                    }
                    _ => Effects::none(),
                };
                Effects::msg(Msg::Event(Event::AddonUninstalled {
                    transport_url: addon.transport_url.to_owned(),
                    id: addon.manifest.id.to_owned(),
                }))
                .join(push_to_api_effects)
                .join(Effects::msg(Msg::Internal(Internal::ProfileChanged)))
            } else {
                addon_uninstall_error_effects(addon, OtherError::AddonNotInstalled)
            }
        }
        Msg::Action(Action::Ctx(ActionCtx::LogoutTrakt)) => match &mut profile.auth {
            Some(Auth { user, key }) => {
                if user.trakt.is_some() {
                    user.trakt = None;
                    let push_to_api_effects =
                        Effects::one(push_user_to_api::<E>(user.to_owned(), key));

                    Effects::msg(Msg::Event(Event::TraktLoggedOut { uid: profile.uid() }))
                        .join(push_to_api_effects)
                        // first uninstall the trakt addon
                        .join(Effects::msg(Msg::Internal(Internal::UninstallTraktAddon)))
                        .join(Effects::msg(Msg::Internal(Internal::ProfileChanged)))
                } else {
                    Effects::msg(Msg::Event(Event::TraktLoggedOut { uid: profile.uid() }))
                        .unchanged()
                }
            }
            _ => Effects::msg(Msg::Event(Event::Error {
                error: CtxError::from(OtherError::UserNotLoggedIn),
                source: Box::new(Event::TraktLoggedOut { uid: profile.uid() }),
            }))
            .unchanged(),
        },
        Msg::Action(Action::Ctx(ActionCtx::UpdateSettings(settings)))
        | Msg::Internal(Internal::UpdateSettings(settings)) => {
            // The profile lock is shared by all profiles on the device and only the master can change it
            let settings = &match &profile.auth {
                Some(auth) if auth.user.is_profile_user() => Settings {
                    profile_lock_timeout: profile.settings.profile_lock_timeout,
                    ..settings.to_owned()
                },
                _ => settings.to_owned(),
            };
            if !matches!(settings.streaming_server_url.scheme(), "http" | "https") {
                Effects::msg(Msg::Event(Event::Error {
                    error: CtxError::from(OtherError::InvalidStreamingServerUrl),
                    source: Box::new(Event::SettingsUpdated {
                        settings: settings.to_owned(),
                    }),
                }))
                .unchanged()
            } else if profile.settings != *settings {
                settings.clone_into(&mut profile.settings);
                Effects::msg(Msg::Event(Event::SettingsUpdated {
                    settings: settings.to_owned(),
                }))
                .join(Effects::msg(Msg::Internal(Internal::ProfileChanged)))
            } else {
                Effects::msg(Msg::Event(Event::SettingsUpdated {
                    settings: settings.to_owned(),
                }))
                .unchanged()
            }
        }

        Msg::Action(Action::Ctx(ActionCtx::SwitchProfile { profile_id, pin })) => {
            match (&profile.master_key, profile_id) {
                // Switch to any profile (from master or from another profile)
                (master_key_opt, Some(pid)) => {
                    // Get the master key: either stored or current auth_key if we're master
                    let master_key = match master_key_opt {
                        Some(mk) => mk,
                        None => match profile.auth_key() {
                            Some(auth_key) => auth_key,
                            None => {
                                return Effects::msg(Msg::Event(Event::Error {
                                    error: CtxError::from(OtherError::UserNotLoggedIn),
                                    source: Box::new(Event::ProfileSwitched { uid: None }),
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
                        profile.uid().as_ref() == Some(pid),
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
                    source: Box::new(Event::ProfileSwitched { uid: None }),
                }))
                .unchanged(),
            }
        }
        Msg::Action(Action::Ctx(ActionCtx::DeleteServerUrl(url)))
            if profile.settings.streaming_server_url == *url && *url != *STREAMING_SERVER_URL =>
        {
            profile.settings.streaming_server_url = STREAMING_SERVER_URL.to_owned();
            Effects::msg(Msg::Event(Event::SettingsUpdated {
                settings: profile.settings.to_owned(),
            }))
            .join(Effects::msg(Msg::Internal(Internal::ProfileChanged)))
        }
        Msg::Internal(Internal::ProfileChanged) => {
            Effects::one(push_profile_to_storage::<E>(profile)).unchanged()
        }
        Msg::Internal(Internal::ProfileSwitched { auth, master_key }) => {
            let (settings, inactive_settings) =
                profile.settings_for(Some(&auth.user.id), profile.settings.clone());
            let next_profile = Profile {
                auth: Some(auth.to_owned()),
                master_key: master_key.to_owned(),
                addons: vec![],
                addons_locked: false,
                settings,
                inactive_settings,
            };

            if *profile != next_profile {
                *profile = next_profile;
                *addons_generation += 1;
                let save_effect = Effects::msg(Msg::Internal(Internal::ProfileChanged));
                // The switched-to profile has no local addons yet, so there is nothing to restore from
                let addons_effect = Effects::one(pull_addons_from_api::<E>(
                    &auth.key,
                    *addons_generation,
                    vec![],
                ));
                let profile_switched_event = Effects::msg(Msg::Event(Event::ProfileSwitched {
                    uid: Some(auth.user.id.clone()),
                }));
                save_effect.join(addons_effect).join(profile_switched_event)
            } else {
                Effects::msg(Msg::Event(Event::ProfileSwitched {
                    uid: Some(auth.user.id.clone()),
                }))
                .unchanged()
            }
        }
        Msg::Internal(Internal::ActiveProfileDataImported) => match profile.auth_key() {
            Some(auth_key) => {
                *addons_generation += 1;
                Effects::one(pull_addons_from_api::<E>(
                    auth_key,
                    *addons_generation,
                    profile.addons.to_owned(),
                ))
                .unchanged()
            }
            _ => Effects::none().unchanged(),
        },
        Msg::Internal(Internal::InstallAddon {
            addon,
            update_all_profiles,
        }) => {
            if profile.addons_locked || !can_manage_addons(profile) {
                return addon_install_error_effects(addon, OtherError::UserAddonsAreLocked);
            }

            if *update_all_profiles && !profile.has_feature::<E>(|features| features.profiles > 1) {
                return Effects::msg(Msg::Event(Event::Error {
                    error: CtxError::from(OtherError::PremiumAccessRequired),
                    source: Box::new(Event::AddonInstalled {
                        transport_url: addon.transport_url.to_owned(),
                        id: addon.manifest.id.to_owned(),
                    }),
                }))
                .unchanged();
            }

            if !profile.addons.contains(addon) {
                if !addon.manifest.behavior_hints.configuration_required {
                    let addon_position = profile
                        .addons
                        .iter()
                        .map(|addon| &addon.transport_url)
                        .position(|transport_url| *transport_url == addon.transport_url);
                    if let Some(addon_position) = addon_position {
                        addon.clone_into(&mut profile.addons[addon_position]);
                    } else {
                        profile.addons.push(addon.to_owned());
                    };
                    *addons_generation += 1;
                    let push_to_api_effects = match profile.auth_key() {
                        Some(auth_key) => {
                            if *update_all_profiles {
                                Effects::one(install_addon_all_profiles::<E>(
                                    addon.clone(),
                                    auth_key,
                                ))
                            } else {
                                Effects::one(push_addons_to_api::<E>(
                                    profile.addons.to_owned(),
                                    auth_key,
                                ))
                                .unchanged()
                            }
                        }
                        _ => Effects::none().unchanged(),
                    };
                    Effects::msg(Msg::Event(Event::AddonInstalled {
                        transport_url: addon.transport_url.to_owned(),
                        id: addon.manifest.id.to_owned(),
                    }))
                    .join(push_to_api_effects)
                    .join(Effects::msg(Msg::Internal(Internal::ProfileChanged)))
                } else {
                    addon_install_error_effects(addon, OtherError::AddonConfigurationRequired)
                }
            } else if *update_all_profiles {
                let push_to_api_effects = match profile.auth_key() {
                    Some(auth_key) => {
                        *addons_generation += 1;
                        Effects::one(install_addon_all_profiles::<E>(addon.clone(), auth_key))
                    }
                    _ => Effects::none(),
                };
                Effects::msg(Msg::Event(Event::AddonInstalled {
                    transport_url: addon.transport_url.to_owned(),
                    id: addon.manifest.id.to_owned(),
                }))
                .join(push_to_api_effects)
                .join(Effects::msg(Msg::Internal(Internal::ProfileChanged)))
            } else {
                addon_install_error_effects(addon, OtherError::AddonAlreadyInstalled)
            }
        }
        Msg::Internal(Internal::CtxAuthResult(auth_request, result)) => match (status, result) {
            (
                CtxStatus::Loading(loading_auth_request),
                Ok(CtxAuthResponse {
                    auth,
                    addons_result,
                    ..
                }),
            ) if loading_auth_request == auth_request => {
                *addons_generation += 1;
                let (mut settings, inactive_settings) =
                    profile.settings_for(Some(&auth.user.id), Settings::default());
                // The saved streaming server URLs are reset on login as well
                settings.streaming_server_url = STREAMING_SERVER_URL.to_owned();
                let next_profile = Profile {
                    master_key: None,
                    auth: Some(auth.to_owned()),
                    addons: addons_result.to_owned().unwrap_or(OFFICIAL_ADDONS.clone()),
                    addons_locked: addons_result.is_err(),
                    settings,
                    inactive_settings,
                };
                if *profile != next_profile {
                    *profile = next_profile;
                    Effects::msg(Msg::Internal(Internal::ProfileChanged))
                } else {
                    Effects::none().unchanged()
                }
            }
            _ => Effects::none().unchanged(),
        },
        Msg::Internal(Internal::AddonsAPIResult {
            auth_key,
            generation,
            result,
        }) if profile.auth_key() == Some(auth_key) && *addons_generation == *generation => {
            let profile_effects = match result {
                Ok(addons) => {
                    let prev_transport_urls = profile
                        .addons
                        .iter()
                        .map(|addon| &addon.transport_url)
                        .cloned()
                        .collect::<HashSet<_>>();
                    let next_transport_urls = addons
                        .iter()
                        .map(|addon| &addon.transport_url)
                        .cloned()
                        .collect::<HashSet<_>>();
                    let added_transport_urls = &next_transport_urls - &prev_transport_urls;
                    let removed_transport_urls = &prev_transport_urls - &next_transport_urls;
                    let transport_urls = added_transport_urls
                        .into_iter()
                        .chain(removed_transport_urls)
                        .collect();
                    let profile_changed_effects = if profile.addons != *addons {
                        addons.clone_into(&mut profile.addons);

                        Effects::msg(Msg::Internal(Internal::ProfileChanged))
                    } else {
                        Effects::none().unchanged()
                    };

                    Effects::msg(Msg::Event(Event::AddonsPulledFromAPI { transport_urls }))
                        .join(profile_changed_effects)
                }
                Err(error) => Effects::msg(Msg::Event(Event::Error {
                    error: error.to_owned(),
                    source: Box::new(Event::AddonsPulledFromAPI {
                        transport_urls: Default::default(),
                    }),
                }))
                .unchanged(),
            };

            // on successful AddonsApi result, unlock the addons if they have been locked
            // on failed AddonsApi result, lock the addons
            profile.addons_locked = result.is_err();
            let addons_locked_event = Event::UserAddonsLocked {
                addons_locked: profile.addons_locked,
            };
            let addons_locked_effects = Effects::msg(Msg::Event(addons_locked_event)).unchanged();

            addons_locked_effects.join(profile_effects)
        }
        Msg::Internal(Internal::AddonsAPIResult { auth_key, .. })
            if profile.auth_key() == Some(auth_key) =>
        {
            Effects::msg(Msg::Event(Event::AddonsPulledFromAPI {
                transport_urls: vec![],
            }))
            .unchanged()
        }
        Msg::Internal(Internal::UserAPIResult {
            request: APIRequest::GetUser { auth_key },
            result,
            overwritten,
        }) if *overwritten || profile.auth_key() == Some(auth_key) => match result {
            Ok(user) if *overwritten && profile.uid().as_ref() != Some(&user.id) => {
                // Keep the current settings when there is no slot, tvOS restores them before the token login
                (profile.settings, profile.inactive_settings) =
                    profile.settings_for(Some(&user.id), profile.settings.clone());
                *addons_generation += 1;
                profile.auth = Some(Auth {
                    key: auth_key.to_owned(),
                    user: user.to_owned(),
                });
                Effects::msg(Msg::Event(Event::UserPulledFromAPI { uid: profile.uid() }))
                    .join(Effects::msg(Msg::Internal(Internal::ProfileChanged)))
            }
            Ok(user) => match &mut profile.auth {
                Some(auth) if auth.user != *user => {
                    let user_profiles = |user: &User| {
                        user.premium_prefs
                            .as_ref()
                            .and_then(|prefs| prefs.user_profiles.to_owned())
                    };
                    if let (Some(previous), Some(current)) =
                        (user_profiles(&auth.user), user_profiles(user))
                    {
                        profile.inactive_settings.retain(|uid, _| {
                            !previous.contains_key(uid) || current.contains_key(uid)
                        });
                    }
                    user.clone_into(&mut auth.user);
                    Effects::msg(Msg::Event(Event::UserPulledFromAPI { uid: profile.uid() }))
                        .join(Effects::msg(Msg::Internal(Internal::ProfileChanged)))
                }
                _ => {
                    let effects =
                        Effects::msg(Msg::Event(Event::UserPulledFromAPI { uid: profile.uid() }));
                    if *overwritten {
                        if profile.auth_key() != Some(auth_key) {
                            *addons_generation += 1;
                        }
                        profile.auth = Some(Auth {
                            key: auth_key.clone(),
                            user: user.clone(),
                        });

                        effects.join(Effects::msg(Msg::Internal(Internal::ProfileChanged)))
                    } else {
                        effects.unchanged()
                    }
                }
            },
            Err(error) => {
                let session_expired_effects = match error {
                    CtxError::API(APIError { code, .. }) if *code == 1 => {
                        Effects::msg(Msg::Internal(Internal::Logout(false))).unchanged()
                    }
                    _ => Effects::none().unchanged(),
                };
                Effects::msg(Msg::Event(Event::Error {
                    error: error.to_owned(),
                    source: Box::new(Event::UserPulledFromAPI { uid: profile.uid() }),
                }))
                .unchanged()
                .join(session_expired_effects)
            }
        },
        Msg::Internal(Internal::DeleteAccountAPIResult(
            APIRequest::DeleteAccount { auth_key, .. },
            result,
        )) if profile.auth_key() == Some(auth_key) => match result {
            Ok(_) => Effects::msg(Msg::Internal(Internal::Logout(true))).unchanged(),
            Err(error) => Effects::msg(Msg::Event(Event::Error {
                error: error.to_owned(),
                source: Box::new(Event::UserAccountDeleted { uid: profile.uid() }),
            }))
            .unchanged(),
        },
        _ => Effects::none().unchanged(),
    }
}

fn can_manage_addons(profile: &Profile) -> bool {
    let Some(Auth { user, .. }) = &profile.auth else {
        return true;
    };
    let current_id = &user.id.0;
    user.premium_prefs
        .as_ref()
        .and_then(|prefs| prefs.user_profiles.as_ref())
        .and_then(|map| map.get(current_id))
        .and_then(|pd| pd.can_manage_addons)
        .unwrap_or(true)
}

fn push_addons_to_api<E: Env + 'static>(addons: Vec<Descriptor>, auth_key: &AuthKey) -> Effect {
    let transport_urls = addons
        .iter()
        .map(|addon| &addon.transport_url)
        .cloned()
        .collect();
    let request = APIRequest::AddonCollectionSet {
        auth_key: auth_key.to_owned(),
        action: AddonAction::SetAddons { addons },
    };
    EffectFuture::Concurrent(
        fetch_api::<E, _, _, SuccessResponse>(&request)
            .map_err(CtxError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => future::ok(result),
                APIResult::Err(error) => future::err(CtxError::from(error)),
            })
            .map(move |result| match result {
                Ok(_) => Msg::Event(Event::AddonsPushedToAPI { transport_urls }),
                Err(error) => Msg::Event(Event::Error {
                    error,
                    source: Box::new(Event::AddonsPushedToAPI { transport_urls }),
                }),
            })
            .boxed_env(),
    )
    .into()
}

fn pull_user_from_api<E: Env + 'static>(auth_key: &AuthKey, overwritten: bool) -> Effect {
    let request = APIRequest::GetUser {
        auth_key: auth_key.to_owned(),
    };
    EffectFuture::Concurrent(
        fetch_api::<E, _, _, _>(&request)
            .map_err(CtxError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => future::ok(result),
                APIResult::Err(error) => future::err(CtxError::from(error)),
            })
            .map(move |result| {
                Msg::Internal(Internal::UserAPIResult {
                    request,
                    result,
                    overwritten,
                })
            })
            .boxed_env(),
    )
    .into()
}

fn push_user_to_api<E: Env + 'static>(user: User, auth_key: &AuthKey) -> Effect {
    let uid = Some(user.id.to_owned());
    let request = APIRequest::SaveUser {
        auth_key: auth_key.to_owned(),
        user,
    };
    EffectFuture::Concurrent(
        fetch_api::<E, _, _, SuccessResponse>(&request)
            .map_err(CtxError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => future::ok(result),
                APIResult::Err(error) => future::err(CtxError::from(error)),
            })
            .map(move |result| match result {
                Ok(_) => Msg::Event(Event::UserPushedToAPI { uid }),
                Err(error) => Msg::Event(Event::Error {
                    error,
                    source: Box::new(Event::UserPushedToAPI { uid }),
                }),
            })
            .boxed_env(),
    )
    .into()
}

/// API error code for a collection that references descriptors missing on the server
const ADDONS_NO_DESCRIPTOR_ERROR_CODE: u64 = 20002;

/// Pulls the addon collection.
///
/// If the API can't return it because some of its descriptors are missing on the server
/// (the API then answers with an error on purpose, so that we keep the local addons),
/// we offer the local addons to the API once. The API uses them only to repair the missing
/// entries and never touches the entries it can read, so this can't overwrite changes made
/// on other devices. The local list is never pushed. If anything was repaired, we pull again
/// and the server list replaces the local one; otherwise the original error is returned and
/// the addons stay locked as before.
fn pull_addons_from_api<E: Env + 'static>(
    auth_key: &AuthKey,
    generation: u64,
    local_addons: Vec<Descriptor>,
) -> Effect {
    let auth_key = auth_key.to_owned();
    EffectFuture::Concurrent(
        fetch_addon_collection::<E>(&auth_key)
            .then(enclose!((auth_key) move |result| {
                let missing_descriptors = matches!(
                    &result,
                    Err(CtxError::API(APIError { code, .. })) if *code == ADDONS_NO_DESCRIPTOR_ERROR_CODE
                );
                if !missing_descriptors || local_addons.is_empty() {
                    return future::ready(result).boxed_env();
                }
                restore_addon_descriptors::<E>(&auth_key, local_addons)
                    .then(move |restore_result| match restore_result {
                        Ok(AddonCollectionRestoreResponse { restored, .. }) if restored > 0 => {
                            fetch_addon_collection::<E>(&auth_key)
                        }
                        _ => future::ready(result).boxed_env(),
                    })
                    .boxed_env()
            }))
            .map(move |result| {
                Msg::Internal(Internal::AddonsAPIResult {
                    auth_key,
                    generation,
                    result,
                })
            })
            .boxed_env(),
    )
    .into()
}

fn fetch_addon_collection<E: Env + 'static>(
    auth_key: &AuthKey,
) -> EnvFuture<'static, Result<Vec<Descriptor>, CtxError>> {
    let request = APIRequest::AddonCollectionGet {
        auth_key: auth_key.to_owned(),
        update: true,
    };
    fetch_api::<E, _, _, _>(&request)
        .map_err(CtxError::from)
        .and_then(|result| match result {
            APIResult::Ok(result) => future::ok(result),
            APIResult::Err(error) => future::err(CtxError::from(error)),
        })
        .map_ok(|CollectionResponse { addons, .. }| addons)
        .boxed_env()
}

fn restore_addon_descriptors<E: Env + 'static>(
    auth_key: &AuthKey,
    addons: Vec<Descriptor>,
) -> EnvFuture<'static, Result<AddonCollectionRestoreResponse, CtxError>> {
    let request = APIRequest::AddonCollectionRestore {
        auth_key: auth_key.to_owned(),
        addons,
    };
    fetch_api::<E, _, _, _>(&request)
        .map_err(CtxError::from)
        .and_then(|result| match result {
            APIResult::Ok(result) => future::ok(result),
            APIResult::Err(error) => future::err(CtxError::from(error)),
        })
        .boxed_env()
}

fn push_profile_to_storage<E: Env + 'static>(profile: &Profile) -> Effect {
    let logged_out = profile.auth.is_none();
    EffectFuture::Sequential(
        E::set_storage(PROFILE_STORAGE_KEY, Some(profile))
            .and_then(move |_| {
                if logged_out {
                    E::set_storage::<()>(PROFILE_PIN_STORAGE_KEY, None)
                } else {
                    future::ok(()).boxed_env()
                }
            })
            .map(enclose!((profile.uid() => uid) move |result| match result {
                Ok(_) => Msg::Event(Event::ProfilePushedToStorage { uid }),
                Err(error) => Msg::Event(Event::Error {
                    error: CtxError::from(error),
                    source: Box::new(Event::ProfilePushedToStorage { uid }),
                })
            }))
            .boxed_env(),
    )
    .into()
}

fn delete_account<E: Env + 'static>(auth_key: &AuthKey, password: &Password) -> Effect {
    let request = APIRequest::DeleteAccount {
        auth_key: auth_key.to_owned(),
        password: password.to_owned(),
    };
    EffectFuture::Concurrent(
        fetch_api::<E, _, _, _>(&request)
            .map_err(CtxError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => future::ok(result),
                APIResult::Err(error) => future::err(CtxError::from(error)),
            })
            .map(move |result| Msg::Internal(Internal::DeleteAccountAPIResult(request, result)))
            .boxed_env(),
    )
    .into()
}

fn addon_upgrade_error_effects(addon: &Descriptor, error: OtherError) -> Effects {
    addon_action_error_effects(
        error,
        Event::AddonUpgraded {
            transport_url: addon.transport_url.to_owned(),
            id: addon.manifest.id.to_owned(),
        },
    )
}

fn addon_uninstall_error_effects(addon: &Descriptor, error: OtherError) -> Effects {
    addon_action_error_effects(
        error,
        Event::AddonUninstalled {
            transport_url: addon.transport_url.to_owned(),
            id: addon.manifest.id.to_owned(),
        },
    )
}

fn addon_install_error_effects(addon: &Descriptor, error: OtherError) -> Effects {
    addon_action_error_effects(
        error,
        Event::AddonInstalled {
            transport_url: addon.transport_url.to_owned(),
            id: addon.manifest.id.to_owned(),
        },
    )
}

fn addon_action_error_effects(error: OtherError, source: Event) -> Effects {
    Effects::msg(Msg::Event(Event::Error {
        error: CtxError::from(error),
        source: Box::new(source),
    }))
    .unchanged()
}

fn authenticate_profile<E: Env + 'static>(
    auth_key: &AuthKey,
    profile_id: UserId,
    pin: String,
    master_key: Option<AuthKey>,
    is_loaded: bool,
) -> Effect {
    let request = APIRequest::AuthenticateProfile {
        auth_key: auth_key.to_owned(),
        profile_id: profile_id.to_owned(),
        pin: pin.to_owned(),
    };
    EffectFuture::Concurrent(
        fetch_api::<E, _, _, AuthenticateProfileResponse>(&request)
            .map_err(CtxError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => future::ok(result),
                APIResult::Err(error) => future::err(CtxError::from(error)),
            })
            .then(move |result| match result {
                Ok(response) => push_profile_pin_to_storage::<E>(&response.user.id, &pin)
                    .map(move |_| {
                        Msg::Internal(Internal::ProfileSwitched {
                            auth: Auth {
                                key: response.auth_key,
                                user: response.user,
                            },
                            master_key,
                        })
                    })
                    .boxed_env(),
                Err(error @ CtxError::Env(EnvError::Fetch(_))) if is_loaded => {
                    unlock_profile_offline::<E>(profile_id, pin, error)
                }
                Err(error) => future::ready(Msg::Event(Event::Error {
                    error,
                    source: Box::new(Event::ProfileSwitched { uid: None }),
                }))
                .boxed_env(),
            })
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
            .and_then(enclose!((pin) move |user| {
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
            }))
            .then(move |result| match result {
                Ok(response) => push_profile_pin_to_storage::<E>(&response.user.id, &pin)
                    .map(move |_| {
                        Msg::Internal(Internal::ProfileSwitched {
                            auth: Auth {
                                key: response.auth_key,
                                user: response.user,
                            },
                            master_key: None, // Clear master_key when switching back to master
                        })
                    })
                    .boxed_env(),
                Err(error) => future::ready(Msg::Event(Event::Error {
                    error,
                    source: Box::new(Event::ProfileSwitched { uid: None }),
                }))
                .boxed_env(),
            })
            .boxed_env(),
    )
    .into()
}

#[derive(Serialize, Deserialize)]
struct ProfilePin {
    uid: UserId,
    hash: String,
}

fn hash_pin(uid: &UserId, pin: &str) -> String {
    hex::encode(Sha256::digest(format!("{}:{pin}", uid.0)))
}

fn push_profile_pin_to_storage<E: Env + 'static>(uid: &UserId, pin: &str) -> TryEnvFuture<()> {
    let profile_pin = (!pin.is_empty()).then(|| ProfilePin {
        uid: uid.to_owned(),
        hash: hash_pin(uid, pin),
    });
    E::set_storage(PROFILE_PIN_STORAGE_KEY, profile_pin.as_ref())
}

fn unlock_profile_offline<E: Env + 'static>(
    uid: UserId,
    pin: String,
    error: CtxError,
) -> EnvFuture<'static, Msg> {
    E::get_storage::<ProfilePin>(PROFILE_PIN_STORAGE_KEY)
        .map(move |result| {
            let error = match result {
                Ok(Some(profile_pin)) if profile_pin.uid == uid => {
                    if profile_pin.hash == hash_pin(&uid, &pin) {
                        return Msg::Event(Event::ProfileSwitched { uid: Some(uid) });
                    }
                    CtxError::from(APIError {
                        message: "Incorrect PIN.".to_owned(),
                        code: 54,
                    })
                }
                _ => error,
            };
            Msg::Event(Event::Error {
                error,
                source: Box::new(Event::ProfileSwitched { uid: None }),
            })
        })
        .boxed_env()
}

fn install_addon_all_profiles<E: Env + 'static>(addon: Descriptor, auth_key: &AuthKey) -> Effect {
    let request = APIRequest::AddonCollectionSet {
        auth_key: auth_key.to_owned(),
        action: AddonAction::AddAddon {
            add_addon: Box::new(addon.clone()),
        },
    };

    EffectFuture::Concurrent(
        fetch_api::<E, _, _, SuccessResponse>(&request)
            .map_err(CtxError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => future::ok(result),
                APIResult::Err(error) => future::err(CtxError::from(error)),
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

fn uninstall_addon_all_profiles<E: Env + 'static>(addon: Descriptor, auth_key: &AuthKey) -> Effect {
    let request = APIRequest::AddonCollectionSet {
        auth_key: auth_key.to_owned(),
        action: AddonAction::RemoveAddon {
            remove_addon: addon.transport_url.clone(),
        },
    };

    EffectFuture::Concurrent(
        fetch_api::<E, _, _, SuccessResponse>(&request)
            .map_err(CtxError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => future::ok(result),
                APIResult::Err(error) => future::err(CtxError::from(error)),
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
