use std::{
    collections::HashMap,
    sync::{OnceLock, RwLock},
    time::Duration,
};

use chrono::{offset::TimeZone, DateTime, Utc};
use futures::{future, Future, FutureExt, TryFutureExt};
use gloo_utils::format::JsValueSerdeExt;
use http::{Method, Request};
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::json;

use tracing::trace;
use url::Url;

use wasm_bindgen::{closure::Closure, prelude::wasm_bindgen, JsCast, JsValue};
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::WorkerGlobalScope;

use stremio_core::{
    analytics::Analytics,
    models::{ctx::Ctx, streaming_server::StreamingServer},
    runtime::{
        msg::{Action, ActionCtx, Event},
        Env, EnvError, EnvFuture, EnvFutureExt, TryEnvFuture,
    },
    types::{api::AuthRequest, remote_config::ClientInfo, resource::StreamSource},
};

use crate::{event::UIEvent, model::WebModel};

const UNKNOWN_ERROR: &str = "Unknown Error";
const INSTALLATION_ID_STORAGE_KEY: &str = "installation_id";
const MAX_FETCH_TEXT_BYTES: usize = 4 * 1024 * 1024;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(catch, js_namespace = ["self"])]
    async fn download_command(method: &str, arg: JsValue) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(js_namespace = ["self"], js_name = app_version)]
    static APP_VERSION: String;
    #[wasm_bindgen(js_namespace = ["self"], js_name = shell_version)]
    static SHELL_VERSION: Option<String>;
    #[wasm_bindgen(js_namespace = ["self"], js_name = client_info)]
    static CLIENT_INFO: Option<String>;
    #[wasm_bindgen(catch, js_namespace = ["self"])]
    async fn get_location_hash() -> Result<JsValue, JsValue>;
    #[wasm_bindgen(catch, js_namespace = ["self"])]
    async fn local_storage_get_item(key: String) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(catch, js_namespace = ["self"])]
    async fn local_storage_set_item(key: String, value: String) -> Result<(), JsValue>;
    #[wasm_bindgen(catch, js_namespace = ["self"])]
    async fn local_storage_remove_item(key: String) -> Result<(), JsValue>;
}

static INSTALLATION_ID: Lazy<RwLock<Option<String>>> = Lazy::new(Default::default);
static VISIT_ID: Lazy<String> = Lazy::new(|| hex::encode(WebEnv::random_buffer(10)));
static ANALYTICS: Lazy<Analytics<WebEnv>> = Lazy::new(Default::default);

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HostClientInfo {
    platform: Option<String>,
    os: Option<String>,
    notification_templates: Option<Vec<String>>,
}

static HOST_CLIENT_INFO: OnceLock<HostClientInfo> = OnceLock::new();

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AnalyticsContext {
    app_type: String,
    app_version: String,
    server_version: Option<String>,
    shell_version: Option<String>,
    system_language: Option<String>,
    app_language: String,
    #[serde(rename = "installationID")]
    installation_id: String,
    #[serde(rename = "visitID")]
    visit_id: String,
    #[serde(rename = "url")]
    path: String,
}

pub enum WebEnv {}

impl WebEnv {
    /// Sets panic hook, enables logging
    pub fn init() -> TryEnvFuture<()> {
        WebEnv::migrate_storage_schema()
            .inspect(|migration_result| trace!("Migration result: {migration_result:?}",))
            .and_then(|_| WebEnv::get_storage::<String>(INSTALLATION_ID_STORAGE_KEY))
            .inspect(|installation_id_result| trace!("Migration: {installation_id_result:?}"))
            .map_ok(|installation_id| {
                installation_id.or_else(|| Some(hex::encode(WebEnv::random_buffer(10))))
            })
            .and_then(|installation_id| {
                *INSTALLATION_ID
                    .write()
                    .expect("installation id write failed") = installation_id;
                WebEnv::set_storage(
                    INSTALLATION_ID_STORAGE_KEY,
                    Some(&*INSTALLATION_ID.read().expect("installation id read failed")),
                )
            })
            .inspect_ok(|_| {
                WebEnv::set_interval(
                    || WebEnv::exec_concurrent(WebEnv::send_next_analytics_batch()),
                    Duration::from_secs(30),
                );
            })
            .boxed_local()
    }
    pub fn get_location_hash() -> EnvFuture<'static, String> {
        get_location_hash()
            .map(|location_hash| {
                location_hash
                    .ok()
                    .and_then(|location_hash| location_hash.as_string())
                    .unwrap_or_default()
            })
            .boxed_env()
    }
    pub fn ui_event_analytics(event: &UIEvent) -> (String, serde_json::Value) {
        match event {
            UIEvent::LocationPathChanged { prev_path } => (
                "stateChange".to_owned(),
                json!({ "previousURL": sanitize_location_path(prev_path) }),
            ),
            UIEvent::Search {
                query,
                responses_count,
            } => (
                "search".to_owned(),
                json!({ "query": query, "rows": responses_count }),
            ),
            UIEvent::Share { url } => ("share".to_owned(), json!({ "url": url })),
            UIEvent::StreamClicked { stream } => (
                "streamClicked".to_owned(),
                json!({
                    "type": match &stream.source {
                        StreamSource::Url { .. } => "Url",
                        StreamSource::YouTube { .. } => "YouTube",
                        StreamSource::Torrent { .. } => "Torrent",
                        StreamSource::Rar { .. } => "Rar",
                        StreamSource::Zip { .. } => "Zip",
                        StreamSource::Zip7 { .. } => "7zip",
                        StreamSource::Tgz { .. } => "Tgz",
                        StreamSource::Tar { .. } => "Tar",
                        StreamSource::Nzb { .. } => "Nzb",
                        StreamSource::External { .. } => "External",
                        StreamSource::PlayerFrame { .. } => "PlayerFrame",
                        StreamSource::None { .. } =>  "None",
                    }
                }),
            ),
        }
    }
    pub fn core_event_analytics(event: &Event) -> Option<(String, serde_json::Value)> {
        let analytics = match event {
            Event::UserAuthenticated { auth_request } => (
                "login".to_owned(),
                json!({
                    "type": match auth_request {
                        AuthRequest::Login { facebook, .. } if *facebook => "facebook",
                        AuthRequest::Login { .. } => "login",
                        AuthRequest::Facebook { .. } => "authWithFacebook",
                        AuthRequest::Apple { .. } => "authWithApple",
                        AuthRequest::LoginWithToken { .. } => "loginWithToken",
                        AuthRequest::Register { .. } => "register",
                    },
                }),
            ),
            Event::AddonInstalled { transport_url, id } => (
                "installAddon".to_owned(),
                json!({
                    "addonTransportUrl": transport_url,
                    "addonID": id
                }),
            ),
            Event::AddonUninstalled { transport_url, id } => (
                "removeAddon".to_owned(),
                json!({
                    "addonTransportUrl": transport_url,
                    "addonID": id
                }),
            ),
            Event::PlayerPlaying { load_time, context } => (
                "playerPlaying".to_owned(),
                json!({
                    "loadTime": load_time,
                    "player": context
                }),
            ),
            Event::PlayerStopped { context } => {
                ("playerStopped".to_owned(), json!({ "player": context }))
            }
            Event::PlayerEnded {
                context,
                is_binge_enabled,
                is_playing_next_video,
            } => (
                "playerEnded".to_owned(),
                json!({
                   "player": context,
                   "isBingeEnabled": is_binge_enabled,
                   "isPlayingNextVideo": is_playing_next_video
                }),
            ),
            Event::TraktPlaying { context } => {
                ("traktPlaying".to_owned(), json!({ "player": context }))
            }
            Event::TraktPaused { context } => {
                ("traktPaused".to_owned(), json!({ "player": context }))
            }
            _ => return None,
        };
        Some(analytics)
    }
    pub fn core_action_analytics(
        action: &Action,
        model: &WebModel,
    ) -> Option<(String, serde_json::Value)> {
        let analytics = match action {
            Action::Ctx(ActionCtx::AddToLibrary(meta_preview)) => {
                let library_item = model.ctx.library.items.get(&meta_preview.id);
                (
                    "addToLib".to_owned(),
                    json!({
                        "libItemID":  &meta_preview.id,
                        "libItemType": &meta_preview.r#type,
                        "libItemName": &meta_preview.name,
                        "wasTemp": library_item.map(|library_item| library_item.temp).unwrap_or_default(),
                        "isReadded": library_item.map(|library_item| library_item.removed).unwrap_or_default(),
                    }),
                )
            }
            Action::Ctx(ActionCtx::RemoveFromLibrary(id)) => {
                match model.ctx.library.items.get(id) {
                    Some(library_item) => (
                        "removeFromLib".to_owned(),
                        json!({
                            "libItemID":  &library_item.id,
                            "libItemType": &library_item.r#type,
                            "libItemName": &library_item.name,
                        }),
                    ),
                    _ => return None,
                }
            }
            Action::Ctx(ActionCtx::Logout) => ("logout".to_owned(), serde_json::Value::Null),
            _ => return None,
        };
        Some(analytics)
    }
    pub fn emit_to_analytics(name: String, data: serde_json::Value, model: &WebModel, path: &str) {
        ANALYTICS.emit(name, data, &model.ctx, &model.streaming_server, path);
    }
    pub fn send_next_analytics_batch() -> impl Future<Output = ()> {
        ANALYTICS.send_next_batch()
    }

    /// Timeout: in milliseconds
    pub fn set_interval<F: FnMut() + 'static>(func: F, timeout: Duration) -> i32 {
        pub const DEFAULT_MILLISECONDS: i32 = 30 * 1000;

        let func = Closure::wrap(Box::new(func) as Box<dyn FnMut()>);
        let interval_id = global()
            .set_interval_with_callback_and_timeout_and_arguments_0(
                func.as_ref().unchecked_ref(),
                i32::try_from(timeout.as_millis()).unwrap_or(DEFAULT_MILLISECONDS),
            )
            .expect("set interval failed");
        func.forget();
        interval_id
    }

    #[allow(dead_code)]
    pub fn clear_interval(id: i32) {
        global().clear_interval_with_handle(id);
    }

    #[allow(dead_code)]
    pub fn clear_timeout(id: i32) {
        global().clear_timeout_with_handle(id);
    }

    pub fn random_buffer(len: usize) -> Vec<u8> {
        let mut buffer = vec![0u8; len];
        getrandom::getrandom(buffer.as_mut_slice()).expect("generate random buffer failed");
        buffer
    }
}

impl stremio_core::runtime::PlatformDownloaders for WebEnv {}

impl Env for WebEnv {
    fn download_command(
        method: &'static str,
        args: serde_json::Value,
    ) -> TryEnvFuture<serde_json::Value> {
        async move {
            let args = <JsValue as JsValueSerdeExt>::from_serde(&args)?;
            let result = download_command(method, args).await.map_err(|error| {
                EnvError::Other(
                    error
                        .as_string()
                        .or_else(|| {
                            error
                                .dyn_into::<js_sys::Error>()
                                .ok()
                                .map(|e| String::from(e.message()))
                        })
                        .unwrap_or_else(|| "Download failed".into()),
                )
            })?;
            Ok(JsValueSerdeExt::into_serde(&result)?)
        }
        .boxed_local()
    }

    fn fetch<IN, OUT>(request: Request<IN>) -> TryEnvFuture<OUT>
    where
        IN: Serialize,
        for<'de> OUT: Deserialize<'de> + 'static,
    {
        let (parts, body) = request.into_parts();
        let url = parts.uri.to_string();
        let method = parts.method.as_str();
        let body = match serde_json::to_string(&body) {
            Ok(ref body) if body != "null" && parts.method != Method::GET => {
                let js_value = JsValue::from_str(body);
                Some(js_value)
            }
            _ => None,
        };
        let mut request_options = web_sys::RequestInit::new();
        request_options.method(method).body(body.as_ref());
        if !parts.headers.is_empty() {
            let mut headers = HashMap::new();
            for (key, value) in parts.headers.iter() {
                let key = key.as_str().to_owned();
                let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
                headers.entry(key).or_insert_with(Vec::new).push(value);
            }
            let headers = <JsValue as JsValueSerdeExt>::from_serde(&headers)
                .expect("WebEnv::fetch: JsValue from Headers failed to be built");
            request_options.headers(&headers);
        }

        let request = web_sys::Request::new_with_str_and_init(&url, &request_options)
            .expect("request builder failed");

        let promise = global().fetch_with_request(&request);
        async move {
            let js_fut = JsFuture::from(promise);
            let resp = js_fut.await.map_err(|error| {
                tracing::error!(
                    "{:?}\n Method: {} Url: {} {body_nobody}",
                    error
                        .clone()
                        .dyn_into::<js_sys::Error>()
                        .map(|error| String::from(error.message()))
                        .unwrap_or_else(|_err| {
                            tracing::error!("Failed to dyn_into Js Error, use '{UNKNOWN_ERROR}'");
                            UNKNOWN_ERROR.to_owned()
                        }),
                    parts.method,
                    url,
                    body_nobody = if Method::GET == parts.method {
                        "".to_owned()
                    } else {
                        let body_content = body
                            .map(|js_value| js_value.as_string().unwrap_or_default())
                            .unwrap_or_default();

                        if body_content.is_empty() {
                            "\nNo JSON body".to_owned()
                        } else {
                            format!("\nBody: {}", body_content)
                        }
                    }
                );
                EnvError::Fetch(
                    error
                        .dyn_into::<js_sys::Error>()
                        .map(|error| String::from(error.message()))
                        .unwrap_or_else(|_| UNKNOWN_ERROR.to_owned()),
                )
            })?;

            let resp = resp
                .dyn_into::<web_sys::Response>()
                .expect("WebEnv::fetch: Response into web_sys::Response failed to be built");
            let status = resp.status();
            let resp = JsFuture::from(
                resp.text()
                    .expect("WebEnv::fetch: Response text failed to be retrieved"),
            )
            .map_err(|error| {
                EnvError::Fetch(
                    error
                        .dyn_into::<js_sys::Error>()
                        .map(|error| String::from(error.message()))
                        .unwrap_or_else(|_| UNKNOWN_ERROR.to_owned()),
                )
            })
            .await
            .and_then(|js_value| {
                js_value.dyn_into::<js_sys::JsString>().map_err(|error| {
                    EnvError::Fetch(
                        error
                            .dyn_into::<js_sys::Error>()
                            .map(|error| String::from(error.message()))
                            .unwrap_or_else(|_| UNKNOWN_ERROR.to_owned()),
                    )
                })
            })?;
            if ![200, 201].contains(&status) {
                return response_deserialize(resp).map_err(|_| {
                    EnvError::Fetch(format!("Unexpected HTTP status code {}", status))
                });
            }

            response_deserialize(resp)
        }
        .boxed_local()
    }

    fn fetch_text(request: Request<()>) -> TryEnvFuture<String> {
        let (parts, _) = request.into_parts();
        let url = parts.uri.to_string();
        let mut request_options = web_sys::RequestInit::new();
        request_options.method(parts.method.as_str());

        let request = match web_sys::Request::new_with_str_and_init(&url, &request_options) {
            Ok(request) => request,
            Err(error) => return future::err(js_fetch_error(error)).boxed_local(),
        };

        let promise = global().fetch_with_request(&request);
        async move {
            let resp = JsFuture::from(promise)
                .await
                .map_err(js_fetch_error)?
                .dyn_into::<web_sys::Response>()
                .map_err(js_fetch_error)?;
            let status = resp.status();
            if ![200, 201].contains(&status) {
                return Err(EnvError::Fetch(format!(
                    "Unexpected HTTP status code {}",
                    status
                )));
            }
            let text = JsFuture::from(resp.text().map_err(js_fetch_error)?)
                .await
                .map_err(js_fetch_error)?
                .dyn_into::<js_sys::JsString>()
                .map_err(js_fetch_error)?;
            if text.length() as usize > MAX_FETCH_TEXT_BYTES {
                return Err(EnvError::Fetch("Response body too large".to_owned()));
            }
            let text = String::from(text);
            if text.len() > MAX_FETCH_TEXT_BYTES {
                return Err(EnvError::Fetch("Response body too large".to_owned()));
            }

            Ok(text)
        }
        .boxed_local()
    }

    fn get_storage<T>(key: &str) -> TryEnvFuture<Option<T>>
    where
        for<'de> T: Deserialize<'de> + 'static,
    {
        local_storage_get_item(key.to_owned())
            .map_err(|error| {
                EnvError::StorageReadError(
                    error
                        .dyn_into::<js_sys::Error>()
                        .map(|error| String::from(error.message()))
                        .unwrap_or_else(|_| UNKNOWN_ERROR.to_owned()),
                )
            })
            .and_then(|value| async move {
                value
                    .as_string()
                    .map(|value| serde_json::from_str(&value))
                    .transpose()
                    .map_err(EnvError::from)
            })
            .boxed_local()
    }

    fn set_storage<T: Serialize>(key: &str, value: Option<&T>) -> TryEnvFuture<()> {
        let key = key.to_owned();
        match value {
            Some(value) => future::ready(serde_json::to_string(value))
                .map_err(EnvError::from)
                .and_then(|value| {
                    local_storage_set_item(key, value).map_err(|error| {
                        EnvError::StorageWriteError(
                            error
                                .dyn_into::<js_sys::Error>()
                                .map(|error| String::from(error.message()))
                                .unwrap_or_else(|_| UNKNOWN_ERROR.to_owned()),
                        )
                    })
                })
                .boxed_local(),
            None => local_storage_remove_item(key)
                .map_err(|error| {
                    EnvError::StorageWriteError(
                        error
                            .dyn_into::<js_sys::Error>()
                            .map(|error| String::from(error.message()))
                            .unwrap_or_else(|_| UNKNOWN_ERROR.to_owned()),
                    )
                })
                .boxed_local(),
        }
    }

    fn exec_concurrent<F>(future: F)
    where
        F: Future<Output = ()> + 'static,
    {
        spawn_local(future)
    }

    fn exec_sequential<F>(future: F)
    where
        F: Future<Output = ()> + 'static,
    {
        spawn_local(future)
    }

    fn now() -> DateTime<Utc> {
        let msecs = js_sys::Date::now() as i64;
        let (secs, nsecs) = (msecs / 1000, msecs % 1000 * 1_000_000);
        Utc.timestamp_opt(secs, nsecs as u32)
            .single()
            .expect("Invalid timestamp")
    }

    fn flush_analytics() -> EnvFuture<'static, ()> {
        ANALYTICS.flush().boxed_local()
    }

    fn client_info() -> ClientInfo {
        let host = HOST_CLIENT_INFO.get_or_init(|| {
            CLIENT_INFO
                .as_deref()
                .and_then(|client_info| serde_json::from_str::<HostClientInfo>(client_info).ok())
                .unwrap_or_default()
        });
        let platform = match host.platform.as_deref() {
            Some("web") => "web",
            Some("desktop") => "desktop",
            Some("theater") => "theater",
            _ => "unknown",
        };
        ClientInfo {
            platform: platform.to_owned(),
            os: host.os.as_deref().map(str::to_lowercase),
            app_version: Some(APP_VERSION.to_owned()),
            shell_version: SHELL_VERSION.to_owned(),
            installation_id: INSTALLATION_ID
                .read()
                .expect("installation id read failed")
                .to_owned(),
            notification_templates: match platform {
                "unknown" => vec![],
                _ => host.notification_templates.clone().unwrap_or_default(),
            },
        }
    }

    fn analytics_context(
        ctx: &Ctx,
        streaming_server: &StreamingServer,
        path: &str,
    ) -> serde_json::Value {
        serde_json::to_value(AnalyticsContext {
            app_type: "stremio-web".to_owned(),
            app_version: APP_VERSION.to_owned(),
            server_version: streaming_server
                .settings
                .as_ref()
                .ready()
                .map(|settings| settings.server_version.to_owned()),
            shell_version: SHELL_VERSION.to_owned(),
            system_language: global()
                .navigator()
                .language()
                .map(|language| language.to_lowercase()),
            app_language: ctx.profile.settings.interface_language.to_owned(),
            installation_id: INSTALLATION_ID
                .read()
                .expect("installation id read failed")
                .as_ref()
                .expect("installation id not available")
                .to_owned(),
            visit_id: VISIT_ID.to_owned(),
            path: sanitize_location_path(path),
        })
        .expect("AnalyticsContext to JSON")
    }

    #[cfg(debug_assertions)]
    fn log(message: String) {
        use tracing::info;

        info!("{message}");
        // web_sys::console::log_1();
    }
}

fn sanitize_location_path(path: &str) -> String {
    match Url::parse(&format!("stremio://{}", path)) {
        Ok(url) => {
            let query = url
                .query()
                .map(|query| format!("?{}", query))
                .unwrap_or_default();
            let player_segments = url
                .path()
                .strip_prefix("/player/")
                .map(|path| path.split('/').collect::<Vec<_>>());
            let path = match player_segments.as_deref() {
                Some([_]) => "/player/***".to_owned(),
                Some([_, _, cap_3, cap_4, cap_5, cap_6]) => {
                    format!("/player/***/***/{cap_3}/{cap_4}/{cap_5}/{cap_6}")
                }
                _ => url.path().to_owned(),
            };
            format!("{}{}", path, query)
        }
        _ => path.to_owned(),
    }
}

fn global() -> WorkerGlobalScope {
    js_sys::global()
        .dyn_into::<WorkerGlobalScope>()
        .expect("worker global scope is not available")
}

fn js_fetch_error(error: JsValue) -> EnvError {
    EnvError::Fetch(
        error
            .dyn_into::<js_sys::Error>()
            .map(|error| String::from(error.message()))
            .unwrap_or_else(|_| UNKNOWN_ERROR.to_owned()),
    )
}

fn response_deserialize<OUT>(response: js_sys::JsString) -> Result<OUT, EnvError>
where
    for<'de> OUT: Deserialize<'de> + 'static,
{
    let response = Into::<String>::into(response);
    let mut deserializer = serde_json::Deserializer::from_str(response.as_str());

    // deserialize into the final OUT struct

    serde_path_to_error::deserialize::<_, OUT>(&mut deserializer)
        .map_err(|error| EnvError::Fetch(error.to_string()))
}

/// > One other difference is that the tests must be in the root of the crate,
/// > or within a pub mod. Putting them inside a private module will not work.
#[cfg(test)]
pub mod tests {
    wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

    use wasm_bindgen_test::wasm_bindgen_test;

    use stremio_core::{
        runtime::EnvError,
        types::{
            addon::ResourceResponse,
            api::{APIResult, CollectionResponse},
        },
    };

    use super::response_deserialize;

    #[wasm_bindgen_test]
    fn test_deserialization_path_error() {
        let json_string = serde_json::json!({
            "result": []
        })
        .to_string();
        let result = response_deserialize::<APIResult<Vec<String>>>(json_string.into());
        assert!(result.is_ok());

        // Bad ApiResult response, non-existing variant
        {
            let json_string = serde_json::json!({
                "unknown_variant": {"test": 1}
            })
            .to_string();
            let result = response_deserialize::<APIResult<CollectionResponse>>(json_string.into());

            assert_eq!(
                result.expect_err("Should be an error"),
                EnvError::Fetch("unknown variant `unknown_variant`, expected `error` or `result` at line 1 column 18".to_string()),
                "Message does not include the text 'unknown variant `unknown_variant`, expected `error` or `result` at line 1 column 18'"
            );
        }

        // Addon ResourceResponse error, bad variant values
        {
            let json_string = serde_json::json!({
                "metas": {"object_key": "value"}
            })
            .to_string();
            let result = response_deserialize::<ResourceResponse>(json_string.into());

            assert_eq!(
                result.expect_err("Should be an error"),
                EnvError::Fetch("invalid type: map, expected a sequence".to_string()),
                "Message does not include the text 'Cannot deserialize as ResourceResponse'"
            );
        }
    }
}
