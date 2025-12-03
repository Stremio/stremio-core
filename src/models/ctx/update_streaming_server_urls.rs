use futures::FutureExt;

use crate::constants::STREAMING_SERVER_URLS_STORAGE_KEY;
use crate::runtime::msg::{Action, ActionCtx, CtxAuthResponse};
use crate::runtime::{
    msg::{Event, Internal, Msg},
    Effect, EffectFuture, Effects, Env, EnvFutureExt,
};
use crate::types::profile::UserId;
use crate::types::server_urls::ServerUrlsBucket;

use super::{CtxError, CtxStatus};

pub fn update_streaming_server_urls<E: Env + 'static>(
    streaming_server_urls: &mut ServerUrlsBucket,
    status: &CtxStatus,
    msg: &Msg,
) -> Effects {
    match msg {
        Msg::Internal(Internal::Logout(_)) => {
            reset_streaming_server_urls::<E>(streaming_server_urls, None)
        }
        Msg::Internal(Internal::ProfileSwitched { auth, .. }) => {
            reset_streaming_server_urls::<E>(streaming_server_urls, Some(auth.user.id.to_owned()))
        }
        Msg::Action(Action::Ctx(ActionCtx::AddServerUrl(url))) => {
            streaming_server_urls.add_url::<E>(url.clone());
            Effects::msg(Msg::Internal(Internal::StreamingServerUrlsBucketChanged))
        }
        Msg::Action(Action::Ctx(ActionCtx::DeleteServerUrl(url))) => {
            streaming_server_urls.delete_url(url);
            Effects::msg(Msg::Internal(Internal::StreamingServerUrlsBucketChanged))
        }
        Msg::Internal(Internal::CtxAuthResult(auth_request, result)) => match (status, result) {
            (CtxStatus::Loading(loading_auth_request), Ok(CtxAuthResponse { auth, .. }))
                if loading_auth_request == auth_request =>
            {
                reset_streaming_server_urls::<E>(
                    streaming_server_urls,
                    Some(auth.user.id.to_owned()),
                )
            }
            _ => Effects::none().unchanged(),
        },
        Msg::Internal(Internal::StreamingServerUrlsBucketChanged) => {
            Effects::one(push_server_urls_to_storage::<E>(streaming_server_urls)).unchanged()
        }
        _ => Effects::none().unchanged(),
    }
}

fn reset_streaming_server_urls<E: Env + 'static>(
    streaming_server_urls: &mut ServerUrlsBucket,
    uid: Option<UserId>,
) -> Effects {
    let next_server_urls = ServerUrlsBucket::new::<E>(uid);
    *streaming_server_urls = next_server_urls;
    Effects::msg(Msg::Internal(Internal::StreamingServerUrlsBucketChanged))
}

fn push_server_urls_to_storage<E: Env + 'static>(
    streaming_server_urls: &ServerUrlsBucket,
) -> Effect {
    let uid = streaming_server_urls.uid.clone();

    EffectFuture::Sequential(
        E::set_storage(
            STREAMING_SERVER_URLS_STORAGE_KEY,
            Some(streaming_server_urls),
        )
        .map(move |result| match result {
            Ok(_) => Msg::Event(Event::StreamingServerUrlsPushedToStorage { uid: uid.clone() }),
            Err(error) => Msg::Event(Event::Error {
                error: CtxError::from(error),
                source: Box::new(Event::StreamingServerUrlsPushedToStorage { uid: uid.clone() }),
            }),
        })
        .boxed_env(),
    )
    .into()
}
