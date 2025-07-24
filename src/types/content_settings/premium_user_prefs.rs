use serde::{Deserialize, Serialize};

use crate::types::content_settings::CatalogWeights;

#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PremiumUserPreferences {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub catalog_weights: Option<CatalogWeights>,
    // premium features can be added like streamFilterPresets
}
