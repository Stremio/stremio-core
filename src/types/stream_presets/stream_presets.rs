use crate::types::profile::UID;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamPreset {
    pub id: String,
    pub name: String,
    pub keywords: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct StreamPresetsBucket {
    #[serde(skip)]
    pub uid: UID,
    pub presets: Vec<StreamPreset>,
    /// ID of the preset that is currently active on this device.
    /// This is stored locally and not synced.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_preset_id: Option<String>,
}

impl StreamPresetsBucket {
    pub fn new(uid: UID) -> Self {
        StreamPresetsBucket {
            uid,
            ..Default::default()
        }
    }

    pub fn create_preset(&mut self, name: String) -> bool {
        if name.trim().is_empty() {
            return false;
        }

        let mut id = name.to_lowercase().replace(' ', "_");
        if self.presets.iter().any(|p| p.id == id) {
            id = format!("{}_{}", id, self.presets.len());
        }

        let new_preset = StreamPreset {
            id,
            name,
            keywords: vec![],
        };
        self.presets.push(new_preset);
        true
    }

    pub fn delete_preset(&mut self, preset_id_to_delete: &str) -> bool {
        let initial_len = self.presets.len();
        self.presets.retain(|p| p.id != preset_id_to_delete);
        let deleted = self.presets.len() < initial_len;

        if deleted && self.active_preset_id.as_deref() == Some(preset_id_to_delete) {
            self.active_preset_id = None;
        }
        deleted
    }

    pub fn select_preset(&mut self, preset_id_to_select: &str) -> bool {
        if self.presets.iter().any(|p| p.id == preset_id_to_select) {
            if self.active_preset_id.as_deref() == Some(preset_id_to_select) {
                self.active_preset_id = None;
            } else {
                self.active_preset_id = Some(preset_id_to_select.to_string());
            }
            return true;
        }
        false
    }
}
