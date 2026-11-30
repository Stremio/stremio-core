// Copyright (C) 2017-2025 Smart code 203358507

#[cfg(feature = "wasm")]
use {gloo_utils::format::JsValueSerdeExt, wasm_bindgen::JsValue};

use stremio_core::models::profiles_manager::ProfilesManager;

/// Serialize ProfilesManager for JavaScript consumption
#[cfg(feature = "wasm")]
pub fn serialize_profiles_manager(profiles_manager: &ProfilesManager) -> JsValue {
    <JsValue as JsValueSerdeExt>::from_serde(profiles_manager)
        .expect("JsValue from ProfilesManager")
}
