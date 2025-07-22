use std::collections::HashMap;

use itertools::Itertools;
use serde::{Deserialize, Serialize};
use tracing::debug;

use crate::types::addon::{Descriptor, ManifestCatalog};
use crate::types::content_settings::{ContentSettings, ContentSettingsGroup, ContentSettingsKey};
use crate::types::profile::UID;

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(untagged)]
pub enum CatalogWeight {
    Simple(i32),
    WithTitle(i32, String),
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct CatalogWeights {
    pub board: Vec<CatalogWeight>,
    pub search: Vec<CatalogWeight>,
    pub streams: Vec<CatalogWeight>,
}

#[derive(Default, Eq, PartialEq, Debug, Clone, Serialize, Deserialize)]
pub struct ContentSettingsBucket {
    pub uid: UID,
    pub items: HashMap<ContentSettingsKey, ContentSettings>,
}

impl ContentSettingsBucket {
    pub fn new(uid: UID) -> Self {
        Self {
            uid,
            ..Default::default()
        }
    }

    pub fn add(&mut self, key: ContentSettingsKey, value: ContentSettings) {
        self.items.entry(key).or_insert(value);
    }

    pub fn modify<F>(&mut self, key: &ContentSettingsKey, f: F)
    where
        F: FnOnce(&mut ContentSettings),
    {
        self.items.entry(key.to_owned()).and_modify(f);
    }

    pub fn retain<F>(&mut self, f: F)
    where
        F: Copy + FnMut(&ContentSettingsKey, &mut ContentSettings) -> bool,
    {
        self.items.retain(f)
    }

    pub fn get(&self, key: ContentSettingsKey) -> Option<&ContentSettings> {
        self.items.get(&key)
    }

    pub fn addon_hidden(&self, group: &ContentSettingsGroup, addon: &Descriptor) -> bool {
        let key = ContentSettingsKey::from((group, addon));
        self.get(key).is_some_and(|item| item.hidden)
    }

    pub fn catalog_hidden(
        &self,
        group: &ContentSettingsGroup,
        addon: &Descriptor,
        catalog: &ManifestCatalog,
    ) -> bool {
        let key = ContentSettingsKey::from((group, addon, catalog));
        self.get(key).is_some_and(|item| item.hidden)
    }

    pub fn addon_position(&self, group: &ContentSettingsGroup, addon: &Descriptor) -> usize {
        let key = ContentSettingsKey::from((group, addon));
        self.get(key).map_or(0, |item| item.position)
    }

    pub fn catalog_position(
        &self,
        group: &ContentSettingsGroup,
        addon: &Descriptor,
        catalog: &ManifestCatalog,
    ) -> usize {
        let key = ContentSettingsKey::from((group, addon, catalog));
        self.get(key).map_or(0, |item| item.position)
    }

    pub fn addon_title(&self, group: &ContentSettingsGroup, addon: &Descriptor) -> Option<String> {
        let key = ContentSettingsKey::from((group, addon));
        self.get(key).and_then(|item| item.title.to_owned())
    }

    pub fn catalog_title(
        &self,
        group: &ContentSettingsGroup,
        addon: &Descriptor,
        catalog: &ManifestCatalog,
    ) -> Option<String> {
        let key = ContentSettingsKey::from((group, addon, catalog));
        self.get(key).and_then(|item| item.title.to_owned())
    }

    /// Convert content settings to catalog weights structure for API sync
    /// Returns weights for all 3 groups with custom titles support
    pub fn to_catalog_weights(&self) -> CatalogWeights {
        let board = self.create_weights_for_group(&ContentSettingsGroup::Board);
        let search = self.create_weights_for_group(&ContentSettingsGroup::Search);
        let streams = self.create_weights_for_group(&ContentSettingsGroup::Streams);

        let weights = CatalogWeights {
            board,
            search,
            streams,
        };
        debug!("Converted content settings to catalog weights:");
        debug!("  Board: {:?}", weights.board);
        debug!("  Search: {:?}", weights.search);
        debug!("  Streams: {:?}", weights.streams);
        weights
    }

    fn create_weights_for_group(&self, group: &ContentSettingsGroup) -> Vec<CatalogWeight> {
        self.items
            .iter()
            .filter(|(_, settings)| settings.group == *group)
            .sorted_by_key(|(_, settings)| settings.position)
            .enumerate()
            .map(|(index, (_, settings))| {
                let base_weight = if settings.hidden {
                    -((index + 1) as i32) // Negative weight for hidden items (1-indexed)
                } else {
                    (index + 1) as i32 // Positive weight for visible items (1-indexed)
                };

                match &settings.title {
                    Some(title) => CatalogWeight::WithTitle(base_weight, title.clone()),
                    None => CatalogWeight::Simple(base_weight),
                }
            })
            .collect()
    }

    /// Update content settings positions based on catalog weights from API
    /// Weights structure contains arrays for all 3 groups with custom titles support
    /// If weights is empty/invalid, resets to default positions and visibility
    pub fn update_from_catalog_weights(&mut self, catalog_weights: CatalogWeights) {
        debug!(
            "Updating content settings from catalog weights: {:?}",
            catalog_weights
        );

        self.apply_weights_for_group(&ContentSettingsGroup::Board, &catalog_weights.board);
        self.apply_weights_for_group(
            &ContentSettingsGroup::Search,
            &catalog_weights.search,
        );
        self.apply_weights_for_group(
            &ContentSettingsGroup::Streams,
            &catalog_weights.streams,
        );
    }

    fn apply_weights_for_group(&mut self, group: &ContentSettingsGroup, weights: &[CatalogWeight]) {
        if weights.is_empty() {
            debug!(
                "Empty catalog weights for group {:?}, resetting to defaults",
                group
            );
            self.reset_group_to_defaults(group);
            return;
        }

        // Create a mapping of weight IDs to their positions, visibility, and titles
        let weight_mapping: HashMap<usize, (usize, bool, Option<String>)> = weights
            .iter()
            .enumerate()
            .map(|(index, weight)| {
                let (weight_id, title) = match weight {
                    CatalogWeight::Simple(id) => (*id, None),
                    CatalogWeight::WithTitle(id, title) => (*id, Some(title.clone())),
                };
                let abs_weight = weight_id.unsigned_abs() as usize;
                let is_hidden = weight_id < 0;
                (abs_weight, (index, is_hidden, title))
            })
            .collect();

        let mut updated_count = 0;
        // Update settings based on the weight mapping
        for (_, settings) in self.items.iter_mut() {
            if settings.group == *group {
                let current_weight = settings.position + 1; // Convert to 1-indexed
                if let Some((new_position, is_hidden, title)) = weight_mapping.get(&current_weight)
                {
                    settings.position = *new_position;
                    settings.hidden = *is_hidden;
                    if let Some(custom_title) = title {
                        settings.title = Some(custom_title.clone());
                    }
                    updated_count += 1;
                }
            }
        }

        debug!(
            "Updated {} content settings for group {:?} from catalog weights",
            updated_count, group
        );
    }

    /// Reset content settings to default state (visible, ordered by current position)
    fn reset_to_defaults(&mut self) {
        self.reset_group_to_defaults(&ContentSettingsGroup::Board);
        self.reset_group_to_defaults(&ContentSettingsGroup::Search);
        self.reset_group_to_defaults(&ContentSettingsGroup::Streams);
    }

    fn reset_group_to_defaults(&mut self, group: &ContentSettingsGroup) {
        let mut reset_count = 0;
        for (_, settings) in self.items.iter_mut() {
            if settings.group == *group {
                settings.hidden = false;
                // Keep existing positions and titles but ensure they're visible
                reset_count += 1;
            }
        }
        debug!(
            "Reset {} content settings for group {:?} to defaults",
            reset_count, group
        );
    }
}
