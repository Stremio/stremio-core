use crate::constants::USER_PROFILES_STORAGE_KEY;
use crate::models::ctx::{CtxError, CtxStatus};
use crate::runtime::msg::{Action, ActionCtx, CtxAuthResponse, Event, Internal, Msg};
use crate::runtime::{Effect, EffectFuture, Effects, Env, EnvFutureExt};
use crate::types::api::{fetch_api, APIRequest, APIResult, SuccessResponse};
use crate::types::profile::{Profile, ProfileData, User, UserId, UserProfile};
use crate::types::user_profiles::UserProfilesBucket;
use futures::{FutureExt, TryFutureExt};

pub fn update_user_profiles<E: Env + 'static>(
    user_profiles: &mut UserProfilesBucket,
    profile: &Profile,
    status: &CtxStatus,
    msg: &Msg,
) -> Effects {
    match msg {
        Msg::Internal(Internal::Logout(_)) => {
            let next_user_profiles = UserProfilesBucket::default();
            *user_profiles = next_user_profiles;
            Effects::msg(Msg::Internal(Internal::UserProfilesChanged))
        }
        Msg::Action(Action::Ctx(ActionCtx::CreateProfile {
            name,
            clone_addons,
            pin,
            can_manage_addons,
        })) => match profile.auth_key() {
            Some(auth_key) => Effects::one(create_profile_api::<E>(
                auth_key,
                name.to_owned(),
                *clone_addons,
                pin.to_owned(),
                *can_manage_addons,
            )),
            _ => Effects::msg(Msg::Event(Event::Error {
                error: CtxError::from(crate::models::ctx::OtherError::UserNotLoggedIn),
                source: Box::new(Event::UserPushedToAPI { uid: profile.uid() }),
            }))
            .unchanged(),
        },
        Msg::Action(Action::Ctx(ActionCtx::UpdateProfile {
            profile_id,
            name,
            pin,
            can_manage_addons,
        })) => match profile.auth_key() {
            Some(auth_key) => Effects::one(update_profile_api::<E>(
                auth_key,
                profile_id.to_owned(),
                name.to_owned(),
                pin.to_owned(),
                *can_manage_addons,
            )),
            _ => Effects::msg(Msg::Event(Event::Error {
                error: CtxError::from(crate::models::ctx::OtherError::UserNotLoggedIn),
                source: Box::new(Event::UserPushedToAPI { uid: profile.uid() }),
            }))
            .unchanged(),
        },
        Msg::Action(Action::Ctx(ActionCtx::DeleteProfile { profile_id })) => {
            match profile.auth_key() {
                Some(auth_key) => {
                    Effects::one(delete_profile_api::<E>(auth_key, profile_id.to_owned()))
                }
                _ => Effects::msg(Msg::Event(Event::Error {
                    error: CtxError::from(crate::models::ctx::OtherError::UserNotLoggedIn),
                    source: Box::new(Event::UserPushedToAPI { uid: profile.uid() }),
                }))
                .unchanged(),
            }
        }
        Msg::Internal(Internal::ProfileSwitched { auth, .. }) => {
            // Rebuild from new auth.user
            let profiles = build_profiles_from_user(&auth.user, &auth.user.id);
            let next_user_profiles = UserProfilesBucket::new(Some(auth.user.id.clone()), profiles);
            *user_profiles = next_user_profiles;
            Effects::msg(Msg::Internal(Internal::UserProfilesChanged))
        }
        Msg::Internal(Internal::CtxAuthResult(auth_request, result)) => match (status, result) {
            (CtxStatus::Loading(loading_auth_request), Ok(CtxAuthResponse { auth, .. }))
                if loading_auth_request == auth_request =>
            {
                // Initial population on login
                let profiles = build_profiles_from_user(&auth.user, &auth.user.id);
                let next_user_profiles =
                    UserProfilesBucket::new(Some(auth.user.id.clone()), profiles);
                *user_profiles = next_user_profiles;
                Effects::msg(Msg::Internal(Internal::UserProfilesChanged))
            }
            _ => Effects::none().unchanged(),
        },
        Msg::Internal(Internal::ProfileChanged) => {
            if let Some(auth) = &profile.auth {
                let profiles = build_profiles_from_user(&auth.user, &auth.user.id);
                let next_user_profiles =
                    UserProfilesBucket::new(Some(auth.user.id.clone()), profiles);

                if *user_profiles != next_user_profiles {
                    *user_profiles = next_user_profiles;
                    Effects::msg(Msg::Internal(Internal::UserProfilesChanged))
                } else {
                    Effects::none().unchanged()
                }
            } else {
                let next_user_profiles = UserProfilesBucket::default();
                if *user_profiles != next_user_profiles {
                    *user_profiles = next_user_profiles;
                    Effects::msg(Msg::Internal(Internal::UserProfilesChanged))
                } else {
                    Effects::none().unchanged()
                }
            }
        }
        Msg::Internal(Internal::UserProfilesChanged) => {
            Effects::one(push_user_profiles_to_storage::<E>(user_profiles)).unchanged()
        }
        _ => Effects::none().unchanged(),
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

    // if current user is a profile, master is parent_id; otherwise it's the user id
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
                has_pin: profile_data
                    .pin
                    .as_ref()
                    .map_or(false, |pin| !pin.is_empty()),
                is_master: Some(is_master),
                selected: Some(is_selected),
                // account by default should be able to manage addons
                can_manage_addons: profile_data.can_manage_addons.unwrap_or(true),
            }
        })
        .collect();

    // Sort: master first, then by ID
    profiles.sort_by(|a, b| {
        // Master account always comes first
        if a.is_master == Some(true) {
            return std::cmp::Ordering::Less;
        }
        if b.is_master == Some(true) {
            return std::cmp::Ordering::Greater;
        }

        // Sort remaining profiles by ID
        a.id.0.cmp(&b.id.0)
    });

    profiles
}

fn push_user_profiles_to_storage<E: Env + 'static>(user_profiles: &UserProfilesBucket) -> Effect {
    let uid = user_profiles.uid.clone();

    EffectFuture::Sequential(
        E::set_storage(USER_PROFILES_STORAGE_KEY, Some(user_profiles))
            .map(move |result| match result {
                Ok(_) => Msg::Event(Event::UserProfilesPushedToStorage { uid: uid.clone() }),
                Err(error) => Msg::Event(Event::Error {
                    error: CtxError::from(error),
                    source: Box::new(Event::UserProfilesPushedToStorage { uid: uid.clone() }),
                }),
            })
            .boxed_env(),
    )
    .into()
}

/// Creates a profile via API, then fetches the updated user to refresh the profiles list.
fn create_profile_api<E: Env + 'static>(
    auth_key: &crate::types::profile::AuthKey,
    name: Option<String>,
    clone_addons: bool,
    pin: Option<String>,
    can_manage_addons: Option<bool>,
) -> Effect {
    let create_request = APIRequest::CreateProfile {
        auth_key: auth_key.to_owned(),
        name,
        clone_addons,
        pin,
        can_manage_addons,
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
                Msg::Internal(Internal::UserAPIResult {
                    request: get_user_request,
                    result,
                    overwritten: false,
                })
            })
            .boxed_env(),
    )
    .into()
}

/// Updates a profile via API, then fetches the updated user to refresh the profiles list.
fn update_profile_api<E: Env + 'static>(
    auth_key: &crate::types::profile::AuthKey,
    profile_id: UserId,
    name: Option<String>,
    pin: Option<String>,
    can_manage_addons: Option<bool>,
) -> Effect {
    let update_request = APIRequest::UpdateProfile {
        auth_key: auth_key.to_owned(),
        profile_id,
        name,
        pin,
        can_manage_addons,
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
                Msg::Internal(Internal::UserAPIResult {
                    request: get_user_request,
                    result,
                    overwritten: false,
                })
            })
            .boxed_env(),
    )
    .into()
}

/// Deletes a profile via API, then fetches the updated user to refresh the profiles list.
fn delete_profile_api<E: Env + 'static>(
    auth_key: &crate::types::profile::AuthKey,
    profile_id: UserId,
) -> Effect {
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
                Msg::Internal(Internal::UserAPIResult {
                    request: get_user_request,
                    result,
                    overwritten: false,
                })
            })
            .boxed_env(),
    )
    .into()
}
