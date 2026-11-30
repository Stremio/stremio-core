use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use futures::{future, FutureExt, TryFutureExt};
use http::Request;
use serde::Serialize;
use serde_json::{json, Map, Value};
use url::Url;

use crate::{
    constants::{
        OPEN_SUBTITLES_ADDON_ID, SUPPORTER_SUBTITLES_MAX_APPENDED_PER_LANGUAGE,
        SUPPORTER_SUBTITLES_MAX_OFFSET_MS, SUPPORTER_SUBTITLES_MAX_SIGNATURE_LENGTH,
        SUPPORTER_SUBTITLES_OFFSET_STEP_MS, SUPPORTER_TOKEN_RENEW_BEFORE_SECONDS,
    },
    models::{
        common::{Loadable, ResourceError, ResourceLoadable},
        ctx::{CtxError, OtherError},
        player::Player,
    },
    runtime::{
        msg::{Internal, Msg, SupporterSubtitlesAutoSyncArgs},
        Effect, EffectFuture, Effects, Env, EnvError, EnvFutureExt,
    },
    types::{
        addon::{ExtraValue, ResourcePath, ResourceRequest, ResourceResponse},
        api::{fetch_api, APIRequest, APIResult, SupporterTokenResponse},
        profile::{AuthKey, Profile},
        resource::Subtitles,
    },
};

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
    request: ResourceRequest,
    token_refetched: bool,
}

impl SupporterSubtitlesAutoSync {
    fn is_awaiting(&self, request_id: u64, context: &SupporterSubtitlesAutoSyncContext) -> bool {
        self.request_id == request_id && self.context == *context && self.result.is_loading()
    }
}

#[derive(Clone, PartialEq, Debug)]
struct SupporterSubtitlesAutoSyncPending {
    subtitles_language: Option<String>,
}

#[derive(Clone, PartialEq, Debug)]
struct SupporterToken {
    auth_key: AuthKey,
    response: SupporterTokenResponse,
    received_at: DateTime<Utc>,
}

impl SupporterToken {
    fn is_fresh<E: Env>(&self, auth_key: &AuthKey) -> bool {
        let age_seconds = (E::now() - self.received_at).num_seconds();
        let fresh_seconds = self
            .response
            .expires_in
            .saturating_sub(SUPPORTER_TOKEN_RENEW_BEFORE_SECONDS);

        self.auth_key == *auth_key && (0..fresh_seconds).contains(&age_seconds)
    }
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct SupporterSubtitles {
    pub auto_sync: Option<SupporterSubtitlesAutoSync>,
    pending_auto_sync: Option<SupporterSubtitlesAutoSyncPending>,
    next_request_id: u64,
    token: Option<SupporterToken>,
}

impl SupporterSubtitles {
    fn next_request_id(&mut self) -> u64 {
        self.next_request_id = self.next_request_id.wrapping_add(1).max(1);
        self.next_request_id
    }

    fn clear(&mut self) -> bool {
        self.pending_auto_sync = None;
        self.auto_sync.take().is_some()
    }

    fn defer(&mut self) -> bool {
        let Some(mut auto_sync) = self.auto_sync.take() else {
            return false;
        };
        let changed = !auto_sync.result.is_loading();
        auto_sync.request_id = self.next_request_id();
        auto_sync.result = Loadable::Loading;
        self.pending_auto_sync = Some(SupporterSubtitlesAutoSyncPending {
            subtitles_language: auto_sync.context.subtitles_language.clone(),
        });
        self.auto_sync = Some(auto_sync);

        changed
    }

    fn start<E: Env + 'static>(
        &mut self,
        profile: &Profile,
        context: SupporterSubtitlesAutoSyncContext,
        request: ResourceRequest,
    ) -> Effects {
        self.pending_auto_sync = None;
        let mut auto_sync = SupporterSubtitlesAutoSync {
            request_id: self.next_request_id(),
            context,
            result: Loadable::Loading,
            request,
            token_refetched: false,
        };
        let effects = match supporter_auth_key::<E>(profile) {
            Ok(auth_key) => {
                let fresh_token = self
                    .token
                    .as_ref()
                    .filter(|token| token.is_fresh::<E>(&auth_key));
                Effects::one(match fresh_token {
                    Some(token) => get_auto_sync::<E>(&auto_sync, &token.response.token),
                    None => get_supporter_token::<E>(auth_key, &auto_sync),
                })
            }
            Err(error) => {
                auto_sync.result = Loadable::Err(error);
                Effects::none()
            }
        };
        self.auto_sync = Some(auto_sync);

        effects
    }
}

impl Player {
    pub fn auto_sync_ready(&self, profile: &Profile) -> bool {
        self.video_params.is_some()
            && self
                .auto_sync_resource(profile)
                .is_some_and(|resource| matches!(resource.content, Some(Loadable::Ready(_))))
    }

    pub(super) fn auto_sync<E: Env + 'static>(
        &mut self,
        profile: &Profile,
        args: Option<&SupporterSubtitlesAutoSyncArgs>,
    ) -> Effects {
        let subtitles_language = auto_sync_language(args);
        let awaits_playback =
            self.auto_sync_resource(profile).is_some_and(|resource| {
                match resource.content.as_ref() {
                    None | Some(Loadable::Loading) => true,
                    Some(Loadable::Ready(_)) => self.video_params.is_none(),
                    Some(Loadable::Err(_)) => false,
                }
            });
        if awaits_playback {
            self.supporter_subtitles.pending_auto_sync =
                Some(SupporterSubtitlesAutoSyncPending { subtitles_language });
            return Effects::none().unchanged();
        }

        let Some((context, request)) = self.auto_sync_request(profile, subtitles_language) else {
            return Effects::none().unchanged();
        };
        let is_running = self
            .supporter_subtitles
            .auto_sync
            .as_ref()
            .is_some_and(|auto_sync| auto_sync.context == context && auto_sync.result.is_loading());
        if is_running {
            return Effects::none().unchanged();
        }

        self.supporter_subtitles
            .start::<E>(profile, context, request)
    }

    pub(super) fn resume_auto_sync<E: Env + 'static>(&mut self, profile: &Profile) -> Effects {
        let Some(pending) = self.supporter_subtitles.pending_auto_sync.clone() else {
            return Effects::none().unchanged();
        };

        if let Some(auto_sync) = self.supporter_subtitles.auto_sync.as_mut() {
            let resource_error = self
                .subtitles
                .iter()
                .find(|resource| {
                    resource.request.base == auto_sync.context.base
                        && resource.request.path.eq_no_extra(&auto_sync.context.path)
                })
                .and_then(|resource| resource.content.as_ref())
                .and_then(Loadable::err);
            if let Some(error) = resource_error {
                auto_sync.result = Loadable::Err(match error {
                    ResourceError::Env(error) => CtxError::from(error.clone()),
                    error => CtxError::from(EnvError::AddonTransport(error.to_string())),
                });
                self.supporter_subtitles.pending_auto_sync = None;
                return Effects::none();
            }
        }

        let Some((context, request)) = self.auto_sync_request(profile, pending.subtitles_language)
        else {
            return Effects::none().unchanged();
        };

        self.supporter_subtitles
            .start::<E>(profile, context, request)
    }

    pub(super) fn defer_auto_sync(&mut self) -> Effects {
        let evidence_cleared = clear_evidence(&mut self.subtitles);
        let deferred = self.supporter_subtitles.defer();

        if evidence_cleared || deferred {
            Effects::none()
        } else {
            Effects::none().unchanged()
        }
    }

    pub(super) fn clear_auto_sync(&mut self) -> Effects {
        let cleared = self.supporter_subtitles.clear();
        let evidence_cleared = clear_evidence(&mut self.subtitles);

        if cleared || evidence_cleared {
            Effects::none()
        } else {
            Effects::none().unchanged()
        }
    }

    pub(super) fn auto_sync_token_result<E: Env + 'static>(
        &mut self,
        profile: &Profile,
        request_id: u64,
        context: &SupporterSubtitlesAutoSyncContext,
        auth_key: &AuthKey,
        result: &Result<SupporterTokenResponse, CtxError>,
    ) -> Effects {
        if profile.auth_key() != Some(auth_key) {
            return Effects::none().unchanged();
        }
        if let Ok(response) = result {
            self.supporter_subtitles.token = Some(SupporterToken {
                auth_key: auth_key.clone(),
                response: response.clone(),
                received_at: E::now(),
            });
        }
        let Some(auto_sync) = self
            .supporter_subtitles
            .auto_sync
            .as_mut()
            .filter(|auto_sync| auto_sync.is_awaiting(request_id, context))
        else {
            return Effects::none().unchanged();
        };

        match result {
            Ok(response) => {
                Effects::one(get_auto_sync::<E>(auto_sync, &response.token)).unchanged()
            }
            Err(error) => {
                auto_sync.result = Loadable::Err(error.clone());
                Effects::none()
            }
        }
    }

    pub(super) fn auto_sync_result<E: Env + 'static>(
        &mut self,
        profile: &Profile,
        request_id: u64,
        context: &SupporterSubtitlesAutoSyncContext,
        result: &Result<ResourceResponse, CtxError>,
    ) -> Effects {
        let Some(auto_sync) = self
            .supporter_subtitles
            .auto_sync
            .as_mut()
            .filter(|auto_sync| auto_sync.is_awaiting(request_id, context))
        else {
            return Effects::none().unchanged();
        };

        if !auto_sync.token_refetched && is_token_rejection(result) {
            if let Ok(auth_key) = supporter_auth_key::<E>(profile) {
                auto_sync.token_refetched = true;
                self.supporter_subtitles.token = None;
                return Effects::one(get_supporter_token::<E>(auth_key, auto_sync)).unchanged();
            }
        }

        auto_sync.result = match result {
            Ok(ResourceResponse::Subtitles {
                subtitles: evidence,
            }) => {
                let Some(subtitles) = self
                    .subtitles
                    .iter_mut()
                    .filter(|resource| {
                        resource.request.base == context.base
                            && resource.request.path.eq_no_extra(&context.path)
                    })
                    .find_map(|resource| match resource.content.as_mut() {
                        Some(Loadable::Ready(subtitles)) => Some(subtitles),
                        _ => None,
                    })
                else {
                    return Effects::none().unchanged();
                };
                merge_evidence(subtitles, evidence);
                Loadable::Ready(evidence_summary(
                    evidence,
                    context.subtitles_language.as_deref(),
                ))
            }
            Ok(_) => Loadable::Err(CtxError::from(EnvError::AddonTransport(
                "expected subtitles response".to_owned(),
            ))),
            Err(error) => Loadable::Err(error.clone()),
        };

        Effects::none()
    }

    fn auto_sync_resource(&self, profile: &Profile) -> Option<&ResourceLoadable<Vec<Subtitles>>> {
        let subtitles_path = self.selected.as_ref()?.subtitles_path.as_ref()?;
        let addon = profile
            .addons
            .iter()
            .find(|addon| addon.flags.official && addon.manifest.id == OPEN_SUBTITLES_ADDON_ID)?;

        self.subtitles.iter().find(|resource| {
            resource.request.base == addon.transport_url
                && resource.request.path.eq_no_extra(subtitles_path)
        })
    }

    fn auto_sync_request(
        &self,
        profile: &Profile,
        subtitles_language: Option<String>,
    ) -> Option<(SupporterSubtitlesAutoSyncContext, ResourceRequest)> {
        let video_params = self.video_params.as_ref()?;
        let resource = self
            .auto_sync_resource(profile)
            .filter(|resource| matches!(resource.content, Some(Loadable::Ready(_))))?;
        let video_fps_milli = video_params.fps_milli.filter(|fps_milli| *fps_milli > 0);
        let video_duration_ms = self
            .library_item
            .as_ref()
            .map(|library_item| library_item.state.duration)
            .filter(|duration_ms| *duration_ms > 0);
        let embedded_subtitle_signature = video_params
            .embedded_subtitle_signature
            .as_deref()
            .filter(|signature| is_embedded_subtitle_signature(signature))
            .map(str::to_owned);

        let mut request = resource.request.clone();
        for (name, value) in [
            ("autoSync", Some("true".to_owned())),
            ("populateGroupsUpToSeconds", Some("5".to_owned())),
            (
                "videoFpsMilli",
                video_fps_milli.map(|fps_milli| fps_milli.to_string()),
            ),
            (
                "videoDurationMs",
                video_duration_ms.map(|duration_ms| duration_ms.to_string()),
            ),
            ("subtitlesLanguage", None),
            (
                "embeddedSubtitleSignature",
                embedded_subtitle_signature.clone(),
            ),
            ("authKey", None),
        ] {
            replace_extra(&mut request.path.extra, name, value);
        }
        let context = SupporterSubtitlesAutoSyncContext {
            base: request.base.clone(),
            path: ResourcePath::without_extra(
                &request.path.resource,
                &request.path.r#type,
                &request.path.id,
            ),
            video_fps_milli,
            video_duration_ms,
            subtitles_language,
            embedded_subtitle_signature,
        };

        Some((context, request))
    }
}

fn auto_sync_language(args: Option<&SupporterSubtitlesAutoSyncArgs>) -> Option<String> {
    args.filter(|args| !args.subtitles_disabled)
        .and_then(|args| args.subtitles_language.clone())
        .filter(|language| !language.is_empty())
}

fn supporter_auth_key<E: Env + 'static>(profile: &Profile) -> Result<AuthKey, CtxError> {
    match profile.auth.as_ref() {
        Some(auth) if profile.has_premium::<E>() => Ok(auth.key.clone()),
        Some(_) => Err(CtxError::from(OtherError::PremiumAccessRequired)),
        None => Err(CtxError::from(OtherError::UserNotLoggedIn)),
    }
}

fn is_token_rejection(result: &Result<ResourceResponse, CtxError>) -> bool {
    matches!(
        result,
        Err(CtxError::Env(EnvError::Fetch(message)))
            if matches!(
                message.as_str(),
                "Unexpected HTTP status code 401" | "Unexpected HTTP status code 403"
            )
    )
}

fn is_embedded_subtitle_signature(signature: &str) -> bool {
    signature.len() <= SUPPORTER_SUBTITLES_MAX_SIGNATURE_LENGTH
        && signature
            .strip_prefix('v')
            .and_then(|versioned| versioned.split_once('.'))
            .is_some_and(|(version, body)| {
                !version.is_empty()
                    && version.bytes().all(|byte| byte.is_ascii_digit())
                    && !body.is_empty()
                    && body
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
            })
}

fn replace_extra(extra: &mut Vec<ExtraValue>, name: &str, value: Option<String>) {
    extra.retain(|extra_value| extra_value.name != name);
    if let Some(value) = value {
        extra.push(ExtraValue {
            name: name.to_owned(),
            value,
        });
    }
}

fn clear_evidence(subtitles: &mut [ResourceLoadable<Vec<Subtitles>>]) -> bool {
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

fn sanitize_evidence(subtitle: &Subtitles) -> (Option<u32>, Option<i64>) {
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

fn is_usable_evidence(sub_group: Option<u32>, sub_group_offset: Option<i64>) -> bool {
    sub_group == Some(0) || sub_group_offset.is_some()
}

fn merge_evidence(subtitles: &mut Vec<Subtitles>, evidence: &[Subtitles]) {
    let evidence_by_id = evidence
        .iter()
        .map(|subtitle| (subtitle.id.as_str(), sanitize_evidence(subtitle)))
        .collect::<HashMap<_, _>>();
    for subtitle in subtitles.iter_mut() {
        (subtitle.sub_group, subtitle.sub_group_offset) = evidence_by_id
            .get(subtitle.id.as_str())
            .copied()
            .unwrap_or_default();
    }

    let mut displayed_ids = subtitles
        .iter()
        .map(|subtitle| subtitle.id.clone())
        .collect::<HashSet<_>>();
    let mut appended_per_language = HashMap::<&str, usize>::new();
    for candidate in evidence {
        let (sub_group, sub_group_offset) = sanitize_evidence(candidate);
        if displayed_ids.contains(&candidate.id) || !is_usable_evidence(sub_group, sub_group_offset)
        {
            continue;
        }

        let appended = appended_per_language
            .entry(candidate.lang.as_str())
            .or_default();
        if *appended >= SUPPORTER_SUBTITLES_MAX_APPENDED_PER_LANGUAGE {
            continue;
        }

        *appended += 1;
        displayed_ids.insert(candidate.id.clone());
        subtitles.push(Subtitles {
            sub_group,
            sub_group_offset,
            ..candidate.clone()
        });
    }
}

fn evidence_summary(
    evidence: &[Subtitles],
    subtitles_language: Option<&str>,
) -> SupporterSubtitlesAutoSyncSummary {
    let mut counted_ids = HashSet::new();
    let mut summary = SupporterSubtitlesAutoSyncSummary {
        matched_count: 0,
        offset_count: 0,
    };
    for subtitle in evidence {
        let language_matches = subtitles_language.map_or(true, |language| {
            subtitle.lang.eq_ignore_ascii_case(language)
        });
        if !counted_ids.insert(subtitle.id.as_str()) || !language_matches {
            continue;
        }

        let (sub_group, sub_group_offset) = sanitize_evidence(subtitle);
        if is_usable_evidence(sub_group, sub_group_offset) {
            summary.matched_count += 1;
            summary.offset_count += u32::from(sub_group_offset.is_some_and(|offset| offset != 0));
        }
    }

    summary
}

fn get_auto_sync<E: Env + 'static>(auto_sync: &SupporterSubtitlesAutoSync, token: &str) -> Effect {
    let request_id = auto_sync.request_id;
    let context = auto_sync.context.clone();
    let path = &auto_sync.request.path;
    let endpoint = auto_sync
        .request
        .base
        .join("subsync")
        .expect("url builder failed");
    let extra = path
        .extra
        .iter()
        .map(|extra_value| (extra_value.name.as_str(), extra_value.value.as_str()))
        .chain([("supporterToken", token)])
        .map(|(name, value)| (name.to_owned(), Value::from(value)))
        .collect::<Map<_, _>>();
    let request = Request::post(endpoint.as_str())
        .header(http::header::CONTENT_TYPE, "application/json")
        .body(json!({
            "type": path.r#type,
            "id": path.id,
            "extra": extra,
        }))
        .expect("request builder failed");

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
    auto_sync: &SupporterSubtitlesAutoSync,
) -> Effect {
    let request_id = auto_sync.request_id;
    let context = auto_sync.context.clone();
    let request = APIRequest::SupporterToken {
        auth_key: auth_key.clone(),
        audience: "subsync".to_owned(),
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
