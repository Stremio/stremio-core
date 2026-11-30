use core::fmt;

#[cfg(test)]
use chrono::offset::TimeZone;
use chrono::serde::ts_seconds;
use chrono::{DateTime, Duration, Utc};
#[cfg(test)]
use derivative::Derivative;
use serde::{Deserialize, Serialize};
use serde_with::{serde_as, DefaultOnError, DefaultOnNull, DurationSeconds, NoneAsEmptyString};

use crate::types::profile::PremiumPrefs;
use crate::{constants::NEW_USER_DAYS, runtime::Env};

#[serde_as]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(Derivative))]
#[cfg_attr(test, derivative(Default))]
pub struct TraktInfo {
    #[serde(with = "ts_seconds")]
    #[cfg_attr(test, derivative(Default(value = "Utc.timestamp_opt(0, 0).unwrap()")))]
    pub created_at: DateTime<Utc>,
    #[serde_as(as = "DurationSeconds<i64>")]
    #[cfg_attr(test, derivative(Default(value = "Duration::zero()")))]
    pub expires_in: Duration,
    #[cfg_attr(test, derivative(Default(value = r#"String::from("token")"#)))]
    pub access_token: String,
}
impl fmt::Debug for TraktInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TraktInfo")
            .field("created_at", &self.created_at)
            .field("expires_in", &self.expires_in)
            .field("access_token", &"<SENSITIVE>")
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[cfg_attr(test, derive(Default))]
pub struct GDPRConsent {
    pub tos: bool,
    pub privacy: bool,
    pub marketing: bool,
    pub from: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(Derivative))]
#[cfg_attr(test, derivative(Default))]
#[serde(transparent)]
pub struct UserId(pub String);

impl std::str::FromStr for UserId {
    type Err = ();

    fn from_str(user_id: &str) -> Result<Self, Self::Err> {
        Ok(Self(user_id.to_owned()))
    }
}

impl TryFrom<String> for UserId {
    type Error = ();

    fn try_from(user_id: String) -> Result<Self, ()> {
        Ok(Self(user_id))
    }
}

#[cfg(test)]
impl From<&str> for UserId {
    fn from(user_id: &str) -> Self {
        Self(user_id.to_string())
    }
}

impl AsRef<str> for UserId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl core::fmt::Display for UserId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserFeatures {
    pub profiles: u32,
    pub catalog_weights: bool,
    pub stream_presets: bool,
    pub downloads: bool,
}

#[serde_as]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(test, derive(Derivative))]
#[cfg_attr(test, derivative(Default))]
pub struct User {
    #[serde(rename = "_id")]
    pub id: UserId,
    pub email: String,
    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnNull<NoneAsEmptyString>")]
    pub fb_id: Option<String>,
    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnNull<NoneAsEmptyString>")]
    pub apple_id: Option<String>,
    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnNull<NoneAsEmptyString>")]
    pub avatar: Option<String>,
    #[cfg_attr(test, derivative(Default(value = "Utc.timestamp_opt(0, 0).unwrap()")))]
    pub last_modified: DateTime<Utc>,
    #[cfg_attr(test, derivative(Default(value = "Utc.timestamp_opt(0, 0).unwrap()")))]
    pub date_registered: DateTime<Utc>,
    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    pub trakt: Option<TraktInfo>,
    #[serde(rename = "premium_expire")]
    pub premium_expire: Option<DateTime<Utc>>,
    #[serde(default)]
    pub premium_prefs: Option<PremiumPrefs>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde_as(deserialize_as = "DefaultOnError")]
    pub features: Option<UserFeatures>,
    #[serde(rename = "parent_id")]
    pub parent_id: Option<UserId>,
    #[serde(rename = "gdpr_consent")]
    pub gdpr_consent: GDPRConsent,
}

impl User {
    pub fn is_new_user<E: Env + 'static>(&self) -> bool {
        let now = E::now();
        now.signed_duration_since(self.date_registered) < NEW_USER_DAYS
    }

    pub fn is_master_account(&self) -> bool {
        self.parent_id.is_none()
    }

    pub fn is_profile_user(&self) -> bool {
        self.parent_id.is_some()
    }

    pub fn has_premium<E: Env + 'static>(&self) -> bool {
        self.premium_expire
            .map(|expire| expire > E::now())
            .unwrap_or(false)
    }

    pub fn get_profile_name(&self) -> Option<&String> {
        let user_profiles = self.premium_prefs.as_ref()?.user_profiles.as_ref()?;
        let user_id = self.id.0.as_str();
        user_profiles.get(user_id)?.name.as_ref()
    }
}
