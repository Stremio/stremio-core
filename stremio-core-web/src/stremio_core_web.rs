use std::sync::RwLock;

use futures::{future, try_join, FutureExt, StreamExt, TryFutureExt};
use gloo_utils::format::JsValueSerdeExt;
use once_cell::sync::Lazy;
use serde::Serialize;
use tracing::{error, info, Level};
use tracing_wasm::WASMLayerConfigBuilder;
use wasm_bindgen::{prelude::wasm_bindgen, JsValue, UnwrapThrowExt};

use stremio_core::{
    constants::{
        CONTENT_SETTINGS_STORAGE_KEY, DISMISSED_EVENTS_STORAGE_KEY, LIBRARY_FOLDERS_STORAGE_KEY,
        LIBRARY_RECENT_STORAGE_KEY, LIBRARY_STORAGE_KEY, NOTIFICATIONS_STORAGE_KEY,
        PROFILE_STORAGE_KEY, REMOTE_CONFIG_STORAGE_KEY, SEARCH_HISTORY_STORAGE_KEY,
        STREAMING_SERVER_URLS_STORAGE_KEY, STREAMS_STORAGE_KEY, STREAM_PRESETS_STORAGE_KEY,
    },
    models::common::Loadable,
    runtime::{msg::Action, Env, EnvError, Runtime, RuntimeAction, RuntimeEvent},
    types::{
        content_settings::ContentSettingsBucket,
        events::DismissedEventsBucket,
        library::LibraryBucket,
        library_folders::LibraryFoldersBucket,
        notifications::NotificationsBucket,
        profile::Profile,
        remote_config::RemoteConfigBucket,
        resource::{Stream, StreamSource},
        search_history::SearchHistoryBucket,
        server_urls::ServerUrlsBucket,
        stream_presets::StreamPresetsBucket,
        streams::StreamsBucket,
    },
};

use crate::{
    env::WebEnv,
    model::{WebModel, WebModelField},
};

#[allow(clippy::type_complexity)]
static RUNTIME: Lazy<RwLock<Option<Loadable<Runtime<WebEnv, WebModel>, EnvError>>>> =
    Lazy::new(Default::default);

#[derive(Debug, Clone, Serialize)]
pub enum DispatchError {
    #[serde(rename_all = "camelCase")]
    Action { error: String, json: String },
    #[serde(rename_all = "camelCase")]
    Field { error: String, json: Option<String> },
    #[serde(rename_all = "camelCase")]
    State(State),
}

impl From<DispatchError> for JsValue {
    fn from(value: DispatchError) -> Self {
        <JsValue as JsValueSerdeExt>::from_serde(&value).expect("JsValue from DispatchError")
    }
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum GetStateError {
    #[serde(rename_all = "camelCase")]
    Field { error: String, json: Option<String> },
    #[serde(rename_all = "camelCase")]
    State(State),
}

impl From<GetStateError> for JsValue {
    fn from(value: GetStateError) -> Self {
        <JsValue as JsValueSerdeExt>::from_serde(&value).expect("JsValue from GetStateError")
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum State {
    /// No runtime has been set yet.
    /// Please, initialize core first!
    RuntimeNotSet,
    /// Runtime is Loading or Error
    RuntimeNotReady,
    ModelReadFailed,
}

#[wasm_bindgen(start)]
pub fn start() {
    // print pretty errors in wasm https://github.com/rustwasm/console_error_panic_hook
    // This is not needed for tracing_wasm to work, but it is a common tool for getting proper error line numbers for panics.
    console_error_panic_hook::set_once();

    #[cfg(any(debug_assertions, feature = "log-trace"))]
    let max_level = Level::TRACE;
    #[cfg(all(not(debug_assertions), not(feature = "log-trace")))]
    let max_level = Level::ERROR;

    let config = WASMLayerConfigBuilder::default()
        .set_max_level(max_level)
        .build();
    // setup wasm tracing Subscriber on web console
    tracing_wasm::set_as_global_default_with_config(config);

    info!(?max_level, "Logging level");
}

#[wasm_bindgen]
pub async fn initialize_runtime(emit_to_ui: js_sys::Function) -> Result<(), JsValue> {
    if RUNTIME.read().expect("runtime read failed").is_some() {
        panic!("runtime initialization has already started");
    };

    *RUNTIME.write().expect("runtime write failed") = Some(Loadable::Loading);
    let env_init_result = WebEnv::init().await;
    match env_init_result {
        Ok(_) => {
            let storage_result = try_join!(
                WebEnv::get_storage::<Profile>(PROFILE_STORAGE_KEY),
                WebEnv::get_storage::<LibraryBucket>(LIBRARY_RECENT_STORAGE_KEY),
                WebEnv::get_storage::<LibraryBucket>(LIBRARY_STORAGE_KEY),
                WebEnv::get_storage::<StreamsBucket>(STREAMS_STORAGE_KEY),
                WebEnv::get_storage::<ContentSettingsBucket>(CONTENT_SETTINGS_STORAGE_KEY),
                WebEnv::get_storage::<StreamPresetsBucket>(STREAM_PRESETS_STORAGE_KEY),
                WebEnv::get_storage::<LibraryFoldersBucket>(LIBRARY_FOLDERS_STORAGE_KEY),
                WebEnv::get_storage::<ServerUrlsBucket>(STREAMING_SERVER_URLS_STORAGE_KEY),
                WebEnv::get_storage::<NotificationsBucket>(NOTIFICATIONS_STORAGE_KEY),
                WebEnv::get_storage::<SearchHistoryBucket>(SEARCH_HISTORY_STORAGE_KEY),
                WebEnv::get_storage::<DismissedEventsBucket>(DISMISSED_EVENTS_STORAGE_KEY),
                WebEnv::get_storage::<RemoteConfigBucket>(REMOTE_CONFIG_STORAGE_KEY)
                    .or_else(|_| future::ok(None)),
            );
            match storage_result {
                Ok((
                    profile,
                    recent_bucket,
                    other_bucket,
                    streams_bucket,
                    content_settings_bucket,
                    stream_presets_bucket,
                    library_folders_bucket,
                    server_urls_bucket,
                    notifications_bucket,
                    search_history_bucket,
                    dismissed_events_bucket,
                    remote_config_bucket,
                )) => {
                    let profile = profile.unwrap_or_default();
                    let mut library = LibraryBucket::new(profile.uid(), vec![]);
                    if let Some(recent_bucket) = recent_bucket {
                        library.merge_bucket(recent_bucket);
                    };
                    if let Some(other_bucket) = other_bucket {
                        library.merge_bucket(other_bucket);
                    };
                    let streams_bucket =
                        streams_bucket.unwrap_or_else(|| StreamsBucket::new(profile.uid()));
                    let content_settings_bucket = content_settings_bucket
                        .filter(|bucket| bucket.uid == profile.uid())
                        .unwrap_or(ContentSettingsBucket::new(profile.uid()));
                    let stream_presets_bucket =
                        stream_presets_bucket.unwrap_or(StreamPresetsBucket::new(profile.uid()));
                    let library_folders_bucket = library_folders_bucket
                        .filter(|bucket| bucket.uid == profile.uid())
                        .unwrap_or_else(|| LibraryFoldersBucket::new(profile.uid()));
                    let server_urls_bucket =
                        server_urls_bucket
                            .unwrap_or(ServerUrlsBucket::new::<WebEnv>(profile.uid()));
                    let notifications_bucket = notifications_bucket
                        .unwrap_or(NotificationsBucket::new::<WebEnv>(profile.uid(), vec![]));
                    let search_history_bucket =
                        search_history_bucket.unwrap_or(SearchHistoryBucket::new(profile.uid()));
                    let dismissed_events_bucket = dismissed_events_bucket
                        .unwrap_or(DismissedEventsBucket::new(profile.uid()));
                    let (model, effects) = WebModel::new(
                        profile,
                        library,
                        streams_bucket,
                        content_settings_bucket,
                        stream_presets_bucket,
                        library_folders_bucket,
                        server_urls_bucket,
                        notifications_bucket,
                        search_history_bucket,
                        dismissed_events_bucket,
                        remote_config_bucket,
                    );
                    let (runtime, rx) = Runtime::<WebEnv, _>::new(
                        model,
                        effects.into_iter().collect::<Vec<_>>(),
                        1000,
                    );
                    WebEnv::exec_concurrent(rx.for_each(move |event| {
                        if let Some((name, data)) = match &event {
                            RuntimeEvent::CoreEvent(event) => WebEnv::core_event_analytics(event),
                            _ => None,
                        } {
                            WebEnv::exec_concurrent(WebEnv::get_location_hash().map(
                                move |location_hash| {
                                    let runtime = RUNTIME.read().expect("runtime read failed");
                                    let runtime = runtime
                                        .as_ref()
                                        .expect("runtime is not ready")
                                        .as_ref()
                                        .expect("runtime is not ready");
                                    let model = runtime.model().expect("model read failed");
                                    let path = location_hash
                                        .split('#')
                                        .next_back()
                                        .map(|path| path.to_owned())
                                        .unwrap_or_default();
                                    WebEnv::emit_to_analytics(name, data, &model, &path);
                                },
                            ));
                        };
                        emit_to_ui
                            .call1(
                                &JsValue::NULL,
                                &<JsValue as JsValueSerdeExt>::from_serde(&event)
                                    .expect("Event handler: JsValue from Event"),
                            )
                            .expect("emit event failed");
                        future::ready(())
                    }));
                    *RUNTIME.write().expect("runtime write failed") =
                        Some(Loadable::Ready(runtime));
                    Ok(())
                }
                Err(error) => {
                    *RUNTIME.write().expect("runtime write failed") =
                        Some(Loadable::Err(error.to_owned()));
                    Err(<JsValue as JsValueSerdeExt>::from_serde(&error)
                        .expect("Storage: JsValue from Event"))
                }
            }
        }
        Err(error) => {
            *RUNTIME.write().expect("runtime write failed") = Some(Loadable::Err(error.to_owned()));
            Err(<JsValue as JsValueSerdeExt>::from_serde(&error).expect("JsValue from Event"))
        }
    }
}

#[wasm_bindgen]
#[cfg(debug_assertions)]
pub fn get_debug_state() -> JsValue {
    let runtime = RUNTIME.read().expect("runtime read failed");
    let runtime = runtime
        .as_ref()
        .expect("runtime is not ready")
        .as_ref()
        .expect("runtime is not ready");
    let model = runtime.model().expect("model read failed");
    <JsValue as JsValueSerdeExt>::from_serde(&*model).expect("JsValue from WebModel")
}

#[wasm_bindgen]
pub fn get_state(field: JsValue) -> Result<JsValue, JsValue> {
    let field: WebModelField =
        JsValueSerdeExt::into_serde(&field).map_err(|err| GetStateError::Field {
            error: err.to_string(),
            json: stringify(&field),
        })?;
    let runtime = RUNTIME.read().expect("runtime read failed");
    let runtime = runtime
        .as_ref()
        .ok_or(GetStateError::State(State::RuntimeNotSet))?
        .ready()
        .ok_or(GetStateError::State(State::RuntimeNotReady))?;

    let model = runtime
        .model()
        .map_err(|_| GetStateError::State(State::ModelReadFailed))?;
    Ok(model.get_state(&field))
}

#[wasm_bindgen]
pub fn dispatch(action: JsValue, field: JsValue, location_hash: JsValue) -> Result<(), JsValue> {
    let action: Action =
        JsValueSerdeExt::into_serde(&action).map_err(|err| DispatchError::Action {
            error: err.to_string(),
            json: stringify(&action).unwrap_or_default(),
        })?;
    let field: Option<WebModelField> =
        JsValueSerdeExt::into_serde(&field).map_err(|err| DispatchError::Field {
            error: err.to_string(),
            json: stringify(&field),
        })?;

    let runtime_action: RuntimeAction<WebEnv, WebModel> = RuntimeAction { action, field };
    let location_hash = location_hash.as_string();
    Ok(
        dispatch_internal(runtime_action, location_hash).map_err(|state_err| {
            error!(?state_err, "Failed to dispatch action due to");

            DispatchError::State(state_err)
        })?,
    )
}

fn dispatch_internal(
    runtime_action: RuntimeAction<WebEnv, WebModel>,
    location_hash: Option<String>,
) -> Result<(), State> {
    let runtime = RUNTIME.read().expect("runtime read failed");
    let runtime = runtime.as_ref().ok_or(State::RuntimeNotSet)?;

    let runtime = runtime.ready().ok_or(State::RuntimeNotReady)?;

    {
        let model = runtime.model().map_err(|_| State::ModelReadFailed)?;
        if let Some((name, data)) = WebEnv::core_action_analytics(&runtime_action.action, &model) {
            let path = location_hash
                .and_then(|location_hash| {
                    location_hash
                        .split('#')
                        .next_back()
                        .map(|path| path.to_owned())
                })
                .unwrap_or_default();
            WebEnv::emit_to_analytics(name, data, &model, &path);
        }
    }

    // if you need to add the tracing (as it's a bit verbose)
    // let runtime_action_clone: RuntimeAction<WebEnv, WebModel> = RuntimeAction {
    //     action: runtime_action.action.clone(),
    //     field: runtime_action.field.clone(),
    // };
    let _result = runtime.dispatch(runtime_action);
    // tracing::trace!(?runtime_action_clone, ?_result, "Runtime action dispatched");

    Ok(())
}

#[wasm_bindgen]
pub fn analytics(event: JsValue, location_hash: JsValue) {
    let event =
        JsValueSerdeExt::into_serde(&event).expect("UIEvent deserialization for analytics failed");
    let runtime = RUNTIME.read().expect("runtime read failed");
    let runtime = runtime
        .as_ref()
        .expect("runtime is not ready - None")
        .as_ref()
        .expect("runtime is not ready - Loading or Error");
    let model = runtime.model().expect("model read failed");
    let path = location_hash
        .as_string()
        .and_then(|location_hash| {
            location_hash
                .split('#')
                .next_back()
                .map(|path| path.to_owned())
        })
        .unwrap_or_default();
    let (name, data) = WebEnv::ui_event_analytics(&event);
    WebEnv::emit_to_analytics(name, data, &model, &path);
}

#[wasm_bindgen]
pub fn decode_stream(stream: JsValue) -> JsValue {
    let stream = stream
        .as_string()
        .map(|base64_string| Stream::<StreamSource>::decode(&base64_string));
    match stream {
        Some(Ok(stream)) => {
            <JsValue as JsValueSerdeExt>::from_serde(&stream).expect("JsValue from Stream")
        }
        _ => JsValue::NULL,
    }
}

#[wasm_bindgen]
pub fn encode_stream(stream: JsValue) -> JsValue {
    let stream: Result<Stream<StreamSource>, _> = JsValueSerdeExt::into_serde(&stream);
    match stream {
        Ok(stream) => match stream.encode() {
            Ok(encoded) => JsValue::from_str(&encoded),
            Err(_) => JsValue::NULL,
        },
        Err(_) => JsValue::NULL,
    }
}

pub fn stringify(js_value: &JsValue) -> Option<String> {
    if js_value.is_undefined() {
        None
    } else {
        Some(
            js_sys::JSON::stringify(js_value)
                .map(String::from)
                .unwrap_throw(),
        )
    }
}
