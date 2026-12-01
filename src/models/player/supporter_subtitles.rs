use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use futures::{future, FutureExt, TryFutureExt};
use http::Request;
use percent_encoding::utf8_percent_encode;
use serde::Serialize;
use serde_json::{json, Map, Value};
use url::Url;

use crate::{
    constants::{
        OPEN_SUBTITLES_ADDON_ID, SUBTITLES_RESOURCE_NAME,
        SUPPORTER_SUBTITLES_MAX_APPENDED_PER_LANGUAGE, SUPPORTER_SUBTITLES_MAX_FALLBACK_CANDIDATES,
        SUPPORTER_SUBTITLES_MAX_OFFSET_MS, SUPPORTER_SUBTITLES_OFFSET_STEP_MS,
        SUPPORTER_TOKEN_RENEW_BEFORE_SECONDS, URI_COMPONENT_ENCODE_SET,
    },
    models::{
        common::{Loadable, ResourceError, ResourceLoadable},
        ctx::{CtxError, OtherError},
        player::{
            subtitle_alignment::{align_cues, decode_signature, parse_subtitle_cues, Reference},
            Player,
        },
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_offset_ms: Option<i64>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct LocalAddonTarget {
    base: Url,
    path: ResourcePath,
    subtitle_id: String,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct LocalCandidate {
    addon: Option<LocalAddonTarget>,
    url: Option<Url>,
    inline_cues: Option<Vec<(u64, u64)>>,
    inline_body: Option<String>,
}

#[derive(Clone, PartialEq, Debug)]
struct LocalAutoSync {
    references: Vec<Reference>,
    candidates: Vec<LocalCandidate>,
    candidate_index: usize,
    used_proxy: bool,
    attempt_index: usize,
    evaluated_any: bool,
    last_error: Option<CtxError>,
}

#[derive(Clone, PartialEq, Debug)]
enum AutoSyncMode {
    Remote {
        request: ResourceRequest,
        token_refetched: bool,
    },
    Local(LocalAutoSync),
}

#[derive(Clone, PartialEq, Debug)]
pub struct SupporterSubtitlesAutoSync {
    pub request_id: u64,
    pub context: SupporterSubtitlesAutoSyncContext,
    pub result: Loadable<SupporterSubtitlesAutoSyncSummary, CtxError>,
    args: Option<SupporterSubtitlesAutoSyncArgs>,
    mode: AutoSyncMode,
}

impl SupporterSubtitlesAutoSync {
    fn is_awaiting_remote(
        &self,
        request_id: u64,
        context: &SupporterSubtitlesAutoSyncContext,
    ) -> bool {
        self.request_id == request_id
            && self.context == *context
            && self.result.is_loading()
            && matches!(self.mode, AutoSyncMode::Remote { .. })
    }

    fn is_awaiting_local(&self, request_id: u64, attempt_index: usize) -> bool {
        self.request_id == request_id
            && self.result.is_loading()
            && matches!(
                &self.mode,
                AutoSyncMode::Local(local) if local.attempt_index == attempt_index
            )
    }

    fn remote_request(&self) -> Option<&ResourceRequest> {
        match &self.mode {
            AutoSyncMode::Remote { request, .. } => Some(request),
            AutoSyncMode::Local(_) => None,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct SupporterSubtitlesAutoSyncPending {
    args: Option<SupporterSubtitlesAutoSyncArgs>,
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
            args: auto_sync.args.clone(),
        });
        self.auto_sync = Some(auto_sync);

        changed
    }

    fn start_remote<E: Env + 'static>(
        &mut self,
        profile: &Profile,
        context: SupporterSubtitlesAutoSyncContext,
        request: ResourceRequest,
        args: Option<SupporterSubtitlesAutoSyncArgs>,
    ) -> Effects {
        self.pending_auto_sync = None;
        let mut auto_sync = SupporterSubtitlesAutoSync {
            request_id: self.next_request_id(),
            context,
            result: Loadable::Loading,
            args,
            mode: AutoSyncMode::Remote {
                request,
                token_refetched: false,
            },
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

struct ResolvedAddonSubtitle {
    resource_index: usize,
    subtitle_index: usize,
    base: Url,
    path: ResourcePath,
    id: String,
    lang: String,
    url: Url,
}

enum SubtitleLookup {
    Found(ResolvedAddonSubtitle),
    Loading,
    NotFound,
}

enum AutoSyncPlan {
    Waiting,
    Remote {
        context: SupporterSubtitlesAutoSyncContext,
        request: ResourceRequest,
    },
    Local {
        context: SupporterSubtitlesAutoSyncContext,
        candidates: Vec<LocalCandidate>,
    },
}

impl Player {
    pub fn auto_sync_ready(&self, profile: &Profile) -> bool {
        let Some(video_params) = self.video_params.as_ref() else {
            return false;
        };
        if self
            .auto_sync_resource(profile)
            .is_some_and(|resource| matches!(resource.content, Some(Loadable::Ready(_))))
        {
            return true;
        }
        video_params.embedded_subtitle_signature.is_some()
            && self.subtitles.iter().any(|resource| {
                matches!(
                    resource.content.as_ref(),
                    Some(Loadable::Ready(subtitles)) if !subtitles.is_empty()
                )
            })
    }

    pub(super) fn auto_sync<E: Env + 'static>(
        &mut self,
        profile: &Profile,
        args: Option<&SupporterSubtitlesAutoSyncArgs>,
    ) -> Effects {
        self.run_auto_sync::<E>(profile, args.cloned(), true)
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

        self.run_auto_sync::<E>(profile, pending.args, false)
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
            .filter(|auto_sync| auto_sync.is_awaiting_remote(request_id, context))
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
            .filter(|auto_sync| auto_sync.is_awaiting_remote(request_id, context))
        else {
            return Effects::none().unchanged();
        };

        if let AutoSyncMode::Remote {
            token_refetched, ..
        } = &mut auto_sync.mode
        {
            if !*token_refetched && is_token_rejection(result) {
                if let Ok(auth_key) = supporter_auth_key::<E>(profile) {
                    *token_refetched = true;
                    self.supporter_subtitles.token = None;
                    return Effects::one(get_supporter_token::<E>(auth_key, auto_sync)).unchanged();
                }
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

    pub(super) fn auto_sync_local_fetch_result<E: Env + 'static>(
        &mut self,
        profile: &Profile,
        request_id: u64,
        attempt_index: usize,
        result: &Result<String, CtxError>,
    ) -> Effects {
        let Some(auto_sync) = self
            .supporter_subtitles
            .auto_sync
            .as_mut()
            .filter(|auto_sync| auto_sync.is_awaiting_local(request_id, attempt_index))
        else {
            return Effects::none().unchanged();
        };

        let AutoSyncMode::Local(local) = &mut auto_sync.mode else {
            return Effects::none().unchanged();
        };

        let Some(candidate) = local.candidates.get(local.candidate_index) else {
            return Effects::none().unchanged();
        };

        let proxy_url = if !local.used_proxy {
            candidate.url.as_ref().and_then(|url| {
                streaming_server_subtitles_vtt_url(&profile.settings.streaming_server_url, url)
                    .filter(|proxy_url| proxy_url != url)
            })
        } else {
            None
        };

        match result {
            Ok(body) => {
                let cues = parse_subtitle_cues(body);
                if cues.is_empty() {
                    if let Some(proxy_url) = proxy_url {
                        local.used_proxy = true;
                        local.attempt_index += 1;
                        return Effects::one(fetch_local_subtitle::<E>(
                            request_id,
                            local.attempt_index,
                            &proxy_url,
                        ))
                        .unchanged();
                    }
                    local.evaluated_any = true;
                    local.candidate_index += 1;
                    local.used_proxy = false;
                } else {
                    local.evaluated_any = true;
                    if let Some(offset_ms) = align_cues(&local.references, &cues) {
                        let addon = candidate.addon.clone();
                        apply_local_match(&mut self.subtitles, addon.as_ref(), offset_ms);
                        auto_sync.result = Loadable::Ready(local_match_summary(offset_ms));
                        return Effects::none();
                    }
                    local.candidate_index += 1;
                    local.used_proxy = false;
                }
            }
            Err(error) => {
                if let Some(proxy_url) = proxy_url {
                    local.used_proxy = true;
                    local.attempt_index += 1;
                    return Effects::one(fetch_local_subtitle::<E>(
                        request_id,
                        local.attempt_index,
                        &proxy_url,
                    ))
                    .unchanged();
                }
                local.last_error = Some(error.clone());
                local.candidate_index += 1;
                local.used_proxy = false;
            }
        }

        self.step_local_auto_sync::<E>(false)
    }

    fn run_auto_sync<E: Env + 'static>(
        &mut self,
        profile: &Profile,
        args: Option<SupporterSubtitlesAutoSyncArgs>,
        deduplicate: bool,
    ) -> Effects {
        let Some(plan) = self.resolve_auto_sync_plan(profile, args.as_ref()) else {
            return Effects::none().unchanged();
        };

        match plan {
            AutoSyncPlan::Waiting => {
                self.supporter_subtitles.pending_auto_sync =
                    Some(SupporterSubtitlesAutoSyncPending { args });
                Effects::none().unchanged()
            }
            AutoSyncPlan::Remote { context, request } => {
                if deduplicate
                    && self
                        .supporter_subtitles
                        .auto_sync
                        .as_ref()
                        .is_some_and(|auto_sync| {
                            auto_sync.context == context
                                && auto_sync.result.is_loading()
                                && matches!(auto_sync.mode, AutoSyncMode::Remote { .. })
                        })
                {
                    return Effects::none().unchanged();
                }

                self.supporter_subtitles
                    .start_remote::<E>(profile, context, request, args)
            }
            AutoSyncPlan::Local {
                context,
                candidates,
            } => {
                if deduplicate
                    && self
                        .supporter_subtitles
                        .auto_sync
                        .as_ref()
                        .is_some_and(|auto_sync| {
                            auto_sync.context == context
                                && auto_sync.result.is_loading()
                                && matches!(
                                    &auto_sync.mode,
                                    AutoSyncMode::Local(local)
                                        if local.candidates.first() == candidates.first()
                                )
                        })
                {
                    return Effects::none().unchanged();
                }

                self.start_local_auto_sync::<E>(profile, context, candidates, args)
            }
        }
    }

    fn start_local_auto_sync<E: Env + 'static>(
        &mut self,
        profile: &Profile,
        context: SupporterSubtitlesAutoSyncContext,
        candidates: Vec<LocalCandidate>,
        args: Option<SupporterSubtitlesAutoSyncArgs>,
    ) -> Effects {
        self.supporter_subtitles.pending_auto_sync = None;
        let request_id = self.supporter_subtitles.next_request_id();

        if let Err(error) = supporter_auth_key::<E>(profile) {
            self.supporter_subtitles.auto_sync = Some(SupporterSubtitlesAutoSync {
                request_id,
                context,
                result: Loadable::Err(error),
                args,
                mode: AutoSyncMode::Local(LocalAutoSync {
                    references: Vec::new(),
                    candidates,
                    candidate_index: 0,
                    used_proxy: false,
                    attempt_index: 0,
                    evaluated_any: false,
                    last_error: None,
                }),
            });
            return Effects::none();
        }

        let references = context
            .embedded_subtitle_signature
            .as_deref()
            .and_then(decode_signature);
        let Some(references) = references else {
            self.supporter_subtitles.auto_sync = Some(SupporterSubtitlesAutoSync {
                request_id,
                context,
                result: Loadable::Ready(empty_summary()),
                args,
                mode: AutoSyncMode::Local(LocalAutoSync {
                    references: Vec::new(),
                    candidates,
                    candidate_index: 0,
                    used_proxy: false,
                    attempt_index: 0,
                    evaluated_any: false,
                    last_error: None,
                }),
            });
            return Effects::none();
        };

        self.supporter_subtitles.auto_sync = Some(SupporterSubtitlesAutoSync {
            request_id,
            context,
            result: Loadable::Loading,
            args,
            mode: AutoSyncMode::Local(LocalAutoSync {
                references,
                candidates,
                candidate_index: 0,
                used_proxy: false,
                attempt_index: 0,
                evaluated_any: false,
                last_error: None,
            }),
        });

        self.step_local_auto_sync::<E>(true)
    }

    fn step_local_auto_sync<E: Env + 'static>(&mut self, mark_loading_changed: bool) -> Effects {
        let Some(auto_sync) = self.supporter_subtitles.auto_sync.as_mut() else {
            return Effects::none().unchanged();
        };
        let request_id = auto_sync.request_id;
        let AutoSyncMode::Local(local) = &mut auto_sync.mode else {
            return Effects::none().unchanged();
        };

        while let Some(candidate) = local.candidates.get(local.candidate_index) {
            let inline_cues = if let Some(cues) = candidate.inline_cues.as_deref() {
                Some(cues.to_vec())
            } else {
                candidate.inline_body.as_deref().map(parse_subtitle_cues)
            };

            if let Some(cues) = inline_cues {
                local.evaluated_any = true;
                if let Some(offset_ms) = align_cues(&local.references, &cues) {
                    let addon = candidate.addon.clone();
                    apply_local_match(&mut self.subtitles, addon.as_ref(), offset_ms);
                    auto_sync.result = Loadable::Ready(local_match_summary(offset_ms));
                    return Effects::none();
                }
                local.candidate_index += 1;
                local.used_proxy = false;
                continue;
            }

            if let Some(url) = candidate.url.clone() {
                local.attempt_index += 1;
                let effects = Effects::one(fetch_local_subtitle::<E>(
                    request_id,
                    local.attempt_index,
                    &url,
                ));
                return if mark_loading_changed {
                    effects
                } else {
                    effects.unchanged()
                };
            }

            local.candidate_index += 1;
            local.used_proxy = false;
        }

        auto_sync.result = if local.evaluated_any {
            Loadable::Ready(empty_summary())
        } else if let Some(error) = local.last_error.clone() {
            Loadable::Err(error)
        } else {
            Loadable::Ready(empty_summary())
        };
        Effects::none()
    }

    fn resolve_auto_sync_plan(
        &self,
        profile: &Profile,
        args: Option<&SupporterSubtitlesAutoSyncArgs>,
    ) -> Option<AutoSyncPlan> {
        let subtitles_language = auto_sync_language(args);
        let inline_cues = args.and_then(|args| args.subtitle_cues.clone());
        let inline_body = args.and_then(|args| args.subtitle_body.clone());
        let has_inline = inline_cues.is_some() || inline_body.is_some();
        let explicit_addon = args.and_then(|args| args.addon_transport_url.as_ref());
        let explicit_id = args
            .and_then(|args| args.subtitle_id.as_deref())
            .filter(|id| !id.is_empty());
        let explicit_url = args.and_then(|args| args.subtitle_url.as_ref());
        let has_explicit_target =
            explicit_addon.is_some() || explicit_id.is_some() || explicit_url.is_some();

        if has_inline {
            if self.video_params.is_none() {
                return Some(AutoSyncPlan::Waiting);
            }
            let lookup = if has_explicit_target {
                self.resolve_explicit_subtitle(
                    explicit_addon,
                    explicit_id,
                    explicit_url,
                    subtitles_language.as_deref(),
                )
            } else {
                self.resolve_active_track_subtitle()
            };
            let resolved = match lookup {
                SubtitleLookup::Loading => return Some(AutoSyncPlan::Waiting),
                SubtitleLookup::Found(sub) if !is_open_subtitles_base(profile, &sub.base) => {
                    Some(sub)
                }
                _ => None,
            };
            return Some(self.build_local_plan(
                profile,
                resolved,
                explicit_url.cloned(),
                inline_cues,
                inline_body,
                subtitles_language,
            ));
        }

        if has_explicit_target {
            if explicit_addon.is_some_and(|url| is_open_subtitles_base(profile, url)) {
                return self.resolve_remote_plan(profile, subtitles_language);
            }
            match self.resolve_explicit_subtitle(
                explicit_addon,
                explicit_id,
                explicit_url,
                subtitles_language.as_deref(),
            ) {
                SubtitleLookup::Found(sub) => {
                    if is_open_subtitles_base(profile, &sub.base) {
                        return self.resolve_remote_plan(profile, subtitles_language);
                    }
                    if self.video_params.is_none() {
                        return Some(AutoSyncPlan::Waiting);
                    }
                    return Some(self.build_local_plan(
                        profile,
                        Some(sub),
                        None,
                        None,
                        None,
                        subtitles_language,
                    ));
                }
                SubtitleLookup::Loading => return Some(AutoSyncPlan::Waiting),
                SubtitleLookup::NotFound => {
                    if let Some(url) = explicit_url {
                        if self.video_params.is_none() {
                            return Some(AutoSyncPlan::Waiting);
                        }
                        return Some(self.build_local_plan(
                            profile,
                            None,
                            Some(url.clone()),
                            None,
                            None,
                            subtitles_language,
                        ));
                    }
                    return None;
                }
            }
        }

        match self.resolve_active_track_subtitle() {
            SubtitleLookup::Found(sub) if !is_open_subtitles_base(profile, &sub.base) => {
                if self.video_params.is_none() {
                    return Some(AutoSyncPlan::Waiting);
                }
                return Some(self.build_local_plan(
                    profile,
                    Some(sub),
                    None,
                    None,
                    None,
                    subtitles_language,
                ));
            }
            SubtitleLookup::Loading => return Some(AutoSyncPlan::Waiting),
            _ => {}
        }

        if open_subtitles_transport_url(profile).is_some() {
            return self.resolve_remote_plan(profile, subtitles_language);
        }

        match self.resolve_first_non_open_subtitles(profile, subtitles_language.as_deref()) {
            SubtitleLookup::Found(sub) => {
                if self.video_params.is_none() {
                    return Some(AutoSyncPlan::Waiting);
                }
                Some(self.build_local_plan(
                    profile,
                    Some(sub),
                    None,
                    None,
                    None,
                    subtitles_language,
                ))
            }
            SubtitleLookup::Loading => Some(AutoSyncPlan::Waiting),
            SubtitleLookup::NotFound => {
                if self.video_params.is_none()
                    && self.subtitles.is_empty()
                    && self
                        .selected
                        .as_ref()
                        .and_then(|selected| selected.subtitles_path.as_ref())
                        .is_some()
                {
                    Some(AutoSyncPlan::Waiting)
                } else {
                    None
                }
            }
        }
    }

    fn resolve_remote_plan(
        &self,
        profile: &Profile,
        subtitles_language: Option<String>,
    ) -> Option<AutoSyncPlan> {
        let resource = self.auto_sync_resource(profile)?;
        match resource.content.as_ref() {
            None | Some(Loadable::Loading) => Some(AutoSyncPlan::Waiting),
            Some(Loadable::Ready(_)) if self.video_params.is_none() => Some(AutoSyncPlan::Waiting),
            Some(Loadable::Ready(_)) => self
                .auto_sync_request(profile, subtitles_language)
                .map(|(context, request)| AutoSyncPlan::Remote { context, request }),
            Some(Loadable::Err(_)) => None,
        }
    }

    fn build_local_plan(
        &self,
        profile: &Profile,
        resolved: Option<ResolvedAddonSubtitle>,
        fallback_url: Option<Url>,
        inline_cues: Option<Vec<(u64, u64)>>,
        inline_body: Option<String>,
        subtitles_language: Option<String>,
    ) -> AutoSyncPlan {
        let video_fps_milli = self
            .video_params
            .as_ref()
            .and_then(|params| params.fps_milli)
            .filter(|fps_milli| *fps_milli > 0);
        let video_duration_ms = self
            .library_item
            .as_ref()
            .map(|library_item| library_item.state.duration)
            .filter(|duration_ms| *duration_ms > 0);
        let embedded_subtitle_signature = self
            .video_params
            .as_ref()
            .and_then(|params| params.embedded_subtitle_signature.clone());

        let (base, path, active_candidate) = match &resolved {
            Some(sub) => (
                sub.base.clone(),
                sub.path.clone(),
                LocalCandidate {
                    addon: Some(LocalAddonTarget {
                        base: sub.base.clone(),
                        path: sub.path.clone(),
                        subtitle_id: sub.id.clone(),
                    }),
                    url: Some(sub.url.clone()),
                    inline_cues,
                    inline_body,
                },
            ),
            None => {
                let base = fallback_url
                    .clone()
                    .unwrap_or_else(|| Url::parse("local://subtitles").expect("local url"));
                let path = self
                    .selected
                    .as_ref()
                    .and_then(|selected| selected.subtitles_path.as_ref())
                    .map(|path| ResourcePath::without_extra(&path.resource, &path.r#type, &path.id))
                    .unwrap_or_else(|| {
                        ResourcePath::without_extra(SUBTITLES_RESOURCE_NAME, "local", "local")
                    });
                (
                    base,
                    path,
                    LocalCandidate {
                        addon: None,
                        url: fallback_url,
                        inline_cues,
                        inline_body,
                    },
                )
            }
        };

        let mut candidates = vec![active_candidate];
        if let Some(active) = resolved.as_ref() {
            candidates.extend(self.same_language_fallback_candidates(profile, active));
        }

        let context = SupporterSubtitlesAutoSyncContext {
            base,
            path,
            video_fps_milli,
            video_duration_ms,
            subtitles_language,
            embedded_subtitle_signature,
        };

        AutoSyncPlan::Local {
            context,
            candidates,
        }
    }

    fn same_language_fallback_candidates(
        &self,
        profile: &Profile,
        active: &ResolvedAddonSubtitle,
    ) -> Vec<LocalCandidate> {
        if active.lang.is_empty() {
            return Vec::new();
        }

        let mut seen_ids = HashSet::new();
        seen_ids.insert((active.base.clone(), active.id.clone()));
        let mut seen_urls = HashSet::new();
        seen_urls.insert(active.url.clone());

        let mut fallbacks = Vec::with_capacity(SUPPORTER_SUBTITLES_MAX_FALLBACK_CANDIDATES);

        if let Some(resource) = self.subtitles.get(active.resource_index) {
            if let Some(Loadable::Ready(subtitles)) = resource.content.as_ref() {
                let path = ResourcePath::without_extra(
                    &resource.request.path.resource,
                    &resource.request.path.r#type,
                    &resource.request.path.id,
                );
                let ordered =
                    (active.subtitle_index + 1..subtitles.len()).chain(0..active.subtitle_index);
                for index in ordered {
                    if fallbacks.len() >= SUPPORTER_SUBTITLES_MAX_FALLBACK_CANDIDATES {
                        break;
                    }
                    let subtitle = &subtitles[index];
                    if !subtitle.lang.eq_ignore_ascii_case(&active.lang) {
                        continue;
                    }
                    if seen_ids.contains(&(resource.request.base.clone(), subtitle.id.clone()))
                        || seen_urls.contains(&subtitle.url)
                    {
                        continue;
                    }
                    seen_ids.insert((resource.request.base.clone(), subtitle.id.clone()));
                    seen_urls.insert(subtitle.url.clone());
                    fallbacks.push(LocalCandidate {
                        addon: Some(LocalAddonTarget {
                            base: resource.request.base.clone(),
                            path: path.clone(),
                            subtitle_id: subtitle.id.clone(),
                        }),
                        url: Some(subtitle.url.clone()),
                        inline_cues: None,
                        inline_body: None,
                    });
                }
            }
        }

        if fallbacks.len() < SUPPORTER_SUBTITLES_MAX_FALLBACK_CANDIDATES {
            for (resource_index, resource) in self.subtitles.iter().enumerate() {
                if resource_index == active.resource_index
                    || is_open_subtitles_base(profile, &resource.request.base)
                {
                    continue;
                }
                let Some(Loadable::Ready(subtitles)) = resource.content.as_ref() else {
                    continue;
                };
                let path = ResourcePath::without_extra(
                    &resource.request.path.resource,
                    &resource.request.path.r#type,
                    &resource.request.path.id,
                );
                for subtitle in subtitles {
                    if fallbacks.len() >= SUPPORTER_SUBTITLES_MAX_FALLBACK_CANDIDATES {
                        return fallbacks;
                    }
                    if !subtitle.lang.eq_ignore_ascii_case(&active.lang) {
                        continue;
                    }
                    if seen_ids.contains(&(resource.request.base.clone(), subtitle.id.clone()))
                        || seen_urls.contains(&subtitle.url)
                    {
                        continue;
                    }
                    seen_ids.insert((resource.request.base.clone(), subtitle.id.clone()));
                    seen_urls.insert(subtitle.url.clone());
                    fallbacks.push(LocalCandidate {
                        addon: Some(LocalAddonTarget {
                            base: resource.request.base.clone(),
                            path: path.clone(),
                            subtitle_id: subtitle.id.clone(),
                        }),
                        url: Some(subtitle.url.clone()),
                        inline_cues: None,
                        inline_body: None,
                    });
                }
            }
        }

        fallbacks
    }

    fn resolve_explicit_subtitle(
        &self,
        addon_url: Option<&Url>,
        subtitle_id: Option<&str>,
        subtitle_url: Option<&Url>,
        language: Option<&str>,
    ) -> SubtitleLookup {
        if let Some(id) = subtitle_id {
            match self.resolve_subtitle_by_id(addon_url, id) {
                SubtitleLookup::NotFound => {}
                lookup => return lookup,
            }
        }
        if let Some(url) = subtitle_url {
            match self.resolve_subtitle_by_url(addon_url, url) {
                SubtitleLookup::NotFound => {}
                lookup => return lookup,
            }
        }
        if let Some(addon_url) = addon_url {
            if subtitle_id.is_none() && subtitle_url.is_none() {
                return self.resolve_first_in_addon(addon_url, language);
            }
        }
        SubtitleLookup::NotFound
    }

    fn resolve_active_track_subtitle(&self) -> SubtitleLookup {
        let Some(track) = self
            .stream_state
            .as_ref()
            .and_then(|state| state.subtitle_track.as_ref())
            .filter(|track| !track.embedded && !track.id.is_empty())
        else {
            return SubtitleLookup::NotFound;
        };

        self.resolve_subtitle_by_id(None, &track.id)
    }

    fn resolve_subtitle_by_id(&self, addon_url: Option<&Url>, id: &str) -> SubtitleLookup {
        for (resource_index, resource) in self.subtitles.iter().enumerate() {
            if addon_url.is_some_and(|url| *url != resource.request.base) {
                continue;
            }
            if let Some(position) = id
                .strip_prefix(resource.request.base.as_str())
                .and_then(|rest| rest.strip_prefix('_'))
                .and_then(|suffix| suffix.parse::<usize>().ok())
            {
                match resource.content.as_ref() {
                    None | Some(Loadable::Loading) => return SubtitleLookup::Loading,
                    Some(Loadable::Ready(subtitles)) => {
                        if let Some(subtitle) = subtitles.get(position) {
                            return SubtitleLookup::Found(resolved_subtitle(
                                resource_index,
                                position,
                                resource,
                                subtitle,
                            ));
                        }
                    }
                    Some(Loadable::Err(_)) => {}
                }
            }
        }

        let mut saw_loading = false;
        for (resource_index, resource) in self.subtitles.iter().enumerate() {
            if addon_url.is_some_and(|url| *url != resource.request.base) {
                continue;
            }
            match resource.content.as_ref() {
                Some(Loadable::Ready(subtitles)) => {
                    if let Some((subtitle_index, subtitle)) = subtitles
                        .iter()
                        .enumerate()
                        .find(|(_, subtitle)| subtitle.id == id)
                    {
                        return SubtitleLookup::Found(resolved_subtitle(
                            resource_index,
                            subtitle_index,
                            resource,
                            subtitle,
                        ));
                    }
                }
                None | Some(Loadable::Loading) => saw_loading = true,
                Some(Loadable::Err(_)) => {}
            }
        }

        if saw_loading {
            SubtitleLookup::Loading
        } else {
            SubtitleLookup::NotFound
        }
    }

    fn resolve_subtitle_by_url(&self, addon_url: Option<&Url>, url: &Url) -> SubtitleLookup {
        let mut saw_loading = false;
        for (resource_index, resource) in self.subtitles.iter().enumerate() {
            if addon_url.is_some_and(|addon_url| *addon_url != resource.request.base) {
                continue;
            }
            match resource.content.as_ref() {
                Some(Loadable::Ready(subtitles)) => {
                    if let Some((subtitle_index, subtitle)) = subtitles
                        .iter()
                        .enumerate()
                        .find(|(_, subtitle)| subtitle.url == *url)
                    {
                        return SubtitleLookup::Found(resolved_subtitle(
                            resource_index,
                            subtitle_index,
                            resource,
                            subtitle,
                        ));
                    }
                }
                None | Some(Loadable::Loading) => saw_loading = true,
                Some(Loadable::Err(_)) => {}
            }
        }

        if saw_loading {
            SubtitleLookup::Loading
        } else {
            SubtitleLookup::NotFound
        }
    }

    fn resolve_first_in_addon(&self, addon_url: &Url, language: Option<&str>) -> SubtitleLookup {
        let mut saw_loading = false;
        for (resource_index, resource) in self.subtitles.iter().enumerate() {
            if resource.request.base != *addon_url {
                continue;
            }
            match resource.content.as_ref() {
                Some(Loadable::Ready(subtitles)) => {
                    let subtitle = match language {
                        Some(language) => subtitles
                            .iter()
                            .enumerate()
                            .find(|(_, subtitle)| subtitle.lang.eq_ignore_ascii_case(language)),
                        None => subtitles.first().map(|subtitle| (0, subtitle)),
                    };
                    if let Some((subtitle_index, subtitle)) = subtitle {
                        return SubtitleLookup::Found(resolved_subtitle(
                            resource_index,
                            subtitle_index,
                            resource,
                            subtitle,
                        ));
                    }
                }
                None | Some(Loadable::Loading) => saw_loading = true,
                Some(Loadable::Err(_)) => {}
            }
        }

        if saw_loading {
            SubtitleLookup::Loading
        } else {
            SubtitleLookup::NotFound
        }
    }

    fn resolve_first_non_open_subtitles(
        &self,
        profile: &Profile,
        language: Option<&str>,
    ) -> SubtitleLookup {
        let mut saw_loading = false;
        for (resource_index, resource) in self.subtitles.iter().enumerate() {
            if is_open_subtitles_base(profile, &resource.request.base) {
                continue;
            }
            match resource.content.as_ref() {
                Some(Loadable::Ready(subtitles)) => {
                    let subtitle = match language {
                        Some(language) => subtitles
                            .iter()
                            .enumerate()
                            .find(|(_, subtitle)| subtitle.lang.eq_ignore_ascii_case(language)),
                        None => subtitles.first().map(|subtitle| (0, subtitle)),
                    };
                    if let Some((subtitle_index, subtitle)) = subtitle {
                        return SubtitleLookup::Found(resolved_subtitle(
                            resource_index,
                            subtitle_index,
                            resource,
                            subtitle,
                        ));
                    }
                }
                None | Some(Loadable::Loading) => saw_loading = true,
                Some(Loadable::Err(_)) => {}
            }
        }

        if saw_loading {
            SubtitleLookup::Loading
        } else {
            SubtitleLookup::NotFound
        }
    }

    fn auto_sync_resource(&self, profile: &Profile) -> Option<&ResourceLoadable<Vec<Subtitles>>> {
        let subtitles_path = self.selected.as_ref()?.subtitles_path.as_ref()?;
        let addon_url = open_subtitles_transport_url(profile)?;

        self.subtitles.iter().find(|resource| {
            resource.request.base == *addon_url && resource.request.path.eq_no_extra(subtitles_path)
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
        let embedded_subtitle_signature = video_params.embedded_subtitle_signature.clone();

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

fn open_subtitles_transport_url(profile: &Profile) -> Option<&Url> {
    profile
        .addons
        .iter()
        .find(|addon| addon.flags.official && addon.manifest.id == OPEN_SUBTITLES_ADDON_ID)
        .map(|addon| &addon.transport_url)
}

fn is_open_subtitles_base(profile: &Profile, base: &Url) -> bool {
    open_subtitles_transport_url(profile) == Some(base)
}

fn resolved_subtitle(
    resource_index: usize,
    subtitle_index: usize,
    resource: &ResourceLoadable<Vec<Subtitles>>,
    subtitle: &Subtitles,
) -> ResolvedAddonSubtitle {
    ResolvedAddonSubtitle {
        resource_index,
        subtitle_index,
        base: resource.request.base.clone(),
        path: ResourcePath::without_extra(
            &resource.request.path.resource,
            &resource.request.path.r#type,
            &resource.request.path.id,
        ),
        id: subtitle.id.clone(),
        lang: subtitle.lang.clone(),
        url: subtitle.url.clone(),
    }
}

fn empty_summary() -> SupporterSubtitlesAutoSyncSummary {
    SupporterSubtitlesAutoSyncSummary {
        matched_count: 0,
        offset_count: 0,
        matched_offset_ms: None,
    }
}

fn local_match_summary(offset_ms: i64) -> SupporterSubtitlesAutoSyncSummary {
    SupporterSubtitlesAutoSyncSummary {
        matched_count: 1,
        offset_count: u32::from(offset_ms != 0),
        matched_offset_ms: Some(offset_ms),
    }
}

fn apply_local_match(
    subtitles: &mut [ResourceLoadable<Vec<Subtitles>>],
    addon: Option<&LocalAddonTarget>,
    offset_ms: i64,
) {
    clear_evidence(subtitles);
    let Some(target) = addon else {
        return;
    };
    for resource in subtitles {
        if resource.request.base != target.base || !resource.request.path.eq_no_extra(&target.path)
        {
            continue;
        }
        if let Some(Loadable::Ready(items)) = resource.content.as_mut() {
            if let Some(subtitle) = items
                .iter_mut()
                .find(|subtitle| subtitle.id == target.subtitle_id)
            {
                subtitle.sub_group = Some(0);
                subtitle.sub_group_offset = Some(offset_ms);
                break;
            }
        }
    }
}

fn streaming_server_subtitles_vtt_url(
    streaming_server_url: &Url,
    subtitle_url: &Url,
) -> Option<Url> {
    if !matches!(streaming_server_url.scheme(), "http" | "https")
        || !matches!(subtitle_url.scheme(), "http" | "https")
    {
        return None;
    }
    let mut url = streaming_server_url.join("subtitles.vtt").ok()?;
    let encoded = utf8_percent_encode(subtitle_url.as_str(), URI_COMPONENT_ENCODE_SET);
    url.set_query(Some(&format!("from={encoded}")));
    Some(url)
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
    let mut summary = empty_summary();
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

fn fetch_local_subtitle<E: Env + 'static>(
    request_id: u64,
    attempt_index: usize,
    url: &Url,
) -> Effect {
    match Request::get(url.as_str()).body(()) {
        Ok(request) => EffectFuture::Concurrent(
            E::fetch_text(request)
                .map_err(CtxError::from)
                .map(move |result| {
                    Msg::Internal(Internal::SupporterSubtitlesLocalFetchResult(
                        request_id,
                        attempt_index,
                        result,
                    ))
                })
                .boxed_env(),
        )
        .into(),
        Err(error) => Effect::Msg(Box::new(Msg::Internal(
            Internal::SupporterSubtitlesLocalFetchResult(
                request_id,
                attempt_index,
                Err(CtxError::from(EnvError::Fetch(error.to_string()))),
            ),
        ))),
    }
}

fn get_auto_sync<E: Env + 'static>(auto_sync: &SupporterSubtitlesAutoSync, token: &str) -> Effect {
    let request_id = auto_sync.request_id;
    let context = auto_sync.context.clone();
    let remote_request = auto_sync
        .remote_request()
        .expect("remote auto sync request missing");
    let path = &remote_request.path;
    let endpoint = remote_request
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
