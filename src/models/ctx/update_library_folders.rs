use crate::constants::LIBRARY_FOLDERS_STORAGE_KEY;
use crate::models::ctx::{CtxError, CtxStatus};
use crate::runtime::msg::{Action, ActionCtx, Event, Internal, Msg};
use crate::runtime::{Effect, EffectFuture, Effects, Env, EnvFutureExt};
use crate::types::api::{
    fetch_api, APIRequest, APIResult, SaveLibraryFoldersRequest, SuccessResponse,
};
use crate::types::{
    library_folders::{LibraryFoldersBucket, LibraryFoldersMap},
    profile::{AuthKey, Profile},
};
use enclose::enclose;
use futures::{future, FutureExt, TryFutureExt};

pub fn update_library_folders<E: Env + 'static>(
    library_folders: &mut LibraryFoldersBucket,
    profile: &Profile,
    status: &CtxStatus,
    msg: &Msg,
) -> Effects {
    match msg {
        Msg::Action(Action::Ctx(ActionCtx::Logout)) | Msg::Internal(Internal::Logout(_)) => {
            let next_library_folders = LibraryFoldersBucket::default();
            *library_folders = next_library_folders;
            Effects::msg(Msg::Internal(Internal::LibraryFoldersChanged))
        }
        Msg::Internal(Internal::ProfileSwitched { auth, .. }) => {
            let new_uid = Some(auth.user.id.to_owned());
            if library_folders.uid == new_uid {
                Effects::none().unchanged()
            } else {
                let next_library_folders = LibraryFoldersBucket::default();
                *library_folders = next_library_folders;
                Effects::msg(Msg::Internal(Internal::LibraryFoldersChanged))
            }
        }
        Msg::Internal(Internal::CtxAuthResult(auth_request, result)) => match (status, result) {
            (CtxStatus::Loading(loading_auth_request), Ok(auth_response))
                if loading_auth_request == auth_request =>
            {
                let mut new_bucket =
                    LibraryFoldersBucket::new(Some(auth_response.auth.user.id.clone()));

                if let Some(prefs) = auth_response.auth.user.premium_prefs.as_ref() {
                    if let Some(api_folders) = prefs.library_folders.as_ref() {
                        new_bucket.update_from_api(api_folders.clone());
                    }
                }

                *library_folders = new_bucket;
                Effects::msg(Msg::Internal(Internal::LibraryFoldersChanged))
            }
            _ => Effects::none().unchanged(),
        },
        Msg::Action(Action::Ctx(ActionCtx::CreateLibraryFolder { name, color, icon })) => {
            if library_folders
                .create_folder(name.to_owned(), color.to_owned(), icon.to_owned())
                .is_some()
            {
                Effects::msg(Msg::Internal(Internal::LibraryFoldersChanged)).join(
                    push_library_folders_to_api_effects::<E>(library_folders, profile),
                )
            } else {
                Effects::none().unchanged()
            }
        }
        Msg::Action(Action::Ctx(ActionCtx::UpdateLibraryFolder {
            id,
            name,
            color,
            icon,
        })) => {
            if library_folders.update_folder(id, name.to_owned(), color.to_owned(), icon.to_owned())
            {
                Effects::msg(Msg::Internal(Internal::LibraryFoldersChanged)).join(
                    push_library_folders_to_api_effects::<E>(library_folders, profile),
                )
            } else {
                Effects::none().unchanged()
            }
        }
        Msg::Action(Action::Ctx(ActionCtx::DeleteLibraryFolder(id))) => {
            if library_folders.delete_folder(id) {
                Effects::msg(Msg::Internal(Internal::LibraryFoldersChanged)).join(
                    push_library_folders_to_api_effects::<E>(library_folders, profile),
                )
            } else {
                Effects::none().unchanged()
            }
        }
        Msg::Internal(Internal::LibraryFoldersChanged) => {
            Effects::one(push_library_folders_to_storage::<E>(library_folders)).unchanged()
        }
        Msg::Internal(Internal::ProfileChanged) => profile
            .has_premium::<E>()
            .then(|| {
                if library_folders.uid.is_none() {
                    library_folders.uid = profile.uid();
                }
                if let Some(prefs) = profile
                    .auth
                    .as_ref()
                    .and_then(|auth| auth.user.premium_prefs.as_ref())
                    .and_then(|prefs| prefs.library_folders.as_ref())
                {
                    library_folders.update_from_api(prefs.clone());
                }

                Effects::msg(Msg::Internal(Internal::LibraryFoldersChanged))
            })
            .unwrap_or_else(|| {
                let next_library_folders = LibraryFoldersBucket::default();
                *library_folders = next_library_folders;
                Effects::msg(Msg::Internal(Internal::LibraryFoldersChanged))
            }),
        _ => Effects::none().unchanged(),
    }
}

fn push_library_folders_to_api_effects<E: Env + 'static>(
    library_folders: &LibraryFoldersBucket,
    profile: &Profile,
) -> Effects {
    profile
        .auth_key()
        .filter(|_| profile.has_premium::<E>())
        .map(|auth_key| {
            Effects::one(push_library_folders_to_api::<E>(
                library_folders.folders.clone(),
                auth_key,
            ))
            .unchanged()
        })
        .unwrap_or_else(|| Effects::none().unchanged())
}

fn push_library_folders_to_storage<E: Env + 'static>(
    library_folders: &LibraryFoldersBucket,
) -> Effect {
    EffectFuture::Sequential(
        E::set_storage(LIBRARY_FOLDERS_STORAGE_KEY, Some(&library_folders))
            .map(
                enclose!((library_folders.uid.clone() => uid) move |result| match result {
                    Ok(_) => Msg::Event(Event::LibraryFoldersPushedToStorage { uid }),
                    Err(error) => Msg::Event(Event::Error {
                        error: CtxError::from(error),
                        source: Box::new(Event::LibraryFoldersPushedToStorage { uid }),
                    })
                }),
            )
            .boxed_env(),
    )
    .into()
}

fn push_library_folders_to_api<E: Env + 'static>(
    library_folders: LibraryFoldersMap,
    auth_key: &AuthKey,
) -> Effect {
    let request = APIRequest::SaveLibraryFolders(SaveLibraryFoldersRequest {
        auth_key: auth_key.to_owned(),
        library_folders,
    });

    EffectFuture::Concurrent(
        fetch_api::<E, _, _, SuccessResponse>(&request)
            .map_err(CtxError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => future::ok(result),
                APIResult::Err(error) => future::err(CtxError::from(error)),
            })
            .map(move |result| match result {
                Ok(_) => Msg::Event(Event::LibraryFoldersPushedToAPI),
                Err(error) => Msg::Event(Event::Error {
                    error,
                    source: Box::new(Event::LibraryFoldersPushedToAPI),
                }),
            })
            .boxed_env(),
    )
    .into()
}
