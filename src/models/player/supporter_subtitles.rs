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
