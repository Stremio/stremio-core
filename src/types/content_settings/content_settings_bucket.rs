use std::collections::HashMap;

use itertools::Itertools;
use serde::{Deserialize, Serialize};

use crate::types::addon::{Descriptor, ManifestCatalog};
use crate::types::content_settings::{ContentSettings, ContentSettingsGroup, ContentSettingsKey};
use crate::types::profile::UID;

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(untagged)]
pub enum CatalogWeight {
    Simple(i32),
    WithTitle(i32, String),
}

impl CatalogWeight {
    pub fn id(&self) -> i32 {
        match self {
            CatalogWeight::Simple(id) => *id,
            CatalogWeight::WithTitle(id, _) => *id,
        }
    }

    pub fn title(&self) -> Option<&String> {
        match self {
            CatalogWeight::Simple(_) => None,
            CatalogWeight::WithTitle(_, title) => Some(title),
        }
    }

    pub fn set_hidden(&mut self, hidden: bool) {
        let id = self.id().abs();
        *self = match self {
            CatalogWeight::Simple(_) => CatalogWeight::Simple(if hidden { -id } else { id }),
            CatalogWeight::WithTitle(_, title) => {
                CatalogWeight::WithTitle(if hidden { -id } else { id }, title.clone())
            }
        };
    }

    pub fn is_hidden(&self) -> bool {
        self.id() < 0
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq, Eq)]
pub struct CatalogWeights {
    pub board: Vec<CatalogWeight>,
    pub search: Vec<CatalogWeight>,
    pub streams: Vec<CatalogWeight>,
}

impl CatalogWeights {
    pub fn get_group_weights(&self, group: &ContentSettingsGroup) -> &Vec<CatalogWeight> {
        match group {
            ContentSettingsGroup::Board => &self.board,
            ContentSettingsGroup::Search => &self.search,
            ContentSettingsGroup::Streams => &self.streams,
        }
    }

    pub fn get_group_weights_mut(
        &mut self,
        group: &ContentSettingsGroup,
    ) -> &mut Vec<CatalogWeight> {
        match group {
            ContentSettingsGroup::Board => &mut self.board,
            ContentSettingsGroup::Search => &mut self.search,
            ContentSettingsGroup::Streams => &mut self.streams,
        }
    }
}

#[derive(Default, Eq, PartialEq, Debug, Clone, Serialize, Deserialize)]
pub struct ContentSettingsBucket {
    pub uid: UID,
    pub items: HashMap<ContentSettingsKey, ContentSettings>,
    // Store weight ID for each item to preserve API weight IDs
    #[serde(default)]
    weight_ids: HashMap<ContentSettingsKey, i32>,
}

impl ContentSettingsBucket {
    pub fn new(uid: UID) -> Self {
        Self {
            uid,
            items: HashMap::new(),
            weight_ids: HashMap::new(),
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
    /// Uses stored weight IDs to preserve original API weight values
    pub fn to_catalog_weights(&self) -> CatalogWeights {
        let board = self.create_weights_for_group(&ContentSettingsGroup::Board);
        let search = self.create_weights_for_group(&ContentSettingsGroup::Search);
        let streams = self.create_weights_for_group(&ContentSettingsGroup::Streams);

        CatalogWeights {
            board,
            search,
            streams,
        }
    }

    fn create_weights_for_group(&self, group: &ContentSettingsGroup) -> Vec<CatalogWeight> {
        self.items
            .iter()
            .filter(|(_, settings)| settings.group == *group)
            .sorted_by_key(|(_, settings)| settings.position)
            .map(|(key, settings)| {
                // Get the weight ID from storage, or generate one based on position
                let weight_id = self
                    .weight_ids
                    .get(key)
                    .copied()
                    .unwrap_or((settings.position + 1) as i32);

                let final_weight_id = if settings.hidden {
                    -weight_id.abs()
                } else {
                    weight_id.abs()
                };

                match &settings.title {
                    Some(title) => CatalogWeight::WithTitle(final_weight_id, title.clone()),
                    None => CatalogWeight::Simple(final_weight_id),
                }
            })
            .collect()
    }

    /// Update content settings from catalog weights received from API
    /// This preserves the weight IDs and updates local positions and visibility
    pub fn update_from_catalog_weights(&mut self, catalog_weights: CatalogWeights) {
        self.apply_weights_for_group(&ContentSettingsGroup::Board, &catalog_weights.board);
        self.apply_weights_for_group(&ContentSettingsGroup::Search, &catalog_weights.search);
        self.apply_weights_for_group(&ContentSettingsGroup::Streams, &catalog_weights.streams);
    }

    fn apply_weights_for_group(&mut self, group: &ContentSettingsGroup, weights: &[CatalogWeight]) {
        if weights.is_empty() {
            return;
        }

        // Update existing items based on weight array
        for (index, weight) in weights.iter().enumerate() {
            let weight_id = weight.id();
            let abs_weight_id = weight_id.abs();
            let is_hidden = weight.is_hidden();
            let title = weight.title().cloned();

            // Find item with this weight ID and update it
            for (key, settings) in self.items.iter_mut() {
                if settings.group == *group {
                    let current_weight_id = self
                        .weight_ids
                        .get(key)
                        .copied()
                        .unwrap_or((settings.position + 1) as i32)
                        .abs();

                    if current_weight_id == abs_weight_id {
                        settings.position = index;
                        settings.hidden = is_hidden;
                        if let Some(custom_title) = title.clone() {
                            settings.title = Some(custom_title);
                        }
                        // Store the weight ID for future reference
                        self.weight_ids.insert(key.clone(), abs_weight_id);
                        break;
                    }
                }
            }
        }
    }

    /// Add new catalogs from newly installed addons
    /// Assigns weight IDs based on position to preserve addon installation order
    pub fn add_new_catalogs_with_weights(
        &mut self,
        new_items: HashMap<ContentSettingsKey, ContentSettings>,
    ) {
        // Sort new items by group and position to maintain order
        let mut sorted_items: Vec<_> = new_items.into_iter().collect();
        sorted_items.sort_by(|a, b| {
            // Define group order: Board(0), Search(1), Streams(2)
            let group_order = |group: &ContentSettingsGroup| match group {
                ContentSettingsGroup::Board => 0,
                ContentSettingsGroup::Search => 1,
                ContentSettingsGroup::Streams => 2,
            };

            group_order(&a.1.group)
                .cmp(&group_order(&b.1.group))
                .then(a.1.position.cmp(&b.1.position))
        });

        for (key, mut settings) in sorted_items {
            if !self.items.contains_key(&key) {
                // Calculate the next available weight ID for the group
                let next_weight_id = match settings.group {
                    ContentSettingsGroup::Board => {
                        self.items
                            .values()
                            .filter(|s| s.group == ContentSettingsGroup::Board)
                            .count()
                            + 1
                    }
                    ContentSettingsGroup::Search => {
                        self.items
                            .values()
                            .filter(|s| s.group == ContentSettingsGroup::Search)
                            .count()
                            + 1
                    }
                    ContentSettingsGroup::Streams => {
                        self.items
                            .values()
                            .filter(|s| s.group == ContentSettingsGroup::Streams)
                            .count()
                            + 1
                    }
                };

                // Assign the next available weight ID
                let weight_id = next_weight_id as i32;

                // Update the position to be sequential within the existing group
                let group_size = self
                    .items
                    .values()
                    .filter(|s| s.group == settings.group)
                    .count();
                settings.position = group_size;

                // Store the weight ID
                self.weight_ids.insert(key.clone(), weight_id);

                // Add to items
                self.items.insert(key, settings);
            }
        }
    }

    /// Remove catalogs when addon is uninstalled
    /// Removes from both items and weight_ids
    pub fn remove_catalogs_by_transport_url(&mut self, transport_url: &url::Url) {
        // Collect the keys of the items to be removed
        let keys_to_remove: Vec<_> = self
            .items
            .iter()
            .filter(|(key, _)| key.transport_url == *transport_url)
            .map(|(key, _)| key.clone())
            .collect();

        // Remove the items and their weight IDs
        for key in &keys_to_remove {
            self.items.remove(key);
            self.weight_ids.remove(key);
        }

        // Reindex the remaining weights for each group
        for group in &[
            ContentSettingsGroup::Board,
            ContentSettingsGroup::Search,
            ContentSettingsGroup::Streams,
        ] {
            let mut items_in_group: Vec<_> = self
                .items
                .iter_mut()
                .filter(|(_, settings)| settings.group == *group)
                .collect();

            // Sort by current position to maintain order
            items_in_group.sort_by_key(|(_, settings)| settings.position);

            // Reindex positions and weights sequentially
            for (new_position, (key, settings)) in items_in_group.iter_mut().enumerate() {
                settings.position = new_position;
                // Update the weight ID to match the new position (starting from 1)
                self.weight_ids
                    .insert(key.clone(), (new_position + 1) as i32);
            }
        }
    }
}
