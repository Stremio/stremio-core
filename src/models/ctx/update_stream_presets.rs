use crate::constants::STREAM_PRESETS_STORAGE_KEY;
use crate::models::ctx::{CtxError, CtxStatus};
use crate::runtime::msg::{Action, ActionCtx, Internal, Msg};
use crate::runtime::{Effect, EffectFuture, Effects, Env, EnvFutureExt};
use crate::types::stream_presets::StreamPresetsBucket;
use enclose::enclose;
use futures::FutureExt;

pub fn update_stream_presets<E: Env + 'static>(
    stream_presets: &mut StreamPresetsBucket,
    status: &CtxStatus,
    msg: &Msg,
) -> Effects {
    match msg {
        Msg::Action(Action::Ctx(ActionCtx::Logout)) | Msg::Internal(Internal::Logout(_)) => {
            let current_uid = stream_presets.uid.clone();
            *stream_presets = StreamPresetsBucket::new(current_uid); // Reinitialize with current UID
            Effects::msg(Msg::Internal(Internal::StreamPresetsChanged))
        }
        Msg::Internal(Internal::CtxAuthResult(auth_request, result)) => match (status, result) {
            (CtxStatus::Loading(loading_auth_request), Ok(auth_response))
                if loading_auth_request == auth_request =>
            {
                let mut new_bucket =
                    StreamPresetsBucket::new(Some(auth_response.auth.user.id.clone()));
                if stream_presets.uid == new_bucket.uid {
                    new_bucket.active_preset_id = stream_presets.active_preset_id.clone();
                }
                *stream_presets = new_bucket;
                Effects::msg(Msg::Internal(Internal::StreamPresetsChanged))
            }
            _ => Effects::none().unchanged(),
        },
        Msg::Action(Action::Ctx(ActionCtx::CreateStreamPreset(name, keywords))) => {
            if stream_presets.create_preset(name.to_string()) {
                // Find the newly created preset and update its keywords
                if let Some(preset) = stream_presets.presets.last_mut() {
                    preset.keywords = keywords.clone();
                }
                Effects::msg(Msg::Internal(Internal::StreamPresetsChanged))
            } else {
                Effects::none().unchanged()
            }
        }
        Msg::Action(Action::Ctx(ActionCtx::DeleteStreamPreset(id))) => {
            if stream_presets.delete_preset(id) {
                Effects::msg(Msg::Internal(Internal::StreamPresetsChanged))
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
                    Ok(_) => Msg::Event(crate::runtime::msg::Event::StreamPresetsPushedToStorage { uid }),
                    Err(error) => Msg::Event(crate::runtime::msg::Event::Error {
                        error: CtxError::from(error),
                        source: Box::new(crate::runtime::msg::Event::StreamPresetsPushedToStorage { uid }),
                    })
                }),
            )
            .boxed_env(),
    )
    .into()
}
