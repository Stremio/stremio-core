use crate::types::profile::UID;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryFolder {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

pub type LibraryFoldersMap = HashMap<String, LibraryFolder>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct LibraryFoldersBucket {
    pub uid: UID,
    #[serde(default)]
    pub folders: LibraryFoldersMap,
}

impl LibraryFoldersBucket {
    pub fn new(uid: UID) -> Self {
        LibraryFoldersBucket {
            uid,
            ..Default::default()
        }
    }

    /// Generate a unique ID from a name
    fn generate_id(&self, name: &str) -> String {
        let mut id = name.to_lowercase().replace(' ', "_");
        if self.folders.contains_key(&id) {
            id = format!("{}_{}", id, self.folders.len());
        }
        id
    }

    /// Create a folder, returning its generated id on success.
    pub fn create_folder(
        &mut self,
        name: String,
        color: Option<String>,
        icon: Option<String>,
    ) -> Option<String> {
        if name.trim().is_empty() {
            return None;
        }

        let id = self.generate_id(&name);
        self.folders
            .insert(id.clone(), LibraryFolder { name, color, icon });
        Some(id)
    }

    pub fn update_folder(
        &mut self,
        id: &str,
        name: Option<String>,
        color: Option<String>,
        icon: Option<String>,
    ) -> bool {
        match self.folders.get_mut(id) {
            Some(folder) => {
                if let Some(name) = name {
                    folder.name = name;
                }
                if color.is_some() {
                    folder.color = color;
                }
                if icon.is_some() {
                    folder.icon = icon;
                }
                true
            }
            None => false,
        }
    }

    pub fn delete_folder(&mut self, id: &str) -> bool {
        self.folders.remove(id).is_some()
    }

    pub fn update_from_api(&mut self, api_folders: LibraryFoldersMap) {
        self.folders = api_folders;
    }
}
