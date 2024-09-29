use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::types::addon::{Descriptor, ManifestCatalog};
use crate::types::content_settings::{ContentSettings, ContentSettingsGroup, ContentSettingsKey};
use crate::types::profile::UID;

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
        self.get(key).map_or(false, |item| item.hidden)
    }

    pub fn catalog_hidden(
        &self,
        group: &ContentSettingsGroup,
        addon: &Descriptor,
        catalog: &ManifestCatalog,
    ) -> bool {
        let key = ContentSettingsKey::from((group, addon, catalog));
        self.get(key).map_or(false, |item| item.hidden)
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
}
