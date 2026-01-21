use serde::{Deserialize, Serialize};

use crate::types::{content_settings::CatalogWeights, stream_presets::StreamPresetsMap};

#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PremiumPrefs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub catalog_weights: Option<CatalogWeights>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream_presets: Option<StreamPresetsMap>,
}
