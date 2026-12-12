use crate::constants::OFFICIAL_ADDONS;
use crate::runtime::Env;
use crate::types::addon::Descriptor;
use crate::types::profile::{Auth, AuthKey, Settings, UserFeatures};
use crate::types::{UniqueVec, UniqueVecAdapter};
use serde::{Deserialize, Deserializer, Serialize};
use serde_with::{serde_as, DefaultOnNull, IfIsHumanReadable};
use std::collections::BTreeMap;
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
    #[serde(default)]
    #[serde_as(deserialize_as = "IfIsHumanReadable<DefaultOnNull>")]
    pub settings: Settings,
    /// Settings of the other users that were active on this device, keyed by user id
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "deserialize_inactive_settings"
    )]
    pub inactive_settings: BTreeMap<String, Settings>,
}

impl Default for Profile {
    fn default() -> Self {
        Profile {
            auth: None,
            master_key: None,
            addons: OFFICIAL_ADDONS.to_owned(),
            addons_locked: false,
            settings: Settings::default(),
            inactive_settings: BTreeMap::new(),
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

    /// Active settings and inactive slots after `next_uid` becomes the active user.
    ///
    /// The outgoing user's settings are archived and the incoming user's slot, or `fallback`
    /// when there is none, is restored. Device-wide fields keep their current values.
    pub fn settings_for(
        &self,
        next_uid: Option<&UserId>,
        fallback: Settings,
    ) -> (Settings, BTreeMap<String, Settings>) {
        let mut inactive_settings = self.inactive_settings.clone();
        let uid = self.uid();
        if uid.as_ref() == next_uid {
            return (self.settings.clone(), inactive_settings);
        }
        if let Some(uid) = uid {
            inactive_settings.insert(uid.0, self.settings.clone());
        }
        let settings = next_uid
            .and_then(|next_uid| inactive_settings.remove(&next_uid.0))
            .unwrap_or(fallback);
        let device = self.settings.to_owned();
        let settings = Settings {
            gamepad_support: device.gamepad_support,
            streaming_server_url: device.streaming_server_url,
            server_in_foreground: device.server_in_foreground,
            hardware_decoding: device.hardware_decoding,
            gpu_video_processing: device.gpu_video_processing,
            video_mode: device.video_mode,
            frame_rate_matching_strategy: device.frame_rate_matching_strategy,
            audio_passthrough: device.audio_passthrough,
            surround_sound: device.surround_sound,
            streaming_server_warning_dismissed: device.streaming_server_warning_dismissed,
            send_crash_reports: device.send_crash_reports,
            esc_exit_fullscreen: device.esc_exit_fullscreen,
            pause_on_minimize: device.pause_on_minimize,
            quit_on_close: device.quit_on_close,
            discord_rpc_enabled: device.discord_rpc_enabled,
            profile_lock_timeout: device.profile_lock_timeout,
            profile_lock_last_activity: device.profile_lock_last_activity,
            ..settings
        };
        (settings, inactive_settings)
    }

    pub fn find_addon(&self, transport_url: &Url) -> Option<&Descriptor> {
        self.addons
            .iter()
            .find(|addon| addon.transport_url == *transport_url)
    }
}

/// Fills fields missing from an archived slot with their defaults and drops slots that
/// cannot be decoded, so settings schema changes never fail loading the profile.
fn deserialize_inactive_settings<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, Settings>, D::Error> {
    let slots = Option::<BTreeMap<String, serde_json::Value>>::deserialize(deserializer)?;
    Ok(slots
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(uid, slot)| {
            let mut settings = serde_json::to_value(Settings::default()).ok()?;
            settings
                .as_object_mut()?
                .extend(slot.as_object()?.to_owned());
            serde_json::from_value(settings)
                .ok()
                .map(|settings| (uid, settings))
        })
        .collect())
}

struct DescriptorUniqueVecAdapter;

impl UniqueVecAdapter for DescriptorUniqueVecAdapter {
    type Input = Descriptor;
    type Output = Url;
    fn hash(descriptor: &Descriptor) -> Url {
        descriptor.transport_url.to_owned()
    }
}
