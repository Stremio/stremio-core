use serde::{Deserialize, Serialize};

#[derive(Debug, Eq, PartialEq, Clone, Serialize, Deserialize)]
pub struct ContentSettings {
    pub position: usize,
    pub hidden: bool,
}
