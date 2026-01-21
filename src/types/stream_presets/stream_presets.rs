use crate::types::profile::UID;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamPreset {
    pub name: String,
    #[serde(default)]
    pub include: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub selected: bool,
}

pub type StreamPresetsMap = HashMap<String, StreamPreset>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct StreamPresetsBucket {
    #[serde(skip)]
    pub uid: UID,
    #[serde(default)]
    pub presets: StreamPresetsMap,
}

impl StreamPresetsBucket {
    pub fn new(uid: UID) -> Self {
        StreamPresetsBucket {
            uid,
            ..Default::default()
        }
    }

    /// Generate a unique ID from a name
    fn generate_id(&self, name: &str) -> String {
        let mut id = name.to_lowercase().replace(' ', "_");
        if self.presets.contains_key(&id) {
            id = format!("{}_{}", id, self.presets.len());
        }
        id
    }

    pub fn create_preset(
        &mut self,
        name: String,
        include: Vec<String>,
        exclude: Vec<String>,
    ) -> bool {
        if name.trim().is_empty() {
            return false;
        }

        let id = self.generate_id(&name);
        let new_preset = StreamPreset {
            name,
            include,
            exclude,
            selected: false,
        };
        self.presets.insert(id, new_preset);
        true
    }

    pub fn delete_preset(&mut self, preset_id_to_delete: &str) -> bool {
        self.presets.remove(preset_id_to_delete).is_some()
    }

    pub fn select_preset(&mut self, preset_id_to_select: &str) -> bool {
        if !self.presets.contains_key(preset_id_to_select) {
            return false;
        }

        // toggle selection
        for (id, preset) in self.presets.iter_mut() {
            if id == preset_id_to_select {
                preset.selected = !preset.selected;
            } else {
                preset.selected = false;
            }
        }
        true
    }

    pub fn get_active_preset(&self) -> Option<(&String, &StreamPreset)> {
        self.presets
            .iter()
            .find(|(_, preset)| preset.selected)
            .map(|(id, preset)| (id, preset))
    }

    pub fn has_active_preset(&self) -> bool {
        self.presets.values().any(|preset| preset.selected)
    }

    pub fn update_from_api(&mut self, api_presets: StreamPresetsMap) {
        let selected_id = self.get_active_preset().map(|(id, _)| id.clone());

        self.presets = api_presets;

        if let Some(id) = selected_id {
            if let Some(preset) = self.presets.get_mut(&id) {
                preset.selected = true;
            }
        }
    }
}
