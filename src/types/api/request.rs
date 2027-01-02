use core::fmt;

use crate::constants::{API_URL, LINK_API_URL};
use crate::types::addon::Descriptor;
use crate::types::content_settings::CatalogWeights;
use crate::types::library::LibraryItem;
use crate::types::player::{VideoInfo, VideoParams};
use crate::types::profile::{AuthKey, GDPRConsent, Password, User, UserId};
use crate::types::remote_config::ConfigEvent;
use crate::types::resource::SeriesInfo;
use crate::types::stream_presets::StreamPresetsMap;
use chrono::{DateTime, Local};
#[cfg(test)]
use derivative::Derivative;
use http::Method;
use serde::{Deserialize, Serialize};
use url::Url;

pub trait FetchRequestParams<T> {
    /// Version path prefix for the request
    const VERSION: &'static str = "";

    fn endpoint(&self) -> Url;
    fn method(&self) -> Method;
    fn path(&self) -> String;

    /// Returns the versioned path for the API request.
    ///
    /// In case of v1 we do not have any prefix and the default [`FetchRequestParams::VERSION`] is an empty string.
    ///
    /// V1 path: `create`
    /// V2 path: `v2/create` (where version prefix is `"v2"`)
    fn version_path(&self) -> String {
        if Self::VERSION.is_empty() {
            self.path()
        } else {
            format!(
                "{version}/{path}",
                version = Self::VERSION,
                path = &self.path(),
            )
        }
    }
    fn query(&self) -> Option<String>;
    fn body(self) -> T;
}

#[derive(Clone, PartialEq, Eq, Serialize, Debug)]
#[serde(rename_all = "camelCase", untagged)]
pub enum AddonAction {
    /// Set the entire addon collection (single)
    SetAddons { addons: Vec<Descriptor> },
    /// Add a single addon to all profiles
    AddAddon {
        #[serde(rename = "addAddon")]
        add_addon: Box<Descriptor>,
    },
    /// Remove a single addon from all profiles
    RemoveAddon {
        #[serde(rename = "removeAddon")]
        remove_addon: Url,
    },
}

#[derive(Clone, PartialEq, Eq, Serialize, Debug)]
#[serde(tag = "type")]
pub enum APIRequest {
    Auth(AuthRequest),
    #[serde(rename_all = "camelCase")]
    Logout {
        auth_key: AuthKey,
    },
    #[serde(rename_all = "camelCase")]
    DeleteAccount {
        auth_key: AuthKey,
        password: Password,
    },
    #[serde(rename_all = "camelCase")]
    AddonCollectionGet {
        auth_key: AuthKey,
        update: bool,
    },
    #[serde(rename_all = "camelCase")]
    AddonCollectionSet {
        auth_key: AuthKey,
        #[serde(flatten)]
        action: AddonAction,
    },
    /// Offer the local addons so the API can repair entries of the stored collection
    /// whose descriptors are missing on the server. The API never changes the entries
    /// it can read.
    #[serde(rename_all = "camelCase")]
    AddonCollectionRestore {
        auth_key: AuthKey,
        addons: Vec<Descriptor>,
    },
    #[serde(rename_all = "camelCase")]
    GetUser {
        auth_key: AuthKey,
    },
    #[serde(rename_all = "camelCase")]
    SaveUser {
        auth_key: AuthKey,
        #[serde(flatten)]
        user: User,
    },
    #[serde(rename_all = "camelCase")]
    SaveCatalogWeights(SaveCatalogWeightsRequest),
    #[serde(rename_all = "camelCase")]
    SaveStreamPresets(SaveStreamPresetsRequest),
    #[serde(rename_all = "camelCase")]
    DataExport {
        auth_key: AuthKey,
    },
    #[serde(rename_all = "camelCase")]
    Events {
        auth_key: AuthKey,
        events: Vec<serde_json::Value>,
    },
    /// Sends Seek log request to the API
    #[serde(rename_all = "camelCase")]
    SeekLog(SeekLogRequest),
    /// Retrieve Skip gaps for Intro and Outro in movie series from the API
    #[serde(rename_all = "camelCase")]
    SkipGaps(SkipGapsRequest),
    /// Put video info
    #[serde(rename_all = "camelCase")]
    PutVideoInfo(PutVideoInfoRequest),
    /// Get video info
    #[serde(rename_all = "camelCase")]
    GetVideoInfo(GetVideoInfoRequest),
    #[serde(rename_all = "camelCase")]
    SupporterToken {
        auth_key: AuthKey,
        audience: String,
    },
    #[serde(rename_all = "camelCase")]
    GetModal {
        date: DateTime<Local>,
    },
    GetGeo {},
    ConfigEvents {
        platform: String,
        events: Vec<ConfigEvent>,
    },
    /// Create a new profile user
    #[serde(rename_all = "camelCase")]
    CreateProfile {
        auth_key: AuthKey,
        name: Option<String>,
        clone_addons: bool,
        pin: Option<String>,
        can_manage_addons: Option<bool>,
        avatar: Option<i32>,
        gravatar_hash: Option<String>,
    },
    /// Update an existing profile
    #[serde(rename_all = "camelCase")]
    UpdateProfile {
        auth_key: AuthKey,
        profile_id: UserId,
        name: Option<String>,
        pin: Option<String>,
        can_manage_addons: Option<bool>,
        avatar: Option<i32>,
        gravatar_hash: Option<String>,
    },
    /// Delete a profile (soft delete)
    #[serde(rename_all = "camelCase")]
    DeleteProfile {
        auth_key: AuthKey,
        profile_id: UserId,
    },
    /// Authenticate a profile with PIN and get profile auth key
    #[serde(rename_all = "camelCase")]
    AuthenticateProfile {
        auth_key: AuthKey,
        profile_id: UserId,
        pin: String,
    },
    /// Set addons for a specific profile (master only)
    #[serde(rename_all = "camelCase")]
    SetProfileAddons {
        auth_key: AuthKey,
        profile_id: UserId,
        #[serde(flatten)]
        action: AddonAction,
    },
    /// Save catalog weights for a specific profile (master only)
    #[serde(rename_all = "camelCase")]
    SaveProfileCatalogWeights {
        auth_key: AuthKey,
        profile_id: UserId,
        catalog_weights: CatalogWeights,
    },
    /// Get addons and catalog weights for all sub-profiles (master only)
    #[serde(rename_all = "camelCase")]
    GetProfilesAddons {
        auth_key: AuthKey,
    },
    /// Import another account into an existing or a new profile (master only)
    #[serde(rename_all = "camelCase")]
    ImportAccount {
        auth_key: AuthKey,
        source_auth_key: AuthKey,
        #[serde(skip_serializing_if = "Option::is_none")]
        profile_id: Option<UserId>,
        #[serde(skip_serializing_if = "Option::is_none")]
        new_profile: Option<ImportAccountNewProfile>,
    },
}

#[derive(Clone, PartialEq, Eq, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ImportAccountNewProfile {
    pub name: Option<String>,
    pub pin: Option<String>,
    pub avatar: Option<i32>,
    pub gravatar_hash: Option<String>,
    pub can_manage_addons: Option<bool>,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SeekLog {
    /// in milliseconds
    #[serde(rename = "seekFrom")]
    pub from: u64,
    /// in milliseconds
    #[serde(rename = "seekTo")]
    pub to: u64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SeekLogRequest {
    /// Opensubtitles hash returned by the server
    #[serde(rename = "osId")]
    pub os_hash: String,
    pub item_id: String,
    #[serde(flatten)]
    pub series_info: SeriesInfo,
    /// Stream name hash
    ///
    /// base64 encoded SHA-256 hash of the Stream file name.
    #[serde(rename = "stHash")]
    pub stream_name_hash: String,
    pub duration: u64,
    pub seek_history: Vec<SeekLog>,
    /// The time (in milliseconds) when the user decided to play the next video/episode
    pub skip_outro: Vec<u64>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SkipGapsRequest {
    /// User's Auth Key, this requests requires premium account.
    pub auth_key: AuthKey,
    /// Opensubtitles hash returned by the server
    #[serde(rename = "osId")]
    pub os_hash: String,
    pub item_id: String,
    #[serde(flatten)]
    pub series_info: SeriesInfo,
    /// Stream name hash
    ///
    /// base64 encoded SHA-256 hash of the Stream file name.
    #[serde(rename = "stHash")]
    pub stream_name_hash: String,
    /// Current playing stream duration in milliseconds.
    pub duration: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PutVideoInfoRequest {
    pub auth_key: AuthKey,
    #[serde(flatten)]
    pub params: VideoParams,
    #[serde(flatten)]
    pub info: VideoInfo,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GetVideoInfoRequest {
    pub auth_key: AuthKey,
    #[serde(flatten)]
    pub params: VideoParams,
}

#[derive(Clone, PartialEq, Eq, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SaveStreamPresetsRequest {
    pub auth_key: AuthKey,
    pub stream_presets: StreamPresetsMap,
}

#[derive(Clone, PartialEq, Eq, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SaveCatalogWeightsRequest {
    pub auth_key: AuthKey,
    pub catalog_weights: CatalogWeights,
}

impl FetchRequestParams<APIRequest> for APIRequest {
    fn endpoint(&self) -> Url {
        API_URL.to_owned()
    }
    fn method(&self) -> Method {
        Method::POST
    }
    fn path(&self) -> String {
        match self {
            APIRequest::Auth(AuthRequest::Login { .. }) => "login".to_owned(),
            APIRequest::Auth(AuthRequest::LoginWithToken { .. }) => "loginWithToken".to_owned(),
            APIRequest::Auth(AuthRequest::Facebook { .. }) => "authWithFacebook".to_owned(),
            APIRequest::Auth(AuthRequest::Apple { .. }) => "authWithApple".to_owned(),
            APIRequest::Auth(AuthRequest::Register { .. }) => "register".to_owned(),
            APIRequest::Logout { .. } => "logout".to_owned(),
            APIRequest::DeleteAccount { .. } => "deleteUser".to_owned(),
            APIRequest::AddonCollectionGet { .. } => "addonCollectionGet".to_owned(),
            APIRequest::AddonCollectionSet { .. } => "addonCollectionSet".to_owned(),
            APIRequest::AddonCollectionRestore { .. } => "addonCollectionRestore".to_owned(),
            APIRequest::GetUser { .. } => "getUser".to_owned(),
            APIRequest::SaveUser { .. } => "saveUser".to_owned(),
            APIRequest::SaveCatalogWeights { .. } => "premiumPrefs/saveCatalogWeights".to_owned(),
            APIRequest::SaveStreamPresets { .. } => "premiumPrefs/saveStreamPresets".to_owned(),
            APIRequest::DataExport { .. } => "dataExport".to_owned(),
            APIRequest::Events { .. } => "events".to_owned(),
            APIRequest::SeekLog { .. } => "seekLog".to_owned(),
            APIRequest::SkipGaps { .. } => "getSkipGaps".to_owned(),
            APIRequest::PutVideoInfo { .. } => "putVideoInfo".to_owned(),
            APIRequest::GetVideoInfo { .. } => "getVideoInfo".to_owned(),
            APIRequest::SupporterToken { .. } => "supporterToken".to_owned(),
            APIRequest::GetModal { .. } => "getModal".to_owned(),
            APIRequest::GetGeo { .. } => "getGeo".to_owned(),
            APIRequest::ConfigEvents { .. } => "configEvents".to_owned(),
            APIRequest::CreateProfile { .. } => "premiumPrefs/createProfile".to_owned(),
            APIRequest::UpdateProfile { .. } => "premiumPrefs/updateProfile".to_owned(),
            APIRequest::DeleteProfile { .. } => "premiumPrefs/deleteProfile".to_owned(),
            APIRequest::AuthenticateProfile { .. } => "premiumPrefs/authenticateProfile".to_owned(),
            APIRequest::SetProfileAddons { .. } => "premiumPrefs/setProfileAddons".to_owned(),
            APIRequest::SaveProfileCatalogWeights { .. } => {
                "premiumPrefs/saveProfileCatalogWeights".to_owned()
            }
            APIRequest::GetProfilesAddons { .. } => "premiumPrefs/getProfilesAddons".to_owned(),
            APIRequest::ImportAccount { .. } => "premiumPrefs/importAccount".to_owned(),
        }
    }
    fn query(&self) -> Option<String> {
        None
    }
    fn body(self) -> APIRequest {
        self
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(Derivative))]
#[cfg_attr(test, derivative(Default))]
#[serde(tag = "type")]
pub enum AuthRequest {
    #[cfg_attr(test, derivative(Default))]
    Login {
        email: String,
        password: String,
        #[serde(default)]
        facebook: bool,
    },
    Register {
        email: String,
        password: String,
        gdpr_consent: GDPRConsent,
    },
    Facebook {
        token: String,
    },
    Apple {
        token: String,
        sub: String,
        email: String,
        name: String,
    },
    LoginWithToken {
        token: String,
    },
}

impl fmt::Debug for AuthRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Login {
                email,
                password: _,
                facebook,
            } => f
                .debug_struct("Login")
                .field("email", email)
                .field("password", &"<SENSITIVE>")
                .field("facebook", facebook)
                .finish(),
            Self::Register {
                email,
                password: _,
                gdpr_consent,
            } => f
                .debug_struct("Register")
                .field("email", email)
                .field("password", &"<SENSITIVE>")
                .field("gdpr_consent", gdpr_consent)
                .finish(),
            Self::Facebook { token: _ } => f
                .debug_struct("Facebook")
                .field("token", &"<SENSITIVE>")
                .finish(),
            Self::Apple {
                token: _,
                sub,
                email,
                name,
            } => f
                .debug_struct("Apple")
                .field("token", &"<SENSITIVE>")
                .field("sub", sub)
                .field("email", email)
                .field("name", name)
                .finish(),
            Self::LoginWithToken { token: _ } => f
                .debug_struct("LoginWithToken")
                .field("token", &"<SENSITIVE>")
                .finish(),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[cfg_attr(test, derive(Derivative))]
#[cfg_attr(test, derivative(Default))]
#[serde(tag = "type")]
pub enum LinkRequest {
    #[cfg_attr(test, derivative(Default))]
    Create,
    Read {
        code: String,
    },
}
impl LinkRequest {}

impl FetchRequestParams<()> for LinkRequest {
    const VERSION: &'static str = "v2";

    fn endpoint(&self) -> Url {
        LINK_API_URL.to_owned()
    }
    fn method(&self) -> Method {
        Method::GET
    }
    fn path(&self) -> String {
        match self {
            LinkRequest::Create => "create".to_owned(),
            LinkRequest::Read { .. } => "read".to_owned(),
        }
    }
    fn query(&self) -> Option<String> {
        Some(serde_url_params::to_string(&self).expect("Serialize query params failed"))
    }
    fn body(self) {}
}

#[derive(Clone, PartialEq, Eq, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DatastoreRequest {
    pub auth_key: AuthKey,
    pub collection: String,
    #[serde(flatten)]
    pub command: DatastoreCommand,
}

impl FetchRequestParams<DatastoreRequest> for DatastoreRequest {
    fn endpoint(&self) -> Url {
        API_URL.to_owned()
    }
    fn method(&self) -> Method {
        Method::POST
    }
    fn path(&self) -> String {
        match &self.command {
            DatastoreCommand::Meta => "datastoreMeta".to_owned(),
            DatastoreCommand::Get { .. } => "datastoreGet".to_owned(),
            DatastoreCommand::Put { .. } => "datastorePut".to_owned(),
        }
    }
    fn query(&self) -> Option<String> {
        None
    }
    fn body(self) -> DatastoreRequest {
        self
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Debug)]
#[cfg_attr(test, derive(Derivative))]
#[cfg_attr(test, derivative(Default))]
#[serde(untagged)]
pub enum DatastoreCommand {
    #[cfg_attr(test, derivative(Default))]
    Meta,
    Get {
        #[serde(default)]
        ids: Vec<String>,
        all: bool,
    },
    Put {
        #[serde(default)]
        changes: Vec<LibraryItem>,
    },
}

#[cfg(test)]
mod tests {
    use http::Method;
    use serde_json::json;

    use crate::types::{
        api::{APIRequest, FetchRequestParams, ImportAccountNewProfile, SkipGapsRequest},
        profile::{AuthKey, UserId},
        resource::SeriesInfo,
    };

    #[test]
    fn skip_gaps_request_includes_stream_duration() {
        let request = APIRequest::SkipGaps(SkipGapsRequest {
            auth_key: AuthKey("auth-key".into()),
            os_hash: "os-hash".into(),
            item_id: "tt123:1:2".into(),
            series_info: SeriesInfo {
                season: 1,
                episode: 2,
            },
            stream_name_hash: "stream-hash".into(),
            duration: 1_234_567,
        });

        let value = serde_json::to_value(request).expect("request should serialize");
        assert_eq!(value["duration"], json!(1_234_567));
    }

    #[test]
    fn test_versioning_of_api_fetch_request_params() {
        struct V2Request;
        impl FetchRequestParams<()> for V2Request {
            const VERSION: &'static str = "v2";
            fn endpoint(&self) -> url::Url {
                "https://example.com/".parse().unwrap()
            }

            fn method(&self) -> Method {
                Method::POST
            }

            fn path(&self) -> String {
                "create".into()
            }

            fn query(&self) -> Option<String> {
                None
            }

            fn body(self) {}
        }

        let v2 = V2Request;
        assert_eq!("v2/create", v2.version_path());
    }

    #[test]
    fn profile_requests_serialize_gravatar_hash() {
        let create = serde_json::to_value(APIRequest::CreateProfile {
            auth_key: AuthKey("auth".to_owned()),
            name: Some("Profile".to_owned()),
            clone_addons: false,
            pin: None,
            can_manage_addons: None,
            avatar: Some(3),
            gravatar_hash: Some("hash".to_owned()),
        })
        .unwrap();
        assert_eq!(create["gravatarHash"], json!("hash"));

        let update = serde_json::to_value(APIRequest::UpdateProfile {
            auth_key: AuthKey("auth".to_owned()),
            profile_id: UserId("profile".to_owned()),
            name: None,
            pin: None,
            can_manage_addons: None,
            avatar: None,
            gravatar_hash: Some(String::new()),
        })
        .unwrap();
        assert_eq!(update["gravatarHash"], json!(""));
    }

    #[test]
    fn import_account_request_serializes_one_target() {
        let existing = serde_json::to_value(APIRequest::ImportAccount {
            auth_key: AuthKey("auth".to_owned()),
            source_auth_key: AuthKey("source".to_owned()),
            profile_id: Some(UserId("profile".to_owned())),
            new_profile: None,
        })
        .unwrap();
        assert_eq!(existing["sourceAuthKey"], json!("source"));
        assert_eq!(existing["profileId"], json!("profile"));
        assert!(existing.get("newProfile").is_none());

        let new = serde_json::to_value(APIRequest::ImportAccount {
            auth_key: AuthKey("auth".to_owned()),
            source_auth_key: AuthKey("source".to_owned()),
            profile_id: None,
            new_profile: Some(ImportAccountNewProfile {
                name: Some("Imported".to_owned()),
                pin: None,
                avatar: None,
                gravatar_hash: Some("hash".to_owned()),
                can_manage_addons: Some(true),
            }),
        })
        .unwrap();
        assert!(new.get("profileId").is_none());
        assert_eq!(new["newProfile"]["gravatarHash"], json!("hash"));
        assert_eq!(new["newProfile"]["canManageAddons"], json!(true));
    }
}
