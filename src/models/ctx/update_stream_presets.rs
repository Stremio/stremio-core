use crate::constants::STREAM_PRESETS_STORAGE_KEY;
use crate::models::ctx::{CtxError, CtxStatus};
use crate::runtime::msg::{Action, ActionCtx, Event, Internal, Msg};
use crate::runtime::{Effect, EffectFuture, Effects, Env, EnvFutureExt};
use crate::types::api::{
    fetch_api, APIRequest, APIResult, SaveStreamPresetsRequest, SuccessResponse,
};
use crate::types::{
    profile::{AuthKey, Profile},
    stream_presets::StreamPresetsBucket,
};
use enclose::enclose;
use futures::{future, FutureExt, TryFutureExt};

pub fn update_stream_presets<E: Env + 'static>(
    stream_presets: &mut StreamPresetsBucket,
    profile: &Profile,
    status: &CtxStatus,
    msg: &Msg,
) -> Effects {
    match msg {
        Msg::Action(Action::Ctx(ActionCtx::Logout)) | Msg::Internal(Internal::Logout(_)) => {
            let next_stream_presets = StreamPresetsBucket::default();
            *stream_presets = next_stream_presets;
            Effects::msg(Msg::Internal(Internal::StreamPresetsChanged))
        }
        Msg::Internal(Internal::ProfileSwitched { auth, .. }) => {
            let new_uid = Some(auth.user.id.to_owned());
            if stream_presets.uid == new_uid {
                // Reauth to same profile — preserve current state (including selected preset)
                Effects::none().unchanged()
            } else {
                let next_stream_presets = StreamPresetsBucket::default();
                *stream_presets = next_stream_presets;
                Effects::msg(Msg::Internal(Internal::StreamPresetsChanged))
            }
        }
        Msg::Internal(Internal::CtxAuthResult(auth_request, result)) => match (status, result) {
            (CtxStatus::Loading(loading_auth_request), Ok(auth_response))
                if loading_auth_request == auth_request =>
            {
                let mut new_bucket =
                    StreamPresetsBucket::new(Some(auth_response.auth.user.id.clone()));

                if let Some(prefs) = auth_response.auth.user.premium_prefs.as_ref() {
                    if let Some(api_presets) = prefs.stream_presets.as_ref() {
                        new_bucket.update_from_api(api_presets.clone());
                    }
                }

                *stream_presets = new_bucket;
                Effects::msg(Msg::Internal(Internal::StreamPresetsChanged))
            }
            _ => Effects::none().unchanged(),
        },
        Msg::Action(Action::Ctx(ActionCtx::CreateStreamPreset(name, include, exclude))) => {
            if stream_presets.create_preset(name.to_string(), include.clone(), exclude.clone()) {
                let api_sync_effects = profile
                    .auth_key()
                    .filter(|_| profile.has_premium::<E>())
                    .map(|auth_key| {
                        Effects::one(push_stream_presets_to_api::<E>(
                            stream_presets.presets.clone(),
                            auth_key,
                        ))
                        .unchanged()
                    })
                    .unwrap_or_else(|| Effects::none().unchanged());

                Effects::msg(Msg::Internal(Internal::StreamPresetsChanged)).join(api_sync_effects)
            } else {
                Effects::none().unchanged()
            }
        }
        Msg::Action(Action::Ctx(ActionCtx::DeleteStreamPreset(id))) => {
            if stream_presets.delete_preset(id) {
                let api_sync_effects = profile
                    .auth_key()
                    .filter(|_| profile.has_premium::<E>())
                    .map(|auth_key| {
                        Effects::one(push_stream_presets_to_api::<E>(
                            stream_presets.presets.clone(),
                            auth_key,
                        ))
                        .unchanged()
                    })
                    .unwrap_or_else(|| Effects::none().unchanged());

                Effects::msg(Msg::Internal(Internal::StreamPresetsChanged)).join(api_sync_effects)
            } else {
                Effects::none().unchanged()
            }
        }
        Msg::Action(Action::Ctx(ActionCtx::SelectStreamPreset(id))) => {
            if stream_presets.select_preset(id) {
                Effects::msg(Msg::Internal(Internal::StreamPresetsChanged))
            } else {
                Effects::none().unchanged()
            }
        }
        Msg::Internal(Internal::StreamPresetsChanged) => {
            Effects::one(push_stream_presets_to_storage::<E>(stream_presets)).unchanged()
        }
        Msg::Internal(Internal::ProfileChanged) => profile
            .has_premium::<E>()
            .then(|| {
                if stream_presets.uid.is_none() {
                    stream_presets.uid = profile.uid();
                }
                if let Some(prefs) = profile
                    .auth
                    .as_ref()
                    .and_then(|auth| auth.user.premium_prefs.as_ref())
                    .and_then(|prefs| prefs.stream_presets.as_ref())
                {
                    stream_presets.update_from_api(prefs.clone());
                }

                Effects::msg(Msg::Internal(Internal::StreamPresetsChanged))
            })
            .unwrap_or_else(|| {
                let next_stream_presets = StreamPresetsBucket::default();
                *stream_presets = next_stream_presets;
                Effects::msg(Msg::Internal(Internal::StreamPresetsChanged))
            }),
        _ => Effects::none().unchanged(),
    }
}

fn push_stream_presets_to_storage<E: Env + 'static>(
    stream_presets: &StreamPresetsBucket,
) -> Effect {
    EffectFuture::Sequential(
        E::set_storage(STREAM_PRESETS_STORAGE_KEY, Some(&stream_presets))
            .map(
                enclose!((stream_presets.uid.clone() => uid) move |result| match result {
                    Ok(_) => Msg::Event(Event::StreamPresetsPushedToStorage { uid }),
                    Err(error) => Msg::Event(Event::Error {
                        error: CtxError::from(error),
                        source: Box::new(Event::StreamPresetsPushedToStorage { uid }),
                    })
                }),
            )
            .boxed_env(),
    )
    .into()
}

fn push_stream_presets_to_api<E: Env + 'static>(
    stream_presets: crate::types::stream_presets::StreamPresetsMap,
    auth_key: &AuthKey,
) -> Effect {
    let request = APIRequest::SaveStreamPresets(SaveStreamPresetsRequest {
        auth_key: auth_key.to_owned(),
        stream_presets,
    });

    EffectFuture::Concurrent(
        fetch_api::<E, _, _, SuccessResponse>(&request)
            .map_err(CtxError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => future::ok(result),
                APIResult::Err(error) => future::err(CtxError::from(error)),
            })
            .map(move |result| match result {
                Ok(_) => Msg::Event(Event::StreamPresetsPushedToAPI),
                Err(error) => Msg::Event(Event::Error {
                    error,
                    source: Box::new(Event::StreamPresetsPushedToAPI),
                }),
            })
            .boxed_env(),
    )
    .into()
}
