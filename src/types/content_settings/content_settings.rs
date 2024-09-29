use std::{
    fmt::{Display, Formatter},
    str::FromStr,
};

use serde::{Deserialize, Serialize};

#[derive(Debug, Eq, PartialEq, Clone, Serialize, Deserialize)]
pub struct ContentSettings {
    pub group: ContentSettingsGroup,
    pub position: usize,
    pub hidden: bool,
    pub title: Option<String>,
}

#[derive(Hash, Eq, PartialEq, Debug, Clone, Serialize, Deserialize)]
pub enum ContentSettingsGroup {
    Board,
    Search,
    Streams,
}

impl Display for ContentSettingsGroup {
    fn fmt(&self, f: &mut Formatter) -> std::fmt::Result {
        write!(f, "{:?}", self)
    }
}

impl FromStr for ContentSettingsGroup {
    type Err = ();

    fn from_str(input: &str) -> Result<ContentSettingsGroup, Self::Err> {
        match input {
            "Board" => Ok(ContentSettingsGroup::Board),
            "Search" => Ok(ContentSettingsGroup::Search),
            "Streams" => Ok(ContentSettingsGroup::Streams),
            _ => Err(()),
        }
    }
}
