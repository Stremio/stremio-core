use std::{
    fmt::{Display, Formatter},
    str::FromStr,
};

use itertools::Itertools;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_with::serde_as;
use url::Url;

use crate::types::addon::{Descriptor, ManifestCatalog};
use crate::types::content_settings::ContentSettingsGroup;

#[derive(Hash, Eq, PartialEq, Debug, Clone)]
#[serde_as]
pub struct ContentSettingsKey {
    pub group: ContentSettingsGroup,
    pub transport_url: Url,
    pub r#type: Option<String>,
    pub id: Option<String>,
}

impl From<(&ContentSettingsGroup, &Descriptor, &ManifestCatalog)> for ContentSettingsKey {
    fn from(
        (group, descriptor, manifest_catalog): (
            &ContentSettingsGroup,
            &Descriptor,
            &ManifestCatalog,
        ),
    ) -> Self {
        Self {
            group: group.to_owned(),
            transport_url: descriptor.transport_url.to_owned(),
            id: Some(manifest_catalog.id.to_owned()),
            r#type: Some(manifest_catalog.r#type.to_owned()),
        }
    }
}

impl From<(&ContentSettingsGroup, &Descriptor)> for ContentSettingsKey {
    fn from((group, descriptor): (&ContentSettingsGroup, &Descriptor)) -> Self {
        Self {
            group: group.to_owned(),
            transport_url: descriptor.transport_url.to_owned(),
            id: None,
            r#type: None,
        }
    }
}

impl Display for ContentSettingsKey {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        let string = vec![
            Some(self.group.to_string()),
            Some(self.transport_url.to_string()),
            self.r#type.clone(),
            self.id.clone(),
        ]
        .into_iter()
        .flatten()
        .collect_vec()
        .join("|");

        write!(f, "{}", string)
    }
}

impl FromStr for ContentSettingsKey {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let parts: Vec<&str> = s.split('|').collect();
        if parts.is_empty() {
            return Err("Invalid input string".into());
        }

        let group = ContentSettingsGroup::from_str(&format!("\"{}\"", parts[0]))
            .map_err(|e| format!("Failed to parse group: {:?}", e))?;
        let transport_url = parts
            .get(1)
            .ok_or("Missing transport URL".to_string())
            .and_then(|url| Url::parse(url).map_err(|e| e.to_string()))?;
        let r#type = parts.get(2).cloned().map(String::from);
        let id = parts.get(3).cloned().map(String::from);

        Ok(ContentSettingsKey {
            group,
            transport_url,
            r#type,
            id,
        })
    }
}

impl<'de> Deserialize<'de> for ContentSettingsKey {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        ContentSettingsKey::from_str(&s).map_err(serde::de::Error::custom)
    }
}

impl Serialize for ContentSettingsKey {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}
