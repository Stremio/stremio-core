use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use super::UserId;
use crate::types::content_settings::CatalogWeights;

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProfileData {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_manage_addons: Option<bool>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct UserProfile {
    #[serde(rename = "_id")]
    pub id: UserId,
    pub name: String,
    pub has_pin: bool,
    pub can_manage_addons: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_master: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected: Option<bool>,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PremiumPrefs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub catalog_weights: Option<CatalogWeights>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_profiles: Option<HashMap<String, ProfileData>>,
}
