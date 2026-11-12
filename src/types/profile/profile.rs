use crate::constants::OFFICIAL_ADDONS;
use crate::runtime::Env;
use crate::types::addon::Descriptor;
use crate::types::profile::{Auth, AuthKey, Settings, UserFeatures};
use crate::types::{UniqueVec, UniqueVecAdapter};
use serde::{Deserialize, Serialize};
use serde_with::serde_as;
use url::Url;

use super::UserId;

/// User ID
///
/// `Some` when authenticated
/// `None` if not authenticated
pub type UID = Option<UserId>;

#[serde_as]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub auth: Option<Auth>,
    /// Master account auth key, stored when using a profile user
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub master_key: Option<AuthKey>,
    #[serde_as(deserialize_as = "UniqueVec<Vec<_>, DescriptorUniqueVecAdapter>")]
    pub addons: Vec<Descriptor>,
    /// This locking flag is raised when the API addon fetch request has failed
    /// in order to avoid overwriting the user's addons in the API
    /// if they install a new addon locally when we have defaulted to the official ones
    #[serde(default)]
    pub addons_locked: bool,
    pub settings: Settings,
}

impl Default for Profile {
    fn default() -> Self {
        Profile {
            auth: None,
            master_key: None,
            addons: OFFICIAL_ADDONS.to_owned(),
            addons_locked: false,
            settings: Settings::default(),
        }
    }
}

impl Profile {
    pub fn uid(&self) -> UID {
        self.auth.as_ref().map(|auth| auth.user.id.to_owned())
    }
    pub fn auth_key(&self) -> Option<&AuthKey> {
        self.auth.as_ref().map(|auth| &auth.key)
    }

    /// check whether the user has Trakt authentication token
    /// will return `false` if the token has expired
    pub fn has_trakt<E: Env>(&self) -> bool {
        self.auth
            .as_ref()
            .and_then(|auth| auth.user.trakt.as_ref())
            .map(|trakt| E::now() < trakt.created_at + trakt.expires_in)
            .unwrap_or_default()
    }

    pub fn has_premium<E: Env>(&self) -> bool {
        self.auth
            .as_ref()
            .and_then(|auth| {
                auth.user
                    .premium_expire
                    .map(|premium_expire| premium_expire > E::now())
            })
            .unwrap_or_default()
    }

    pub fn has_feature<E: Env>(&self, feature: impl Fn(&UserFeatures) -> bool) -> bool {
        self.has_premium::<E>()
            || self
                .auth
                .as_ref()
                .and_then(|auth| auth.user.features.as_ref())
                .is_some_and(feature)
    }

    pub fn find_addon(&self, transport_url: &Url) -> Option<&Descriptor> {
        self.addons
            .iter()
            .find(|addon| addon.transport_url == *transport_url)
    }
}

struct DescriptorUniqueVecAdapter;

impl UniqueVecAdapter for DescriptorUniqueVecAdapter {
    type Input = Descriptor;
    type Output = Url;
    fn hash(descriptor: &Descriptor) -> Url {
        descriptor.transport_url.to_owned()
    }
}
