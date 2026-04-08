use std::collections::{HashMap, HashSet};

use itertools::Itertools;
use serde::{Deserialize, Serialize};

use crate::types::addon::{Descriptor, ManifestCatalog};
use crate::types::content_settings::{ContentSettings, ContentSettingsGroup, ContentSettingsKey};
use crate::types::profile::UID;

const WEIGHT_ID_BASE: usize = 1;

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(untagged)]
pub enum CatalogWeight {
    Simple(i32),
    WithTitle(i32, String),
}

impl CatalogWeight {
    pub fn id(&self) -> i32 {
        match self {
            Self::Simple(id) => *id,
            Self::WithTitle(id, _) => *id,
        }
    }

    pub fn title(&self) -> Option<&String> {
        match self {
            Self::Simple(_) => None,
            Self::WithTitle(_, title) => Some(title),
        }
    }

    pub fn set_hidden(&mut self, hidden: bool) {
        let absolute_id = self.id().abs();
        let new_id = if hidden { -absolute_id } else { absolute_id };

        *self = match self {
            Self::Simple(_) => Self::Simple(new_id),
            Self::WithTitle(_, title) => Self::WithTitle(new_id, title.clone()),
        };
    }

    pub fn is_hidden(&self) -> bool {
        self.id().is_negative()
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
    pub fn to_catalog_weights(&self) -> CatalogWeights {
        CatalogWeights {
            board: self.create_weights_for_group(&ContentSettingsGroup::Board),
            search: self.create_weights_for_group(&ContentSettingsGroup::Search),
            streams: self.create_weights_for_group(&ContentSettingsGroup::Streams),
        }
    }

    /// update content settings when weights received from API
    pub fn update_from_catalog_weights(&mut self, catalog_weights: CatalogWeights) {
        self.apply_weights_for_group(&ContentSettingsGroup::Board, &catalog_weights.board);
        self.apply_weights_for_group(&ContentSettingsGroup::Search, &catalog_weights.search);
        self.apply_weights_for_group(&ContentSettingsGroup::Streams, &catalog_weights.streams);
    }

    /// Adds new catalogs to content settings bucket
    pub fn add_new_catalogs_with_weights(
        &mut self,
        new_items: HashMap<ContentSettingsKey, ContentSettings>,
    ) {
        let mut sorted_items: Vec<_> = new_items.into_iter().collect();
        sorted_items.sort_by(|a, b| {
            a.1.group
                .cmp(&b.1.group)
                .then(a.1.position.cmp(&b.1.position))
        });

        for (key, mut settings) in sorted_items {
            let next_weight_id = self
                .items
                .values()
                .filter(|s| s.group == settings.group)
                .count()
                + WEIGHT_ID_BASE;

            let group_size = self
                .items
                .values()
                .filter(|s| s.group == settings.group)
                .count();

            if let std::collections::hash_map::Entry::Vacant(e) = self.items.entry(key.clone()) {
                settings.position = group_size;
                self.weight_ids.insert(key.clone(), next_weight_id as i32);
                e.insert(settings);
            }
        }
    }

    /// Simple weight ID calculation for compatibility with existing weight conversion
    fn calculate_weight_id(position: usize) -> i32 {
        (position + WEIGHT_ID_BASE) as i32
    }

    /// Remove catalogs when addon is uninstalled.
    pub fn remove_catalogs_by_transport_url(&mut self, transport_url: &url::Url) {
        // Collect keys to remove.
        let keys_to_remove: Vec<_> = self
            .items
            .iter()
            .filter(|(key, _)| key.transport_url == *transport_url)
            .map(|(key, _)| key.clone())
            .collect();

        // remove keys
        for key in &keys_to_remove {
            self.items.remove(key);
            self.weight_ids.remove(key);
        }

        // reindex weights
        self.reindex_all_groups();
    }

    /// When we upgrade an addon and some catalogs are removed from its manifest,
    /// we should remove corresponding content settings entries to prevent
    /// orphaned settings that no longer correspond to any real catalog.
    /// This method checks for such orphaned entries and removes them,
    /// ensuring that the content settings remain clean
    /// and relevant to the currently installed addons and their catalogs.
    pub fn remove_orphaned_catalog_entries(&mut self, addons: &[Descriptor]) {
        let live_catalogs: HashSet<(url::Url, String, String)> = addons
            .iter()
            .flat_map(|addon| {
                addon.manifest.catalogs.iter().map(move |catalog| {
                    (
                        addon.transport_url.to_owned(),
                        catalog.r#type.to_owned(),
                        catalog.id.to_owned(),
                    )
                })
            })
            .collect();
        let installed_addon_urls: HashSet<&url::Url> =
            addons.iter().map(|addon| &addon.transport_url).collect();

        let keys_to_remove: Vec<_> = self
            .items
            .keys()
            .filter(|key| {
                let (Some(catalog_type), Some(catalog_id)) =
                    (key.r#type.as_ref(), key.id.as_ref())
                else {
                    return false;
                };
                if !installed_addon_urls.contains(&key.transport_url) {
                    return false;
                }
                !live_catalogs.contains(&(
                    key.transport_url.to_owned(),
                    catalog_type.to_owned(),
                    catalog_id.to_owned(),
                ))
            })
            .cloned()
            .collect();

        if keys_to_remove.is_empty() {
            return;
        }

        for key in &keys_to_remove {
            self.items.remove(key);
            self.weight_ids.remove(key);
        }

        self.reindex_all_groups();
    }

    fn reindex_all_groups(&mut self) {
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

            items_in_group.sort_by_key(|(_, settings)| settings.position);

            for (new_position, (key, settings)) in items_in_group.iter_mut().enumerate() {
                settings.position = new_position;
                self.weight_ids
                    .insert(key.clone(), Self::calculate_weight_id(new_position));
            }
        }
    }

    fn create_weights_for_group(&self, group: &ContentSettingsGroup) -> Vec<CatalogWeight> {
        self.items
            .iter()
            .filter(|(_, settings)| settings.group == *group)
            .sorted_by_key(|(_, settings)| settings.position)
            .map(|(key, settings)| {
                let weight_id = self
                    .weight_ids
                    .get(key)
                    .copied()
                    .unwrap_or(Self::calculate_weight_id(settings.position));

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

    fn apply_weights_for_group(&mut self, group: &ContentSettingsGroup, weights: &[CatalogWeight]) {
        if weights.is_empty() {
            return;
        }

        for (index, weight) in weights.iter().enumerate() {
            let weight_id = weight.id();
            let abs_weight_id = weight_id.abs();
            let is_hidden = weight.is_hidden();
            let title = weight.title().cloned();

            for (key, settings) in self.items.iter_mut() {
                if settings.group == *group {
                    let current_weight_id = self
                        .weight_ids
                        .get(key)
                        .copied()
                        .unwrap_or(Self::calculate_weight_id(settings.position))
                        .abs();

                    if current_weight_id == abs_weight_id {
                        settings.position = index;
                        settings.hidden = is_hidden;
                        if let Some(custom_title) = title.clone() {
                            settings.title = Some(custom_title);
                        }
                        self.weight_ids.insert(key.clone(), abs_weight_id);
                        break;
                    }
                }
            }
        }
    }
}
