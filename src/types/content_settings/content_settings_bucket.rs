use std::collections::HashMap;
use std::hash::Hash;

use serde::{Deserialize, Serialize};
use serde_with::serde_as;

use crate::types::addon::{Descriptor, ManifestCatalog};
use crate::types::content_settings::{ContentSettings, ContentSettingsKey};
use crate::types::profile::UID;

#[derive(Hash, Eq, PartialEq, Debug, Clone, Serialize, Deserialize)]
pub enum ContentSettingsCategory {
    Board,
    Search,
    Streams,
}

#[serde_as]
#[derive(Default, Eq, PartialEq, Debug, Clone, Serialize, Deserialize)]
pub struct ContentSettingsBucket {
    pub uid: UID,
    #[serde_as(as = "Vec<(_, Vec<(_, _)>)>")]
    pub items: HashMap<ContentSettingsCategory, HashMap<ContentSettingsKey, ContentSettings>>,
}

impl ContentSettingsBucket {
    pub fn new(uid: UID) -> Self {
        let mut items = HashMap::new();
        items.insert(ContentSettingsCategory::Board, HashMap::new());
        items.insert(ContentSettingsCategory::Search, HashMap::new());
        items.insert(ContentSettingsCategory::Streams, HashMap::new());

        Self { uid, items }
    }

    pub fn add(
        &mut self,
        category: ContentSettingsCategory,
        key: ContentSettingsKey,
        value: ContentSettings,
    ) {
        self.items.entry(category).and_modify(|items| {
            items.entry(key).or_insert(value);
        });
    }

    pub fn modify<F>(&mut self, category: &ContentSettingsCategory, key: &ContentSettingsKey, f: F)
    where
        F: FnOnce(&mut ContentSettings),
    {
        self.items.entry(category.to_owned()).and_modify(|items| {
            items.entry(key.to_owned()).and_modify(f);
        });
    }

    pub fn retain<F>(&mut self, f: F)
    where
        F: Copy + FnMut(&ContentSettingsKey, &mut ContentSettings) -> bool,
    {
        self.items
            .iter_mut()
            .for_each(|(.., items)| items.retain(f));
    }

    pub fn get(
        &self,
        category: &ContentSettingsCategory,
        key: ContentSettingsKey,
    ) -> Option<&ContentSettings> {
        self.items.get(category).and_then(|items| items.get(&key))
    }

    pub fn addon_hidden(&self, category: &ContentSettingsCategory, addon: &Descriptor) -> bool {
        let key = ContentSettingsKey::from(addon);
        match self.get(category, key) {
            Some(item) => item.hidden,
            None => false,
        }
    }

    pub fn catalog_hidden(
        &self,
        category: &ContentSettingsCategory,
        addon: &Descriptor,
        catalog: &ManifestCatalog,
    ) -> bool {
        let key = ContentSettingsKey::from((addon, catalog));
        match self.get(category, key) {
            Some(item) => item.hidden,
            None => false,
        }
    }

    pub fn addon_position(
        &self,
        category: &ContentSettingsCategory,
        addon: &Descriptor,
    ) -> Option<usize> {
        let key = ContentSettingsKey::from(addon);
        match self.get(category, key) {
            Some(item) => Some(item.position),
            None => Some(0),
        }
    }

    pub fn catalog_position(
        &self,
        category: &ContentSettingsCategory,
        addon: &Descriptor,
        catalog: &ManifestCatalog,
    ) -> Option<usize> {
        let key = ContentSettingsKey::from((addon, catalog));
        match self.get(category, key) {
            Some(item) => Some(item.position),
            None => Some(0),
        }
    }
}
