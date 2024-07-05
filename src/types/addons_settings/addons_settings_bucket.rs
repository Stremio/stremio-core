use std::collections::HashMap;
use std::hash::Hash;

use serde::{Deserialize, Serialize};
use serde_with::serde_as;
use url::Url;

use crate::types::addon::{Descriptor, ManifestCatalog};
use crate::types::addons_settings::AddonSettings;
use crate::types::profile::UID;

#[derive(Hash, Eq, PartialEq, Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddonSettingsKey {
    pub transport_url: Url,
    pub id: Option<String>,
    pub r#type: Option<String>,
}

impl From<(&Descriptor, &ManifestCatalog)> for AddonSettingsKey {
    fn from((descriptor, manifest_catalog): (&Descriptor, &ManifestCatalog)) -> Self {
        Self {
            transport_url: descriptor.transport_url.to_owned(),
            id: Some(manifest_catalog.id.to_owned()),
            r#type: Some(manifest_catalog.r#type.to_owned()),
        }
    }
}

impl From<&Descriptor> for AddonSettingsKey {
    fn from(descriptor: &Descriptor) -> Self {
        Self {
            transport_url: descriptor.transport_url.to_owned(),
            id: None,
            r#type: None,
        }
    }
}

#[derive(Hash, Eq, PartialEq, Debug, Clone, Serialize, Deserialize)]
pub enum AddonsSettingsCategory {
    All,
    Board,
    Search,
    Streams,
}

#[serde_as]
#[derive(Default, Eq, PartialEq, Debug, Clone, Serialize, Deserialize)]
pub struct AddonsSettingsBucket {
    pub uid: UID,
    #[serde_as(as = "Vec<(_, Vec<(_, _)>)>")]
    pub items: HashMap<AddonsSettingsCategory, HashMap<AddonSettingsKey, AddonSettings>>,
}

impl AddonsSettingsBucket {
    pub fn new(uid: UID) -> Self {
        let mut items = HashMap::new();
        items.insert(AddonsSettingsCategory::Board, HashMap::new());
        items.insert(AddonsSettingsCategory::Search, HashMap::new());
        items.insert(AddonsSettingsCategory::Streams, HashMap::new());

        Self { uid, items }
    }

    pub fn add_item_to(
        &mut self,
        category: AddonsSettingsCategory,
        key: AddonSettingsKey,
        value: AddonSettings,
    ) {
        match category {
            AddonsSettingsCategory::All => {
                self.items.iter_mut().for_each(|(.., items)| {
                    items.entry(key.to_owned()).or_insert(value.to_owned());
                });
            }
            other => {
                self.items.entry(other).and_modify(|items| {
                    items.entry(key).or_insert(value);
                });
            }
        }
    }

    pub fn modify_item_from<F>(
        &mut self,
        category: &AddonsSettingsCategory,
        key: &AddonSettingsKey,
        f: F,
    ) where
        F: FnOnce(&mut AddonSettings),
    {
        self.items.entry(category.to_owned()).and_modify(|items| {
            items.entry(key.to_owned()).and_modify(f);
        });
    }

    pub fn retain_items_from<F: Copy>(&mut self, category: &AddonsSettingsCategory, f: F)
    where
        F: FnMut(&AddonSettingsKey, &mut AddonSettings) -> bool,
    {
        match category {
            AddonsSettingsCategory::All => {
                self.items
                    .iter_mut()
                    .for_each(|(.., items)| items.retain(f));
            }
            other => {
                self.items
                    .entry(other.to_owned())
                    .and_modify(|items| items.retain(f));
            }
        }
    }

    pub fn get_from(
        &self,
        category: &AddonsSettingsCategory,
        key: AddonSettingsKey,
    ) -> Option<&AddonSettings> {
        self.items.get(category).and_then(|items| items.get(&key))
    }

    pub fn is_addon_hidden_from(
        &self,
        category: &AddonsSettingsCategory,
        addon: &Descriptor,
    ) -> bool {
        let key = AddonSettingsKey::from(addon);
        match self.get_from(category, key) {
            Some(item) => item.hidden,
            None => false,
        }
    }

    pub fn is_addon_catalog_hidden_from(
        &self,
        category: &AddonsSettingsCategory,
        addon: &Descriptor,
        catalog: &ManifestCatalog,
    ) -> bool {
        let key = AddonSettingsKey::from((addon, catalog));
        match self.get_from(category, key) {
            Some(item) => item.hidden,
            None => false,
        }
    }

    pub fn get_addon_position_from(
        &self,
        category: &AddonsSettingsCategory,
        addon: &Descriptor,
    ) -> Option<usize> {
        let key = AddonSettingsKey::from(addon);
        match self.get_from(category, key) {
            Some(item) => Some(item.position),
            None => Some(0),
        }
    }

    pub fn get_addon_catalog_position_from(
        &self,
        category: &AddonsSettingsCategory,
        addon: &Descriptor,
        catalog: &ManifestCatalog,
    ) -> Option<usize> {
        let key = AddonSettingsKey::from((addon, catalog));
        match self.get_from(category, key) {
            Some(item) => Some(item.position),
            None => Some(0),
        }
    }
}
