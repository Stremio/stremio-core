use std::collections::HashMap;

use itertools::Itertools;
use serde::{Deserialize, Serialize};

use crate::constants::{
    CALENDAR_VIDEOS_IDS_EXTRA_NAME, CATALOG_RESOURCE_NAME, LAST_VIDEOS_IDS_EXTRA_NAME,
    META_RESOURCE_NAME, SEARCH_EXTRA_NAME,
};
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

    fn with_id(&self, id: i32) -> Self {
        let id = if self.is_hidden() { -id } else { id };
        match self {
            Self::Simple(_) => Self::Simple(id),
            Self::WithTitle(_, title) => Self::WithTitle(id, title.clone()),
        }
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

    /// Remap complete legacy Board weights before required-extra catalogs are removed.
    /// Current and incomplete weight sets are left unchanged.
    pub(crate) fn migrate_board_required_extra_catalogs(&mut self, addons: &[Descriptor]) {
        let legacy_catalogs = board_catalog_keys(addons, is_legacy_board_catalog);
        let current_catalogs = board_catalog_keys(addons, is_board_catalog);

        if legacy_catalogs == current_catalogs
            || self.board.is_empty()
            || has_catalog_weight_ids(&self.board, current_catalogs.len())
            || !has_catalog_weight_ids(&self.board, legacy_catalogs.len())
        {
            return;
        }

        let board = self
            .board
            .iter()
            .filter_map(|weight| {
                let legacy_catalog = &legacy_catalogs[catalog_weight_id(weight)? - 1];
                let current_id = current_catalogs
                    .iter()
                    .position(|catalog| catalog == legacy_catalog)?
                    + WEIGHT_ID_BASE;
                Some(weight.with_id(current_id as i32))
            })
            .collect::<Vec<_>>();

        if board.len() == current_catalogs.len() {
            self.board = board;
        }
    }
}

fn is_board_catalog(catalog: &ManifestCatalog) -> bool {
    !catalog.any_extra_names_supported([LAST_VIDEOS_IDS_EXTRA_NAME, CALENDAR_VIDEOS_IDS_EXTRA_NAME])
        && !catalog.has_required_extra()
}

fn is_legacy_board_catalog(catalog: &ManifestCatalog) -> bool {
    !catalog.any_extra_names_supported([LAST_VIDEOS_IDS_EXTRA_NAME, CALENDAR_VIDEOS_IDS_EXTRA_NAME])
        && !catalog.extra_name_required(SEARCH_EXTRA_NAME)
}

fn board_catalog_keys(
    addons: &[Descriptor],
    is_catalog: fn(&ManifestCatalog) -> bool,
) -> Vec<ContentSettingsKey> {
    addons
        .iter()
        .filter(|descriptor| {
            descriptor.manifest.resources.iter().any(|resource| {
                [CATALOG_RESOURCE_NAME, META_RESOURCE_NAME].contains(&resource.name())
            })
        })
        .flat_map(|descriptor| {
            descriptor
                .manifest
                .catalogs
                .iter()
                .filter(move |catalog| is_catalog(catalog))
                .map(move |catalog| {
                    ContentSettingsKey::from((&ContentSettingsGroup::Board, descriptor, catalog))
                })
        })
        .collect()
}

fn has_catalog_weight_ids(weights: &[CatalogWeight], count: usize) -> bool {
    if weights.len() != count {
        return false;
    }

    let mut seen = vec![false; count + WEIGHT_ID_BASE];
    weights.iter().all(|weight| {
        catalog_weight_id(weight).is_some_and(|id| {
            if id < WEIGHT_ID_BASE || id > count || seen[id] {
                return false;
            }
            seen[id] = true;
            true
        })
    })
}

fn catalog_weight_id(weight: &CatalogWeight) -> Option<usize> {
    weight.id().checked_abs()?.try_into().ok()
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
        self.remove_catalogs_where(|key| key.transport_url == *transport_url);
    }

    pub(crate) fn remove_catalogs_where<F>(&mut self, mut should_remove: F)
    where
        F: FnMut(&ContentSettingsKey) -> bool,
    {
        let keys_to_remove: Vec<_> = self
            .items
            .keys()
            .filter(|key| should_remove(key))
            .cloned()
            .collect();
        if keys_to_remove.is_empty() {
            return;
        }

        for key in &keys_to_remove {
            self.items.remove(key);
            self.weight_ids.remove(key);
        }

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

    pub fn remove_orphaned_catalog_entries(&mut self, addons: &[Descriptor]) {
        self.remove_catalogs_where(|key| {
            let (Some(catalog_type), Some(catalog_id)) = (key.r#type.as_ref(), key.id.as_ref())
            else {
                return false;
            };
            addons
                .iter()
                .find(|addon| addon.transport_url == key.transport_url)
                .is_some_and(|addon| {
                    addon
                        .manifest
                        .find_catalog(catalog_id, catalog_type)
                        .is_none()
                })
        });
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
