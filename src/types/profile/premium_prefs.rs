use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::types::{
    addon::Descriptor,
    content_settings::{CatalogWeights, ContentSettingsBucket},
    library_folders::LibraryFoldersMap,
    profile::UserId,
    stream_presets::StreamPresetsMap,
};

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ProfileData {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_pin: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_manage_addons: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locked: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gravatar: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct UserProfile {
    #[serde(rename = "_id")]
    pub id: UserId,
    pub name: String,
    pub has_pin: bool,
    pub can_manage_addons: bool,
    #[serde(default)]
    pub locked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gravatar: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_master: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub addons: Option<Vec<Descriptor>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_settings: Option<ContentSettingsBucket>,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PremiumPrefs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub catalog_weights: Option<CatalogWeights>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_profiles: Option<HashMap<String, ProfileData>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream_presets: Option<StreamPresetsMap>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub library_folders: Option<LibraryFoldersMap>,
}

#[cfg(test)]
mod tests {
    use super::ProfileData;

    #[test]
    fn profile_data_gravatar_is_optional() {
        let with_gravatar: ProfileData = serde_json::from_str(
            r#"{"name":"Master Profile","gravatar":"https://gravatar.com/avatar/hash"}"#,
        )
        .unwrap();
        assert_eq!(
            with_gravatar.gravatar.as_deref(),
            Some("https://gravatar.com/avatar/hash")
        );
        let without_gravatar: ProfileData =
            serde_json::from_str(r#"{"name":"Master Profile"}"#).unwrap();
        assert_eq!(without_gravatar.gravatar, None);
    }
}
