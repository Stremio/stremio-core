use std::collections::{HashMap, HashSet};

use futures::{future, FutureExt, TryFutureExt};
use url::Url;

use crate::{
    models::{
        common::{Loadable, ResourceError, ResourceLoadable},
        ctx::{CtxError, OtherError},
    },
    runtime::{
        msg::{Internal, Msg},
        Effect, EffectFuture, Effects, Env, EnvError, EnvFutureExt,
    },
    types::{
        addon::{ExtraValue, ResourcePath, ResourceRequest, ResourceResponse},
        api::{fetch_api, APIRequest, APIResult, SupporterTokenResponse},
        player::VideoParams,
        profile::{AuthKey, Profile},
        resource::Subtitles,
    },
};

use super::Selected;

use chrono::{DateTime, Utc};
use serde::Serialize;

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SupporterSubtitlesAutoSyncContext {
    pub base: Url,
    pub path: ResourcePath,
    pub video_fps_milli: Option<u32>,
    pub video_duration_ms: Option<u64>,
    pub subtitles_language: Option<String>,
    pub embedded_subtitle_signature: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SupporterSubtitlesAutoSyncSummary {
    pub matched_count: u32,
    pub offset_count: u32,
}

#[derive(Clone, PartialEq, Debug)]
pub struct SupporterSubtitlesAutoSync {
    pub request_id: u64,
    pub context: SupporterSubtitlesAutoSyncContext,
    pub result: Loadable<SupporterSubtitlesAutoSyncSummary, CtxError>,
}

#[derive(Clone, PartialEq, Debug)]
struct SupporterSubtitlesAutoSyncPending {
    subtitles_language: Option<String>,
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct SupporterSubtitles {
    pub auto_sync: Option<SupporterSubtitlesAutoSync>,
    pending_auto_sync: Option<SupporterSubtitlesAutoSyncPending>,
    next_request_id: u64,
    auto_sync_request: Option<ResourceRequest>,
    token: Option<(AuthKey, SupporterTokenResponse, DateTime<Utc>)>,
    token_refetched: bool,
}

impl SupporterSubtitles {
    fn next_request_id(&mut self) -> u64 {
        self.next_request_id = self.next_request_id.wrapping_add(1).max(1);
        self.next_request_id
    }

    fn clear(&mut self) -> bool {
        let changed = self.auto_sync.is_some();
        self.auto_sync = None;
        self.pending_auto_sync = None;
        changed
    }
}

const OPEN_SUBTITLES_ADDON_ID: &str = "org.stremio.opensubtitlesv3";
const SUPPORTER_SUBTITLES_POPULATE_GROUPS_SECONDS: &str = "5";
const SUPPORTER_SUBTITLES_MAX_OFFSET_MS: i64 = 30_000;
const SUPPORTER_SUBTITLES_OFFSET_STEP_MS: i64 = 250;
const SUPPORTER_SUBTITLES_MAX_APPENDED_PER_LANGUAGE: usize = 3;
const SUPPORTER_TOKEN_AUDIENCE: &str = "subsync";
const SUPPORTER_TOKEN_RENEW_BEFORE_SECONDS: i64 = 60;

pub(super) fn supporter_subtitles_clear(
    supporter_subtitles: &mut SupporterSubtitles,
    subtitles: &mut [ResourceLoadable<Vec<Subtitles>>],
) -> Effects {
    let mut changed = supporter_subtitles.clear();
    changed |= supporter_subtitles_clear_evidence(subtitles);

    if changed {
        Effects::none()
    } else {
        Effects::none().unchanged()
    }
}

fn supporter_subtitles_clear_evidence(subtitles: &mut [ResourceLoadable<Vec<Subtitles>>]) -> bool {
    let mut changed = false;
    for resource in subtitles {
        if let Some(Loadable::Ready(subtitles)) = &mut resource.content {
            for subtitle in subtitles {
                changed |= subtitle.sub_group.take().is_some();
                changed |= subtitle.sub_group_offset.take().is_some();
            }
        }
    }

    changed
}

pub(super) fn supporter_subtitles_auto_sync_defer(
    supporter_subtitles: &mut SupporterSubtitles,
    subtitles: &mut [ResourceLoadable<Vec<Subtitles>>],
) -> Effects {
    let pending =
        supporter_subtitles
            .auto_sync
            .as_ref()
            .map(|auto_sync| SupporterSubtitlesAutoSyncPending {
                subtitles_language: auto_sync.context.subtitles_language.clone(),
            });
    let mut changed = supporter_subtitles_clear_evidence(subtitles);

    if let Some(pending) = pending {
        let request_id = supporter_subtitles.next_request_id();
        let auto_sync = supporter_subtitles
            .auto_sync
            .as_mut()
            .expect("validated supporter subtitle auto-sync request");
        changed |= !auto_sync.result.is_loading();
        auto_sync.request_id = request_id;
        auto_sync.result = Loadable::Loading;
        supporter_subtitles.pending_auto_sync = Some(pending);
    }

    if changed {
        Effects::none()
    } else {
        Effects::none().unchanged()
    }
}

fn supporter_subtitles_auth_key<E: Env + 'static>(profile: &Profile) -> Result<AuthKey, CtxError> {
    match profile.auth.as_ref() {
        Some(auth) if profile.has_premium::<E>() => Ok(auth.key.clone()),
        Some(_) => Err(CtxError::from(OtherError::PremiumAccessRequired)),
        None => Err(CtxError::from(OtherError::UserNotLoggedIn)),
    }
}

fn supporter_subtitles_replace_extra(
    extra: &mut Vec<ExtraValue>,
    name: &str,
    value: Option<String>,
) {
    extra.retain(|extra_value| extra_value.name != name);
    if let Some(value) = value {
        extra.push(ExtraValue {
            name: name.to_owned(),
            value,
        });
    }
}

fn supporter_subtitles_embedded_signature(video_params: Option<&VideoParams>) -> Option<String> {
    const MAX_SIGNATURE_LENGTH: usize = 6 * 1024;

    // Only the streaming server encodes signatures and only the addon decodes
    // them; this filter guards transport shape and size, not format versions.
    video_params
        .and_then(|video_params| video_params.embedded_subtitle_signature.as_deref())
        .filter(|signature| {
            signature.len() <= MAX_SIGNATURE_LENGTH
                && signature.strip_prefix('v').is_some_and(|versioned| {
                    versioned.split_once('.').is_some_and(|(version, body)| {
                        !version.is_empty()
                            && version.bytes().all(|byte| byte.is_ascii_digit())
                            && !body.is_empty()
                            && body.bytes().all(|byte| {
                                byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')
                            })
                    })
                })
        })
        .map(str::to_owned)
}

fn supporter_subtitles_resource<'a>(
    profile: &Profile,
    selected: Option<&Selected>,
    subtitles: &'a [ResourceLoadable<Vec<Subtitles>>],
) -> Option<&'a ResourceLoadable<Vec<Subtitles>>> {
    let subtitles_path = selected?.subtitles_path.as_ref()?;
    let addon = profile
        .addons
        .iter()
        .find(|addon| addon.flags.official && addon.manifest.id == OPEN_SUBTITLES_ADDON_ID)?;

    subtitles.iter().find(|resource| {
        resource.request.base == addon.transport_url
            && resource.request.path.eq_no_extra(subtitles_path)
    })
}

pub(super) fn supporter_subtitles_auto_sync_request(
    profile: &Profile,
    selected: Option<&Selected>,
    video_params: Option<&VideoParams>,
    video_duration_ms: Option<u64>,
    subtitles_language: Option<String>,
    subtitles: &[ResourceLoadable<Vec<Subtitles>>],
) -> Option<(SupporterSubtitlesAutoSyncContext, ResourceRequest)> {
    let video_params = video_params?;
    let resource = supporter_subtitles_resource(profile, selected, subtitles)?;
    if !matches!(resource.content.as_ref(), Some(Loadable::Ready(_))) {
        return None;
    }

    let video_fps_milli = video_params.fps_milli.filter(|fps_milli| *fps_milli > 0);
    let embedded_subtitle_signature = supporter_subtitles_embedded_signature(Some(video_params));
    let context = SupporterSubtitlesAutoSyncContext {
        base: resource.request.base.clone(),
        path: ResourcePath {
            extra: vec![],
            ..resource.request.path.clone()
        },
        video_fps_milli,
        video_duration_ms,
        subtitles_language: subtitles_language.clone(),
        embedded_subtitle_signature: embedded_subtitle_signature.clone(),
    };
    let mut request = resource.request.clone();

    supporter_subtitles_replace_extra(&mut request.path.extra, "autoSync", Some("true".to_owned()));
    supporter_subtitles_replace_extra(
        &mut request.path.extra,
        "populateGroupsUpToSeconds",
        Some(SUPPORTER_SUBTITLES_POPULATE_GROUPS_SECONDS.to_owned()),
    );
    supporter_subtitles_replace_extra(
        &mut request.path.extra,
        "videoFpsMilli",
        video_fps_milli.map(|value| value.to_string()),
    );
    supporter_subtitles_replace_extra(
        &mut request.path.extra,
        "videoDurationMs",
        video_duration_ms.map(|value| value.to_string()),
    );
    supporter_subtitles_replace_extra(&mut request.path.extra, "subtitlesLanguage", None);
    supporter_subtitles_replace_extra(
        &mut request.path.extra,
        "embeddedSubtitleSignature",
        embedded_subtitle_signature,
    );
    supporter_subtitles_replace_extra(&mut request.path.extra, "authKey", None);

    Some((context, request))
}

pub(super) fn supporter_subtitles_auto_sync<E: Env + 'static>(
    profile: &Profile,
    selected: Option<&Selected>,
    video_params: Option<&VideoParams>,
    video_duration_ms: Option<u64>,
    subtitles_language: Option<String>,
    subtitles: &[ResourceLoadable<Vec<Subtitles>>],
    supporter_subtitles: &mut SupporterSubtitles,
) -> Effects {
    if supporter_subtitles_resource(profile, selected, subtitles).is_some_and(|resource| {
        match resource.content.as_ref() {
            None | Some(Loadable::Loading) => true,
            Some(Loadable::Ready(_)) => video_params.is_none(),
            Some(Loadable::Err(_)) => false,
        }
    }) {
        supporter_subtitles.pending_auto_sync =
            Some(SupporterSubtitlesAutoSyncPending { subtitles_language });
        return Effects::none().unchanged();
    }

    let (context, request) = match supporter_subtitles_auto_sync_request(
        profile,
        selected,
        video_params,
        video_duration_ms,
        subtitles_language,
        subtitles,
    ) {
        Some(value) => value,
        None => return Effects::none().unchanged(),
    };

    if matches!(
        supporter_subtitles.auto_sync.as_ref(),
        Some(auto_sync) if auto_sync.context == context && auto_sync.result.is_loading()
    ) {
        return Effects::none().unchanged();
    }

    supporter_subtitles_auto_sync_start::<E>(profile, context, request, supporter_subtitles)
}

fn supporter_subtitles_auto_sync_start<E: Env + 'static>(
    profile: &Profile,
    context: SupporterSubtitlesAutoSyncContext,
    request: ResourceRequest,
    supporter_subtitles: &mut SupporterSubtitles,
) -> Effects {
    supporter_subtitles.pending_auto_sync = None;
    let request_id = supporter_subtitles.next_request_id();

    match supporter_subtitles_auth_key::<E>(profile) {
        Ok(auth_key) => {
            supporter_subtitles.auto_sync = Some(SupporterSubtitlesAutoSync {
                request_id,
                context: context.clone(),
                result: Loadable::Loading,
            });
            supporter_subtitles.auto_sync_request = Some(request);
            supporter_subtitles.token_refetched = false;

            let fresh_token = supporter_subtitles
                .token
                .as_ref()
                .filter(|(token_auth_key, token, received_at)| {
                    *token_auth_key == auth_key
                        && (0..token
                            .expires_in
                            .saturating_sub(SUPPORTER_TOKEN_RENEW_BEFORE_SECONDS))
                            .contains(&(E::now() - *received_at).num_seconds())
                })
                .map(|(_, token, _)| token.token.clone());
            match fresh_token {
                Some(token) => supporter_subtitles_auto_sync_post::<E>(
                    supporter_subtitles,
                    request_id,
                    context,
                    token,
                ),
                None => Effects::one(get_supporter_token::<E>(auth_key, request_id, context)),
            }
        }
        Err(error) => {
            supporter_subtitles.auto_sync = Some(SupporterSubtitlesAutoSync {
                request_id,
                context,
                result: Loadable::Err(error),
            });
            Effects::none()
        }
    }
}

fn supporter_subtitles_auto_sync_post<E: Env + 'static>(
    supporter_subtitles: &SupporterSubtitles,
    request_id: u64,
    context: SupporterSubtitlesAutoSyncContext,
    token: String,
) -> Effects {
    let mut request = supporter_subtitles
        .auto_sync_request
        .clone()
        .expect("validated supporter subtitle auto-sync request");
    supporter_subtitles_replace_extra(&mut request.path.extra, "supporterToken", Some(token));

    Effects::one(get_supporter_subtitles_auto_sync::<E>(
        request_id, context, request,
    ))
}

pub(super) fn supporter_subtitles_token_result<E: Env + 'static>(
    profile: &Profile,
    supporter_subtitles: &mut SupporterSubtitles,
    request_id: u64,
    context: &SupporterSubtitlesAutoSyncContext,
    auth_key: &AuthKey,
    result: &Result<SupporterTokenResponse, CtxError>,
) -> Effects {
    if profile.auth_key() != Some(auth_key) {
        return Effects::none().unchanged();
    }
    if let Ok(response) = result {
        supporter_subtitles.token = Some((auth_key.clone(), response.clone(), E::now()));
    }
    if !matches!(
        supporter_subtitles.auto_sync.as_ref(),
        Some(auto_sync)
            if auto_sync.request_id == request_id
                && auto_sync.context == *context
                && auto_sync.result.is_loading()
    ) {
        return Effects::none().unchanged();
    }

    match result {
        Ok(response) => supporter_subtitles_auto_sync_post::<E>(
            supporter_subtitles,
            request_id,
            context.clone(),
            response.token.clone(),
        )
        .unchanged(),
        Err(error) => {
            let auto_sync = supporter_subtitles
                .auto_sync
                .as_mut()
                .expect("validated supporter subtitle auto-sync request");
            auto_sync.result = Loadable::Err(error.clone());
            Effects::none()
        }
    }
}

pub(super) fn supporter_subtitles_auto_sync_resume<E: Env + 'static>(
    profile: &Profile,
    selected: Option<&Selected>,
    video_params: Option<&VideoParams>,
    video_duration_ms: Option<u64>,
    subtitles: &[ResourceLoadable<Vec<Subtitles>>],
    supporter_subtitles: &mut SupporterSubtitles,
) -> Effects {
    let pending = match supporter_subtitles.pending_auto_sync.as_ref() {
        Some(pending) => pending.clone(),
        None => return Effects::none().unchanged(),
    };

    let resource_error = supporter_subtitles
        .auto_sync
        .as_ref()
        .and_then(|auto_sync| {
            subtitles.iter().find(|resource| {
                resource.request.base == auto_sync.context.base
                    && resource.request.path.eq_no_extra(&auto_sync.context.path)
            })
        })
        .and_then(|resource| resource.content.as_ref())
        .and_then(Loadable::err)
        .cloned();

    if let Some(error) = resource_error {
        supporter_subtitles.pending_auto_sync = None;
        let auto_sync = supporter_subtitles
            .auto_sync
            .as_mut()
            .expect("pending supporter subtitle auto-sync request");
        auto_sync.result = Loadable::Err(match error {
            ResourceError::Env(error) => CtxError::from(error),
            error => CtxError::from(EnvError::AddonTransport(error.to_string())),
        });
        return Effects::none();
    }

    let (context, request) = match supporter_subtitles_auto_sync_request(
        profile,
        selected,
        video_params,
        video_duration_ms,
        pending.subtitles_language,
        subtitles,
    ) {
        Some(value) => value,
        None => return Effects::none().unchanged(),
    };

    supporter_subtitles_auto_sync_start::<E>(profile, context, request, supporter_subtitles)
}

pub(super) fn supporter_subtitles_auto_sync_language(
    args: Option<&crate::runtime::msg::SupporterSubtitlesAutoSyncArgs>,
) -> Option<String> {
    match args {
        Some(args) if args.subtitles_disabled => None,
        Some(args) => args
            .subtitles_language
            .clone()
            .filter(|language| !language.is_empty()),
        None => None,
    }
}

pub(super) fn supporter_subtitles_auto_sync_result<E: Env + 'static>(
    profile: &Profile,
    supporter_subtitles: &mut SupporterSubtitles,
    subtitles: &mut [ResourceLoadable<Vec<Subtitles>>],
    request_id: u64,
    context: &SupporterSubtitlesAutoSyncContext,
    result: &Result<ResourceResponse, CtxError>,
) -> Effects {
    if !matches!(
        supporter_subtitles.auto_sync.as_ref(),
        Some(auto_sync)
            if auto_sync.request_id == request_id
                && auto_sync.context == *context
                && auto_sync.result.is_loading()
    ) {
        return Effects::none().unchanged();
    }

    if let (Err(CtxError::Env(EnvError::Fetch(message))), false, Ok(auth_key)) = (
        result,
        supporter_subtitles.token_refetched,
        supporter_subtitles_auth_key::<E>(profile),
    ) {
        if matches!(
            message.as_str(),
            "Unexpected HTTP status code 401" | "Unexpected HTTP status code 403"
        ) {
            supporter_subtitles.token = None;
            supporter_subtitles.token_refetched = true;
            return Effects::one(get_supporter_token::<E>(
                auth_key,
                request_id,
                context.clone(),
            ))
            .unchanged();
        }
    }

    let next = match result {
        Err(error) => Loadable::Err(error.clone()),
        Ok(ResourceResponse::Subtitles {
            subtitles: evidence,
        }) => {
            let resource = match subtitles.iter_mut().find(|resource| {
                resource.request.base == context.base
                    && resource.request.path.eq_no_extra(&context.path)
                    && matches!(resource.content.as_ref(), Some(Loadable::Ready(_)))
            }) {
                Some(resource) => resource,
                None => return Effects::none().unchanged(),
            };
            let evidence_by_id = evidence
                .iter()
                .map(|subtitle| {
                    (
                        subtitle.id.as_str(),
                        supporter_subtitles_sanitize_evidence(subtitle),
                    )
                })
                .collect::<HashMap<_, _>>();
            let mut counted_ids = HashSet::new();
            let (matched_count, offset_count) = evidence
                .iter()
                .filter(|subtitle| {
                    counted_ids.insert(subtitle.id.as_str())
                        && supporter_subtitles_language_matches(context, subtitle)
                })
                .filter_map(|subtitle| {
                    let (sub_group, sub_group_offset) =
                        supporter_subtitles_sanitize_evidence(subtitle);
                    supporter_subtitles_evidence_is_usable(sub_group, sub_group_offset)
                        .then_some(sub_group_offset)
                })
                .fold((0, 0), |(matched_count, offset_count), offset| {
                    (
                        matched_count + 1,
                        offset_count + u32::from(offset.is_some_and(|offset| offset != 0)),
                    )
                });

            if let Some(Loadable::Ready(subtitles)) = &mut resource.content {
                let mut displayed_ids = subtitles
                    .iter()
                    .map(|subtitle| subtitle.id.clone())
                    .collect::<HashSet<_>>();

                for subtitle in subtitles.iter_mut() {
                    subtitle.sub_group = None;
                    subtitle.sub_group_offset = None;

                    if let Some((sub_group, sub_group_offset)) =
                        evidence_by_id.get(subtitle.id.as_str())
                    {
                        subtitle.sub_group = *sub_group;
                        subtitle.sub_group_offset = *sub_group_offset;
                    }
                }

                let mut appended_per_language = HashMap::<String, usize>::new();
                for candidate in evidence {
                    if displayed_ids.contains(&candidate.id) {
                        continue;
                    }

                    let (sub_group, sub_group_offset) =
                        supporter_subtitles_sanitize_evidence(candidate);
                    if !supporter_subtitles_evidence_is_usable(sub_group, sub_group_offset) {
                        continue;
                    }

                    let appended = appended_per_language
                        .entry(candidate.lang.clone())
                        .or_default();
                    if *appended >= SUPPORTER_SUBTITLES_MAX_APPENDED_PER_LANGUAGE {
                        continue;
                    }

                    let mut candidate = candidate.clone();
                    candidate.sub_group = sub_group;
                    candidate.sub_group_offset = sub_group_offset;
                    displayed_ids.insert(candidate.id.clone());
                    subtitles.push(candidate);
                    *appended += 1;
                }
            }

            Loadable::Ready(SupporterSubtitlesAutoSyncSummary {
                matched_count,
                offset_count,
            })
        }
        Ok(_) => Loadable::Err(CtxError::from(EnvError::AddonTransport(
            "expected subtitles response".to_owned(),
        ))),
    };

    let auto_sync = supporter_subtitles
        .auto_sync
        .as_mut()
        .expect("validated supporter subtitle auto-sync request");
    auto_sync.result = next;
    Effects::none()
}

fn supporter_subtitles_sanitize_evidence(subtitle: &Subtitles) -> (Option<u32>, Option<i64>) {
    let sub_group = subtitle.sub_group;
    let sub_group_offset = sub_group.and_then(|_| {
        subtitle.sub_group_offset.filter(|offset| {
            (-SUPPORTER_SUBTITLES_MAX_OFFSET_MS..=SUPPORTER_SUBTITLES_MAX_OFFSET_MS)
                .contains(offset)
                && offset % SUPPORTER_SUBTITLES_OFFSET_STEP_MS == 0
        })
    });

    (sub_group, sub_group_offset)
}

fn supporter_subtitles_evidence_is_usable(
    sub_group: Option<u32>,
    sub_group_offset: Option<i64>,
) -> bool {
    sub_group == Some(0) || sub_group_offset.is_some()
}

fn supporter_subtitles_language_matches(
    context: &SupporterSubtitlesAutoSyncContext,
    subtitle: &Subtitles,
) -> bool {
    context
        .subtitles_language
        .as_ref()
        .map_or(true, |language| {
            subtitle.lang.eq_ignore_ascii_case(language)
        })
}

fn get_supporter_subtitles_auto_sync<E: Env + 'static>(
    request_id: u64,
    context: SupporterSubtitlesAutoSyncContext,
    request: ResourceRequest,
) -> Effect {
    let endpoint = request
        .base
        .join("subsync")
        .expect("valid subtitle addon transport URL");
    let extra = request
        .path
        .extra
        .iter()
        .map(|value| {
            (
                value.name.clone(),
                serde_json::Value::String(value.value.clone()),
            )
        })
        .collect::<serde_json::Map<_, _>>();
    let body = serde_json::json!({
        "type": request.path.r#type,
        "id": request.path.id,
        "extra": extra,
    });
    let request = http::Request::post(endpoint.as_str())
        .header(http::header::CONTENT_TYPE, "application/json")
        .body(body)
        .expect("valid subtitle auto-sync request");

    EffectFuture::Concurrent(
        E::fetch::<_, ResourceResponse>(request)
            .map_err(CtxError::from)
            .map(move |result| {
                Msg::Internal(Internal::SupporterSubtitlesAutoSyncResult(
                    request_id, context, result,
                ))
            })
            .boxed_env(),
    )
    .into()
}

fn get_supporter_token<E: Env + 'static>(
    auth_key: AuthKey,
    request_id: u64,
    context: SupporterSubtitlesAutoSyncContext,
) -> Effect {
    let request = APIRequest::SupporterToken {
        auth_key: auth_key.clone(),
        audience: SUPPORTER_TOKEN_AUDIENCE.to_owned(),
    };

    EffectFuture::Concurrent(
        fetch_api::<E, _, _, SupporterTokenResponse>(&request)
            .map_err(CtxError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => future::ok(result),
                APIResult::Err(error) => future::err(CtxError::from(error)),
            })
            .map(move |result| {
                Msg::Internal(Internal::SupporterSubtitlesTokenResult(
                    request_id, context, auth_key, result,
                ))
            })
            .boxed_env(),
    )
    .into()
}

#[cfg(test)]
mod tests {
    use std::any::Any;

    use chrono::Duration;
    use futures::future;
    use serde_json::json;
    use url::Url;

    use crate::{
        models::{
            common::{Loadable, ResourceError, ResourceLoadable},
            ctx::{Ctx, CtxError, OtherError},
            player::Player,
        },
        runtime::{
            msg::{Action, ActionLoad, Internal, Msg},
            Effects, Env, EnvError, EnvFutureExt, TryEnvFuture, UpdateWithCtx,
        },
        types::{
            addon::{
                Descriptor, DescriptorFlags, ExtraValue, Manifest, ResourcePath, ResourceRequest,
                ResourceResponse,
            },
            api::{APIError, SupporterTokenResponse},
            profile::{Auth, AuthKey, Profile, User},
            resource::{Stream, Subtitles},
        },
        unit_tests::{Request, TestEnv, FETCH_HANDLER, REQUESTS},
    };

    use super::{
        supporter_subtitles_auto_sync, supporter_subtitles_auto_sync_defer,
        supporter_subtitles_auto_sync_language, supporter_subtitles_auto_sync_request,
        supporter_subtitles_auto_sync_result, supporter_subtitles_auto_sync_resume,
        supporter_subtitles_clear, supporter_subtitles_replace_extra,
        supporter_subtitles_token_result, Selected, SupporterSubtitles, SupporterSubtitlesAutoSync,
        VideoParams, OPEN_SUBTITLES_ADDON_ID,
    };

    const VIDEO_DURATION_MS: u64 = 7_200_000;

    fn pending_fetch(_: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
        future::pending().boxed_env()
    }

    fn addon_base() -> Url {
        Url::parse("https://opensubtitles.example/manifest.json").unwrap()
    }

    fn premium_profile(authenticated: bool) -> Profile {
        Profile {
            auth: authenticated.then(|| Auth {
                key: AuthKey("auth-key".to_owned()),
                user: User {
                    premium_expire: Some(TestEnv::now() + Duration::days(1)),
                    ..Default::default()
                },
            }),
            addons: vec![Descriptor {
                manifest: Manifest {
                    id: OPEN_SUBTITLES_ADDON_ID.to_owned(),
                    ..Default::default()
                },
                transport_url: addon_base(),
                flags: DescriptorFlags {
                    official: true,
                    ..Default::default()
                },
            }],
            ..Default::default()
        }
    }

    fn playback() -> (Selected, VideoParams, Vec<ResourceLoadable<Vec<Subtitles>>>) {
        let path = ResourcePath::without_extra("subtitles", "series", "tt123:1:2");
        let request = ResourceRequest::new(
            addon_base(),
            ResourcePath {
                extra: vec![
                    ExtraValue {
                        name: "videoHash".to_owned(),
                        value: "video-hash".to_owned(),
                    },
                    ExtraValue {
                        name: "videoSize".to_owned(),
                        value: "200".to_owned(),
                    },
                    ExtraValue {
                        name: "videoFilename".to_owned(),
                        value: "video.mkv".to_owned(),
                    },
                ],
                ..path.clone()
            },
        );

        (
            Selected {
                stream: Stream::default(),
                stream_request: None,
                meta_request: None,
                subtitles_path: Some(path),
            },
            VideoParams {
                hash: Some("video-hash".to_owned()),
                size: Some(200),
                filename: Some("video.mkv".to_owned()),
                fps_milli: Some(23_976),
                embedded_subtitle_signature: Some("v2.Abc_-01".to_owned()),
            },
            vec![ResourceLoadable {
                request,
                content: Some(Loadable::Ready(vec![
                    subtitle("1", "https://example.com/1.srt"),
                    subtitle("2", "https://example.com/2.srt"),
                    subtitle("3", "https://example.com/3.srt"),
                    subtitle("4", "https://example.com/4.srt"),
                ])),
            }],
        )
    }

    fn supporter_subtitles_with_token() -> SupporterSubtitles {
        SupporterSubtitles {
            token: Some((
                AuthKey("auth-key".to_owned()),
                SupporterTokenResponse {
                    token: "supporter-token".to_owned(),
                    expires_in: 600,
                },
                TestEnv::now(),
            )),
            ..Default::default()
        }
    }

    fn press(profile: &Profile, supporter_subtitles: &mut SupporterSubtitles) -> Effects {
        let (selected, video_params, subtitles) = playback();
        supporter_subtitles_auto_sync::<TestEnv>(
            profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
            supporter_subtitles,
        )
    }

    fn token_result(
        profile: &Profile,
        supporter_subtitles: &mut SupporterSubtitles,
        result: Result<SupporterTokenResponse, CtxError>,
    ) -> Effects {
        let auto_sync = supporter_subtitles.auto_sync.clone().unwrap();
        supporter_subtitles_token_result::<TestEnv>(
            profile,
            supporter_subtitles,
            auto_sync.request_id,
            &auto_sync.context,
            profile.auth_key().unwrap(),
            &result,
        )
    }

    fn sync_result(
        profile: &Profile,
        supporter_subtitles: &mut SupporterSubtitles,
        result: Result<ResourceResponse, CtxError>,
    ) -> Effects {
        let (_, _, mut subtitles) = playback();
        let auto_sync = supporter_subtitles.auto_sync.clone().unwrap();
        supporter_subtitles_auto_sync_result::<TestEnv>(
            profile,
            supporter_subtitles,
            &mut subtitles,
            auto_sync.request_id,
            &auto_sync.context,
            &result,
        )
    }

    fn token_response(token: &str) -> Result<SupporterTokenResponse, CtxError> {
        Ok(SupporterTokenResponse {
            token: token.to_owned(),
            expires_in: 600,
        })
    }

    fn http_status(status: u16) -> Result<ResourceResponse, CtxError> {
        Err(CtxError::from(EnvError::Fetch(format!(
            "Unexpected HTTP status code {status}"
        ))))
    }

    fn request(index: usize) -> (String, serde_json::Value) {
        let requests = REQUESTS.read().unwrap();
        (
            requests[index].url.clone(),
            serde_json::from_str(&requests[index].body).unwrap(),
        )
    }

    fn subtitle(id: &str, url: &str) -> Subtitles {
        Subtitles {
            id: id.to_owned(),
            lang: "eng".to_owned(),
            url: Url::parse(url).unwrap(),
            label: None,
            sub_group: None,
            sub_group_offset: None,
            fonts: vec![],
        }
    }

    #[test]
    fn supporter_subtitles_action_uses_the_direct_auto_sync_contract() {
        let legacy_action = serde_json::from_value::<Action>(json!({
            "action": "Player",
            "args": {
                "action": "SupporterSubtitlesAutoSync"
            }
        }))
        .expect("action should deserialize");

        assert!(matches!(
            legacy_action,
            Action::Player(crate::runtime::msg::ActionPlayer::SupporterSubtitlesAutoSync(None))
        ));

        let selected_action = serde_json::from_value::<Action>(json!({
            "action": "Player",
            "args": {
                "action": "SupporterSubtitlesAutoSync",
                "args": {
                    "subtitlesLanguage": "bul",
                    "subtitlesDisabled": false
                }
            }
        }))
        .expect("selected language action should deserialize");

        assert!(matches!(
            selected_action,
            Action::Player(
                crate::runtime::msg::ActionPlayer::SupporterSubtitlesAutoSync(Some(args))
            ) if args.subtitles_language.as_deref() == Some("bul") && !args.subtitles_disabled
        ));
    }

    #[test]
    fn supporter_subtitles_auto_sync_uses_only_an_explicit_active_language() {
        let active = crate::runtime::msg::SupporterSubtitlesAutoSyncArgs {
            subtitles_language: Some("bul".to_owned()),
            subtitles_disabled: false,
        };
        let missing_active_language =
            crate::runtime::msg::SupporterSubtitlesAutoSyncArgs::default();
        let disabled = crate::runtime::msg::SupporterSubtitlesAutoSyncArgs {
            subtitles_language: Some("bul".to_owned()),
            subtitles_disabled: true,
        };

        assert_eq!(
            supporter_subtitles_auto_sync_language(Some(&active)).as_deref(),
            Some("bul")
        );
        assert_eq!(
            supporter_subtitles_auto_sync_language(Some(&missing_active_language)),
            None
        );
        assert_eq!(supporter_subtitles_auto_sync_language(None), None);
        assert_eq!(
            supporter_subtitles_auto_sync_language(Some(&disabled)),
            None
        );
    }

    #[test]
    fn supporter_subtitles_auto_sync_is_supporter_gated_and_requests_only_the_official_addon() {
        let _test_env_guard = TestEnv::reset().expect("test env should lock");
        *FETCH_HANDLER.write().unwrap() = Box::new(pending_fetch);
        let (selected, video_params, subtitles) = playback();
        let profile = premium_profile(true);
        let (context, request) = supporter_subtitles_auto_sync_request(
            &profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
        )
        .expect("official subtitle resource should be available");

        assert_eq!(context.base, addon_base());
        assert!(context.path.extra.is_empty());
        assert_eq!(context.video_fps_milli, Some(23_976));
        assert_eq!(context.video_duration_ms, Some(VIDEO_DURATION_MS));
        assert_eq!(context.subtitles_language.as_deref(), Some("eng"));
        assert_eq!(
            context.embedded_subtitle_signature.as_deref(),
            Some("v2.Abc_-01")
        );
        assert_eq!(
            request.path.get_extra_first_value("autoSync"),
            Some(&"true".to_owned())
        );
        assert_eq!(
            request
                .path
                .get_extra_first_value("populateGroupsUpToSeconds"),
            Some(&"5".to_owned())
        );
        assert_eq!(
            request.path.get_extra_first_value("videoFpsMilli"),
            Some(&"23976".to_owned())
        );
        assert_eq!(
            request.path.get_extra_first_value("videoDurationMs"),
            Some(&VIDEO_DURATION_MS.to_string())
        );
        assert!(request
            .path
            .get_extra_first_value("subtitlesLanguage")
            .is_none());
        assert_eq!(
            request
                .path
                .get_extra_first_value("embeddedSubtitleSignature"),
            Some(&"v2.Abc_-01".to_owned())
        );
        assert!(request.path.get_extra_first_value("authKey").is_none());

        let mut supporter_subtitles = supporter_subtitles_with_token();
        let effects = supporter_subtitles_auto_sync::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
            &mut supporter_subtitles,
        );
        assert_eq!(effects.len(), 1);
        assert!(supporter_subtitles
            .auto_sync
            .as_ref()
            .unwrap()
            .result
            .is_loading());

        let requests = REQUESTS.read().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].url, "https://opensubtitles.example/subsync");
        assert_eq!(requests[0].method, "POST");
        assert_eq!(
            requests[0].headers.get("content-type").map(String::as_str),
            Some("application/json")
        );
        let body = serde_json::from_str::<serde_json::Value>(&requests[0].body)
            .expect("auto-sync body should be JSON");
        assert_eq!(body["type"], "series");
        assert_eq!(body["id"], "tt123:1:2");
        assert_eq!(body["extra"]["autoSync"], "true");
        assert_eq!(
            body["extra"]["videoDurationMs"],
            VIDEO_DURATION_MS.to_string()
        );
        assert!(body["extra"].get("subtitlesLanguage").is_none());
        assert_eq!(body["extra"]["embeddedSubtitleSignature"], "v2.Abc_-01");
        assert_eq!(body["extra"]["supporterToken"], "supporter-token");
        assert!(body["extra"].get("authKey").is_none());
        drop(requests);

        let duplicate_effects = supporter_subtitles_auto_sync::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
            &mut supporter_subtitles,
        );
        assert!(duplicate_effects.is_empty());
        assert!(!duplicate_effects.has_changed);
        assert_eq!(REQUESTS.read().unwrap().len(), 1);

        supporter_subtitles.auto_sync.as_mut().unwrap().result =
            Loadable::Ready(super::SupporterSubtitlesAutoSyncSummary {
                matched_count: 0,
                offset_count: 0,
            });
        let no_evidence_retry = supporter_subtitles_auto_sync::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
            &mut supporter_subtitles,
        );
        assert_eq!(no_evidence_retry.len(), 1);
        assert!(supporter_subtitles
            .auto_sync
            .as_ref()
            .unwrap()
            .result
            .is_loading());
        assert_eq!(REQUESTS.read().unwrap().len(), 2);

        supporter_subtitles.auto_sync.as_mut().unwrap().result =
            Loadable::Ready(super::SupporterSubtitlesAutoSyncSummary {
                matched_count: 1,
                offset_count: 0,
            });
        let evidence_rerun = supporter_subtitles_auto_sync::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
            &mut supporter_subtitles,
        );
        assert_eq!(evidence_rerun.len(), 1);
        assert!(supporter_subtitles
            .auto_sync
            .as_ref()
            .unwrap()
            .result
            .is_loading());
        assert_eq!(REQUESTS.read().unwrap().len(), 3);

        let mut signed_out = SupporterSubtitles::default();
        let signed_out_effects = supporter_subtitles_auto_sync::<TestEnv>(
            &premium_profile(false),
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
            &mut signed_out,
        );
        assert!(signed_out_effects.is_empty());
        assert!(signed_out_effects.has_changed);
        assert!(matches!(
            signed_out.auto_sync.as_ref().unwrap().result.err(),
            Some(CtxError::Other(OtherError::UserNotLoggedIn))
        ));
        assert_eq!(REQUESTS.read().unwrap().len(), 3);

        let untrusted_base = Url::parse("https://untrusted.example/manifest.json").unwrap();
        let mut duplicate_profile = profile.clone();
        let mut untrusted_addon = duplicate_profile.addons[0].clone();
        untrusted_addon.transport_url = untrusted_base.clone();
        untrusted_addon.flags.official = false;
        duplicate_profile.addons.insert(0, untrusted_addon);
        let mut duplicate_subtitles = subtitles.clone();
        let mut untrusted_resource = duplicate_subtitles[0].clone();
        untrusted_resource.request.base = untrusted_base;
        duplicate_subtitles.insert(0, untrusted_resource);
        let (duplicate_context, _) = supporter_subtitles_auto_sync_request(
            &duplicate_profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &duplicate_subtitles,
        )
        .expect("untrusted duplicate should not shadow the official addon");
        assert_eq!(duplicate_context.base, addon_base());

        let mut legacy_signature_video_params = video_params.clone();
        legacy_signature_video_params.embedded_subtitle_signature =
            Some("v1.Legacy_-01".to_owned());
        let (legacy_context, legacy_request) = supporter_subtitles_auto_sync_request(
            &profile,
            Some(&selected),
            Some(&legacy_signature_video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
        )
        .expect("legacy embedded timing should remain supported");
        assert_eq!(
            legacy_context.embedded_subtitle_signature.as_deref(),
            Some("v1.Legacy_-01")
        );
        assert_eq!(
            legacy_request
                .path
                .get_extra_first_value("embeddedSubtitleSignature"),
            Some(&"v1.Legacy_-01".to_owned())
        );

        let mut event_signature_video_params = video_params.clone();
        event_signature_video_params.embedded_subtitle_signature = Some("v3.Events_-01".to_owned());
        let (event_context, event_request) = supporter_subtitles_auto_sync_request(
            &profile,
            Some(&selected),
            Some(&event_signature_video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
        )
        .expect("event-track embedded timing should be supported");
        assert_eq!(
            event_context.embedded_subtitle_signature.as_deref(),
            Some("v3.Events_-01")
        );
        assert_eq!(
            event_request
                .path
                .get_extra_first_value("embeddedSubtitleSignature"),
            Some(&"v3.Events_-01".to_owned())
        );

        let mut future_signature_video_params = video_params.clone();
        future_signature_video_params.embedded_subtitle_signature =
            Some("v9.Future_-01".to_owned());
        let (future_context, future_request) = supporter_subtitles_auto_sync_request(
            &profile,
            Some(&selected),
            Some(&future_signature_video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
        )
        .expect("future signature versions should flow through to the addon");
        assert_eq!(
            future_context.embedded_subtitle_signature.as_deref(),
            Some("v9.Future_-01")
        );
        assert_eq!(
            future_request
                .path
                .get_extra_first_value("embeddedSubtitleSignature"),
            Some(&"v9.Future_-01".to_owned())
        );

        let mut invalid_signature_video_params = video_params.clone();
        invalid_signature_video_params.embedded_subtitle_signature = Some("v1.invalid!".to_owned());
        let (invalid_context, invalid_request) = supporter_subtitles_auto_sync_request(
            &profile,
            Some(&selected),
            Some(&invalid_signature_video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
        )
        .expect("invalid embedded timing should not invalidate the subtitle request");
        assert!(invalid_context.embedded_subtitle_signature.is_none());
        assert!(invalid_request
            .path
            .get_extra_first_value("embeddedSubtitleSignature")
            .is_none());

        let mut oversized_signature_video_params = video_params.clone();
        oversized_signature_video_params.embedded_subtitle_signature =
            Some(format!("v2.{}", "A".repeat(6 * 1024 - 2)));
        let (oversized_context, oversized_request) = supporter_subtitles_auto_sync_request(
            &profile,
            Some(&selected),
            Some(&oversized_signature_video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
        )
        .expect("oversized embedded timing should not invalidate the subtitle request");
        assert!(oversized_context.embedded_subtitle_signature.is_none());
        assert!(oversized_request
            .path
            .get_extra_first_value("embeddedSubtitleSignature")
            .is_none());
    }

    #[test]
    fn supporter_subtitles_auto_sync_waits_for_initial_subtitles() {
        let _test_env_guard = TestEnv::reset().expect("test env should lock");
        *FETCH_HANDLER.write().unwrap() = Box::new(pending_fetch);
        let (selected, video_params, mut subtitles) = playback();
        let profile = premium_profile(true);
        let ready_subtitles = subtitles[0]
            .content
            .as_ref()
            .and_then(Loadable::ready)
            .cloned()
            .unwrap();
        subtitles[0].content = Some(Loadable::Loading);
        let mut supporter_subtitles = SupporterSubtitles::default();

        let waiting_effects = supporter_subtitles_auto_sync::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
            &mut supporter_subtitles,
        );

        assert!(waiting_effects.is_empty());
        assert!(!waiting_effects.has_changed);
        assert!(supporter_subtitles.auto_sync.is_none());
        assert_eq!(
            supporter_subtitles
                .pending_auto_sync
                .as_ref()
                .and_then(|pending| pending.subtitles_language.as_deref()),
            Some("eng")
        );
        assert!(REQUESTS.read().unwrap().is_empty());

        subtitles[0].content = Some(Loadable::Ready(ready_subtitles));
        let resumed_effects = supporter_subtitles_auto_sync_resume::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            &subtitles,
            &mut supporter_subtitles,
        );

        assert_eq!(resumed_effects.len(), 1);
        assert!(supporter_subtitles.pending_auto_sync.is_none());
        assert!(supporter_subtitles
            .auto_sync
            .as_ref()
            .is_some_and(|auto_sync| auto_sync.result.is_loading()));
        assert_eq!(REQUESTS.read().unwrap().len(), 1);
    }

    #[test]
    fn supporter_subtitles_auto_sync_waits_for_initial_video_params() {
        let _test_env_guard = TestEnv::reset().expect("test env should lock");
        *FETCH_HANDLER.write().unwrap() = Box::new(pending_fetch);
        let (selected, video_params, subtitles) = playback();
        let profile = premium_profile(true);
        let mut player = Player {
            selected: Some(selected.clone()),
            subtitles: subtitles.clone(),
            ..Default::default()
        };
        let mut supporter_subtitles = SupporterSubtitles::default();

        assert!(!player.auto_sync_ready(&profile));
        let waiting_effects = supporter_subtitles_auto_sync::<TestEnv>(
            &profile,
            Some(&selected),
            None,
            Some(VIDEO_DURATION_MS),
            None,
            &subtitles,
            &mut supporter_subtitles,
        );

        assert!(waiting_effects.is_empty());
        assert!(!waiting_effects.has_changed);
        assert!(supporter_subtitles.auto_sync.is_none());
        assert!(supporter_subtitles.pending_auto_sync.is_some());
        assert!(REQUESTS.read().unwrap().is_empty());

        player.video_params = Some(video_params.clone());
        assert!(player.auto_sync_ready(&profile));
        let resumed_effects = supporter_subtitles_auto_sync_resume::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            &subtitles,
            &mut supporter_subtitles,
        );

        assert_eq!(resumed_effects.len(), 1);
        assert!(supporter_subtitles.pending_auto_sync.is_none());
        assert!(supporter_subtitles
            .auto_sync
            .as_ref()
            .is_some_and(|auto_sync| auto_sync.result.is_loading()));
        assert_eq!(REQUESTS.read().unwrap().len(), 1);
    }

    #[test]
    fn supporter_subtitles_auto_sync_resumes_once_with_the_latest_video_params() {
        let _test_env_guard = TestEnv::reset().expect("test env should lock");
        *FETCH_HANDLER.write().unwrap() = Box::new(pending_fetch);
        let (selected, mut initial_video_params, mut subtitles) = playback();
        let profile = premium_profile(true);
        initial_video_params.hash = None;
        initial_video_params.size = None;
        initial_video_params.fps_milli = None;
        subtitles[0]
            .request
            .path
            .extra
            .retain(|extra| extra.name == "videoFilename");
        let ready_subtitles = subtitles[0]
            .content
            .as_ref()
            .and_then(Loadable::ready)
            .cloned()
            .unwrap();
        let mut supporter_subtitles = supporter_subtitles_with_token();

        let initial_effects = supporter_subtitles_auto_sync::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&initial_video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
            &mut supporter_subtitles,
        );
        assert_eq!(initial_effects.len(), 1);
        assert_eq!(REQUESTS.read().unwrap().len(), 1);
        let stale_request = supporter_subtitles.auto_sync.as_ref().unwrap().clone();

        supporter_subtitles_auto_sync_defer(&mut supporter_subtitles, &mut subtitles);
        supporter_subtitles_replace_extra(
            &mut subtitles[0].request.path.extra,
            "videoHash",
            Some("video-hash".to_owned()),
        );
        supporter_subtitles_replace_extra(
            &mut subtitles[0].request.path.extra,
            "videoSize",
            Some("200".to_owned()),
        );
        subtitles[0].content = Some(Loadable::Loading);
        let (_, latest_video_params, _) = playback();

        let waiting_effects = supporter_subtitles_auto_sync_resume::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&latest_video_params),
            Some(VIDEO_DURATION_MS),
            &subtitles,
            &mut supporter_subtitles,
        );
        assert!(waiting_effects.is_empty());
        assert!(!waiting_effects.has_changed);
        assert_eq!(REQUESTS.read().unwrap().len(), 1);

        supporter_subtitles_auto_sync_defer(&mut supporter_subtitles, &mut subtitles);
        assert_eq!(REQUESTS.read().unwrap().len(), 1);
        let stale_result = Ok(ResourceResponse::Subtitles { subtitles: vec![] });
        let stale_effects = supporter_subtitles_auto_sync_result::<TestEnv>(
            &profile,
            &mut supporter_subtitles,
            &mut subtitles,
            stale_request.request_id,
            &stale_request.context,
            &stale_result,
        );
        assert!(!stale_effects.has_changed);
        assert!(supporter_subtitles
            .auto_sync
            .as_ref()
            .unwrap()
            .result
            .is_loading());

        subtitles[0].content = Some(Loadable::Ready(ready_subtitles));
        let resumed_effects = supporter_subtitles_auto_sync_resume::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&latest_video_params),
            Some(VIDEO_DURATION_MS),
            &subtitles,
            &mut supporter_subtitles,
        );
        assert_eq!(resumed_effects.len(), 1);
        assert!(supporter_subtitles.pending_auto_sync.is_none());
        let requests = REQUESTS.read().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1].method, "POST");
        let body = serde_json::from_str::<serde_json::Value>(&requests[1].body)
            .expect("resumed auto-sync body should be JSON");
        assert_eq!(body["extra"]["videoHash"], "video-hash");
        assert_eq!(body["extra"]["videoSize"], "200");
        assert_eq!(body["extra"]["videoFpsMilli"], "23976");
        assert_eq!(
            body["extra"]["videoDurationMs"],
            VIDEO_DURATION_MS.to_string()
        );
        assert!(body["extra"].get("subtitlesLanguage").is_none());
        assert_eq!(body["extra"]["embeddedSubtitleSignature"], "v2.Abc_-01");
        drop(requests);

        let duplicate_resume = supporter_subtitles_auto_sync_resume::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&latest_video_params),
            Some(VIDEO_DURATION_MS),
            &subtitles,
            &mut supporter_subtitles,
        );
        assert!(duplicate_resume.is_empty());
        assert!(!duplicate_resume.has_changed);
        assert_eq!(REQUESTS.read().unwrap().len(), 2);
    }

    #[test]
    fn supporter_subtitles_auto_sync_restarts_a_completed_result_after_video_params_change() {
        let _test_env_guard = TestEnv::reset().expect("test env should lock");
        *FETCH_HANDLER.write().unwrap() = Box::new(pending_fetch);
        let (selected, video_params, mut subtitles) = playback();
        let profile = premium_profile(true);
        let mut supporter_subtitles = SupporterSubtitles::default();
        supporter_subtitles_auto_sync::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
            &mut supporter_subtitles,
        );
        supporter_subtitles.auto_sync.as_mut().unwrap().result =
            Loadable::Ready(super::SupporterSubtitlesAutoSyncSummary {
                matched_count: 1,
                offset_count: 0,
            });

        let defer_effects =
            supporter_subtitles_auto_sync_defer(&mut supporter_subtitles, &mut subtitles);
        assert!(defer_effects.has_changed);
        assert!(supporter_subtitles
            .auto_sync
            .as_ref()
            .unwrap()
            .result
            .is_loading());

        let resumed_effects = supporter_subtitles_auto_sync_resume::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            &subtitles,
            &mut supporter_subtitles,
        );
        assert_eq!(resumed_effects.len(), 1);
        assert!(supporter_subtitles.pending_auto_sync.is_none());
        assert_eq!(REQUESTS.read().unwrap().len(), 2);
    }

    #[test]
    fn supporter_subtitles_auto_sync_reports_subtitle_refresh_errors() {
        let _test_env_guard = TestEnv::reset().expect("test env should lock");
        *FETCH_HANDLER.write().unwrap() = Box::new(pending_fetch);
        let (selected, video_params, mut subtitles) = playback();
        let profile = premium_profile(true);
        let mut supporter_subtitles = SupporterSubtitles::default();
        supporter_subtitles_auto_sync::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
            &mut supporter_subtitles,
        );
        supporter_subtitles_auto_sync_defer(&mut supporter_subtitles, &mut subtitles);
        subtitles[0].content = Some(Loadable::Err(ResourceError::Env(EnvError::Fetch(
            "subtitles refresh failed".to_owned(),
        ))));

        let effects = supporter_subtitles_auto_sync_resume::<TestEnv>(
            &profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            &subtitles,
            &mut supporter_subtitles,
        );
        assert!(effects.has_changed);
        assert!(supporter_subtitles.pending_auto_sync.is_none());
        assert!(matches!(
            supporter_subtitles
                .auto_sync
                .as_ref()
                .unwrap()
                .result
                .err(),
            Some(CtxError::Env(EnvError::Fetch(message)))
                if message == "subtitles refresh failed"
        ));
        assert_eq!(REQUESTS.read().unwrap().len(), 1);
    }

    #[test]
    fn supporter_subtitles_auto_sync_merges_valid_evidence_and_ignores_stale_results() {
        let (selected, video_params, mut subtitles) = playback();
        let profile = premium_profile(true);
        if let Some(Loadable::Ready(items)) = &mut subtitles[0].content {
            items[1].sub_group = Some(9);
            items[1].sub_group_offset = Some(1_000);
        }
        let (context, _) = supporter_subtitles_auto_sync_request(
            &profile,
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
        )
        .unwrap();
        let mut supporter_subtitles = SupporterSubtitles {
            auto_sync: Some(SupporterSubtitlesAutoSync {
                request_id: 2,
                context: context.clone(),
                result: Loadable::Loading,
            }),
            ..Default::default()
        };
        let result = Ok(ResourceResponse::Subtitles {
            subtitles: vec![
                Subtitles {
                    sub_group: Some(0),
                    sub_group_offset: Some(-30_000),
                    ..subtitle("3", "https://addon.example/replacement-3.srt")
                },
                Subtitles {
                    sub_group: Some(1),
                    sub_group_offset: Some(313),
                    ..subtitle("1", "https://addon.example/replacement-1.srt")
                },
                Subtitles {
                    sub_group: None,
                    sub_group_offset: Some(250),
                    ..subtitle("2", "https://addon.example/replacement-2.srt")
                },
                Subtitles {
                    sub_group: Some(2),
                    sub_group_offset: Some(30_250),
                    ..subtitle("4", "https://addon.example/replacement-4.srt")
                },
                Subtitles {
                    sub_group: Some(0),
                    sub_group_offset: Some(0),
                    ..subtitle("missing", "https://addon.example/missing.srt")
                },
                Subtitles {
                    sub_group: Some(3),
                    sub_group_offset: Some(500),
                    ..subtitle("missing-offset", "https://addon.example/missing-offset.srt")
                },
                Subtitles {
                    sub_group: Some(0),
                    ..subtitle("missing-third", "https://addon.example/missing-third.srt")
                },
                Subtitles {
                    sub_group: Some(0),
                    ..subtitle("missing-capped", "https://addon.example/missing-capped.srt")
                },
                Subtitles {
                    sub_group: Some(4),
                    ..subtitle("missing-loser", "https://addon.example/missing-loser.srt")
                },
                Subtitles {
                    lang: "spa".to_owned(),
                    sub_group: Some(0),
                    ..subtitle("missing-spa", "https://addon.example/missing-spa.srt")
                },
            ],
        });

        let stale_effects = supporter_subtitles_auto_sync_result::<TestEnv>(
            &profile,
            &mut supporter_subtitles,
            &mut subtitles,
            1,
            &context,
            &result,
        );
        assert!(!stale_effects.has_changed);
        assert!(supporter_subtitles
            .auto_sync
            .as_ref()
            .unwrap()
            .result
            .is_loading());

        let effects = supporter_subtitles_auto_sync_result::<TestEnv>(
            &profile,
            &mut supporter_subtitles,
            &mut subtitles,
            2,
            &context,
            &result,
        );
        assert!(effects.has_changed);
        assert_eq!(
            supporter_subtitles
                .auto_sync
                .as_ref()
                .unwrap()
                .result
                .ready(),
            Some(&super::SupporterSubtitlesAutoSyncSummary {
                matched_count: 5,
                offset_count: 2,
            })
        );

        let items = match &subtitles[0].content {
            Some(Loadable::Ready(items)) => items,
            _ => panic!("normal subtitle list should remain ready"),
        };
        assert_eq!(
            items
                .iter()
                .map(|subtitle| subtitle.id.as_str())
                .collect::<Vec<_>>(),
            vec![
                "1",
                "2",
                "3",
                "4",
                "missing",
                "missing-offset",
                "missing-third",
                "missing-spa",
            ]
        );
        assert_eq!(items[0].url.as_str(), "https://example.com/1.srt");
        assert_eq!(items[0].sub_group, Some(1));
        assert_eq!(items[0].sub_group_offset, None);
        assert_eq!(items[1].sub_group, None);
        assert_eq!(items[1].sub_group_offset, None);
        assert_eq!(items[2].sub_group, Some(0));
        assert_eq!(items[2].sub_group_offset, Some(-30_000));
        assert_eq!(items[3].sub_group, Some(2));
        assert_eq!(items[3].sub_group_offset, None);
        assert_eq!(items[4].url.as_str(), "https://addon.example/missing.srt");
        assert_eq!(items[4].sub_group, Some(0));
        assert_eq!(items[4].sub_group_offset, Some(0));
        assert_eq!(items[5].sub_group, Some(3));
        assert_eq!(items[5].sub_group_offset, Some(500));
        assert_eq!(items[6].sub_group, Some(0));
        assert_eq!(items[6].sub_group_offset, None);
        assert_eq!(items[7].lang, "spa");
        assert_eq!(items[7].sub_group, Some(0));
        assert!(!items.iter().any(|subtitle| subtitle.id == "missing-capped"));
        assert!(!items.iter().any(|subtitle| subtitle.id == "missing-loser"));
    }

    #[test]
    fn supporter_subtitles_clear_removes_state_and_merged_evidence() {
        let (selected, video_params, mut subtitles) = playback();
        let (context, _) = supporter_subtitles_auto_sync_request(
            &premium_profile(true),
            Some(&selected),
            Some(&video_params),
            Some(VIDEO_DURATION_MS),
            Some("eng".to_owned()),
            &subtitles,
        )
        .unwrap();
        let mut supporter_subtitles = SupporterSubtitles {
            auto_sync: Some(SupporterSubtitlesAutoSync {
                request_id: 1,
                context,
                result: Loadable::Ready(super::SupporterSubtitlesAutoSyncSummary {
                    matched_count: 1,
                    offset_count: 1,
                }),
            }),
            ..Default::default()
        };
        if let Some(Loadable::Ready(items)) = &mut subtitles[0].content {
            items[0].sub_group = Some(0);
            items[0].sub_group_offset = Some(250);
        }

        let effects = supporter_subtitles_clear(&mut supporter_subtitles, &mut subtitles);

        assert!(effects.has_changed);
        assert!(supporter_subtitles.auto_sync.is_none());
        let items = subtitles[0].content.as_ref().unwrap().ready().unwrap();
        assert!(items
            .iter()
            .all(|subtitle| subtitle.sub_group.is_none() && subtitle.sub_group_offset.is_none()));
    }

    #[test]
    fn supporter_subtitles_auto_sync_fetches_and_reuses_a_supporter_token() {
        let _test_env_guard = TestEnv::reset().expect("test env should lock");
        *FETCH_HANDLER.write().unwrap() = Box::new(pending_fetch);
        let profile = premium_profile(true);
        let mut supporter_subtitles = SupporterSubtitles::default();

        assert_eq!(press(&profile, &mut supporter_subtitles).len(), 1);
        assert_eq!(
            request(0),
            (
                "https://api.strem.io/api/supporterToken".to_owned(),
                json!({
                    "type": "SupporterToken",
                    "authKey": "auth-key",
                    "audience": "subsync",
                })
            )
        );

        assert_eq!(
            token_result(
                &profile,
                &mut supporter_subtitles,
                token_response("token-1")
            )
            .len(),
            1
        );
        let (url, body) = request(1);
        assert_eq!(url, "https://opensubtitles.example/subsync");
        assert_eq!(body["extra"]["supporterToken"], "token-1");
        assert!(body["extra"].get("authKey").is_none());

        let empty = Ok(ResourceResponse::Subtitles { subtitles: vec![] });
        sync_result(&profile, &mut supporter_subtitles, empty.clone());
        supporter_subtitles.token.as_mut().unwrap().2 = TestEnv::now() - Duration::seconds(539);
        assert_eq!(press(&profile, &mut supporter_subtitles).len(), 1);
        let (url, body) = request(2);
        assert_eq!(url, "https://opensubtitles.example/subsync");
        assert_eq!(body["extra"]["supporterToken"], "token-1");

        sync_result(&profile, &mut supporter_subtitles, empty);
        supporter_subtitles.token.as_mut().unwrap().2 = TestEnv::now() - Duration::seconds(540);
        assert_eq!(press(&profile, &mut supporter_subtitles).len(), 1);
        assert_eq!(request(3).0, "https://api.strem.io/api/supporterToken");
        assert_eq!(REQUESTS.read().unwrap().len(), 4);
    }

    #[test]
    fn supporter_subtitles_auto_sync_refetches_the_token_once_when_rejected() {
        let _test_env_guard = TestEnv::reset().expect("test env should lock");
        *FETCH_HANDLER.write().unwrap() = Box::new(pending_fetch);
        let profile = premium_profile(true);
        let mut supporter_subtitles = supporter_subtitles_with_token();

        press(&profile, &mut supporter_subtitles);
        assert_eq!(request(0).1["extra"]["supporterToken"], "supporter-token");

        let refetch = sync_result(&profile, &mut supporter_subtitles, http_status(403));
        assert_eq!(refetch.len(), 1);
        assert!(supporter_subtitles.token.is_none());
        assert!(supporter_subtitles
            .auto_sync
            .as_ref()
            .unwrap()
            .result
            .is_loading());
        assert_eq!(request(1).0, "https://api.strem.io/api/supporterToken");

        token_result(
            &profile,
            &mut supporter_subtitles,
            token_response("token-2"),
        );
        let (url, body) = request(2);
        assert_eq!(url, "https://opensubtitles.example/subsync");
        assert_eq!(body["extra"]["supporterToken"], "token-2");

        let rejected = sync_result(&profile, &mut supporter_subtitles, http_status(401));
        assert!(rejected.is_empty());
        assert!(rejected.has_changed);
        assert_eq!(
            supporter_subtitles.auto_sync.as_ref().unwrap().result.err(),
            http_status(401).err().as_ref()
        );
        assert_eq!(REQUESTS.read().unwrap().len(), 3);
    }

    #[test]
    fn supporter_subtitles_auto_sync_reports_a_failed_token_fetch() {
        let _test_env_guard = TestEnv::reset().expect("test env should lock");
        *FETCH_HANDLER.write().unwrap() = Box::new(pending_fetch);
        let profile = premium_profile(true);
        let mut supporter_subtitles = SupporterSubtitles::default();
        let no_payment = CtxError::from(APIError {
            message: "NO_PAYMENT".to_owned(),
            code: 4,
        });

        press(&profile, &mut supporter_subtitles);
        let effects = token_result(&profile, &mut supporter_subtitles, Err(no_payment.clone()));

        assert!(effects.is_empty());
        assert!(effects.has_changed);
        assert_eq!(
            supporter_subtitles.auto_sync.as_ref().unwrap().result.err(),
            Some(&no_payment)
        );
        assert!(supporter_subtitles.token.is_none());
        assert_eq!(REQUESTS.read().unwrap().len(), 1);
    }

    #[test]
    fn supporter_subtitles_token_is_only_sent_under_the_auth_key_it_was_fetched_with() {
        let _test_env_guard = TestEnv::reset().expect("test env should lock");
        *FETCH_HANDLER.write().unwrap() = Box::new(pending_fetch);
        let mut other_profile = premium_profile(true);
        other_profile.auth.as_mut().unwrap().key = AuthKey("other-auth-key".to_owned());
        let mut player = Player {
            supporter_subtitles: supporter_subtitles_with_token(),
            ..Default::default()
        };

        UpdateWithCtx::<TestEnv>::update(
            &mut player,
            &Msg::Internal(Internal::ProfileChanged),
            &Ctx {
                profile: other_profile.clone(),
                ..Default::default()
            },
        );
        press(&other_profile, &mut player.supporter_subtitles);
        let (url, body) = request(0);
        assert_eq!(url, "https://api.strem.io/api/supporterToken");
        assert_eq!(body["authKey"], "other-auth-key");

        let pending = player.supporter_subtitles.auto_sync.clone().unwrap();
        let previous_account_reply = supporter_subtitles_token_result::<TestEnv>(
            &other_profile,
            &mut player.supporter_subtitles,
            pending.request_id,
            &pending.context,
            &AuthKey("auth-key".to_owned()),
            &token_response("previous-account-token"),
        );
        assert!(previous_account_reply.is_empty());
        assert_eq!(
            player.supporter_subtitles.token.as_ref().unwrap().1.token,
            "supporter-token"
        );
        let other_request_reply = supporter_subtitles_token_result::<TestEnv>(
            &other_profile,
            &mut player.supporter_subtitles,
            pending.request_id + 1,
            &pending.context,
            &AuthKey("other-auth-key".to_owned()),
            &token_response("other-request-token"),
        );
        assert!(other_request_reply.is_empty());
        assert_eq!(
            player.supporter_subtitles.token.as_ref().unwrap().1.token,
            "other-request-token"
        );
        assert_eq!(REQUESTS.read().unwrap().len(), 1);

        token_result(
            &other_profile,
            &mut player.supporter_subtitles,
            token_response("other-account-token"),
        );
        let (url, body) = request(1);
        assert_eq!(url, "https://opensubtitles.example/subsync");
        assert_eq!(body["extra"]["supporterToken"], "other-account-token");
        assert_eq!(
            player.supporter_subtitles.token.as_ref().unwrap().0,
            AuthKey("other-auth-key".to_owned())
        );
    }

    #[test]
    fn supporter_subtitles_token_survives_settings_changes_and_the_next_video() {
        let _test_env_guard = TestEnv::reset().expect("test env should lock");
        *FETCH_HANDLER.write().unwrap() = Box::new(pending_fetch);
        let profile = premium_profile(true);
        let ctx = Ctx {
            profile: profile.clone(),
            ..Default::default()
        };
        let mut player = Player {
            supporter_subtitles: supporter_subtitles_with_token(),
            ..Default::default()
        };
        let (selected, _, _) = playback();

        UpdateWithCtx::<TestEnv>::update(
            &mut player,
            &Msg::Internal(Internal::ProfileChanged),
            &ctx,
        );
        UpdateWithCtx::<TestEnv>::update(
            &mut player,
            &Msg::Action(Action::Load(ActionLoad::Player(Box::new(selected)))),
            &ctx,
        );
        let requests_before_press = REQUESTS.read().unwrap().len();
        press(&profile, &mut player.supporter_subtitles);

        let requests = REQUESTS.read().unwrap();
        assert_eq!(requests.len(), requests_before_press + 1);
        assert!(requests
            .iter()
            .all(|request| !request.url.ends_with("/supporterToken")));
        let body =
            serde_json::from_str::<serde_json::Value>(&requests.last().unwrap().body).unwrap();
        assert_eq!(body["extra"]["supporterToken"], "supporter-token");
    }
}
