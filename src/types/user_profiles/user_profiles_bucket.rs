use serde::{Deserialize, Serialize};

use crate::types::profile::{UserProfile, UID};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct UserProfilesBucket {
    pub uid: UID,
    pub items: Vec<UserProfile>,
}

impl UserProfilesBucket {
    pub fn new(uid: UID, items: Vec<UserProfile>) -> Self {
        Self { uid, items }
    }
}
