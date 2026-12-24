use core::fmt;

use std::collections::HashMap;

use chrono::{serde::ts_milliseconds, DateTime, Utc};
use derive_more::TryInto;
use itertools::Itertools;
use serde::{
    de::{Error, SeqAccess, Visitor},
    Deserialize, Deserializer, Serialize,
};
use serde_with::{serde_as, DisplayFromStr, VecSkipError};
use tracing::warn;
use url::Url;

use crate::types::{
    addon::Descriptor,
    content_settings::CatalogWeights,
    library::LibraryItem,
    player::VideoInfo,
    profile::{AuthKey, DescriptorUniqueVecAdapter, User, UserId},
    True, UniqueVec, UniqueVecAdapter,
};

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum APIResult<T> {
    #[serde(rename = "error")]
    Err(APIError),
    #[serde(rename = "result")]
    Ok(T),
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[cfg_attr(test, derive(Default))]
pub struct APIError {
    pub message: String,
    pub code: u64,
}

impl<T> APIResult<T> {
    pub fn into_result(self) -> Result<T, APIError> {
        self.into()
    }
}

impl<T> From<APIResult<T>> for Result<T, APIError> {
    fn from(api_result: APIResult<T>) -> Self {
        match api_result {
            APIResult::Ok(x) => Result::Ok(x),
            APIResult::Err(err) => Result::Err(err),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", from = "RawCollectionResponse")]
pub struct CollectionResponse {
    pub addons: Vec<Descriptor>,
    pub last_modified: DateTime<Utc>,
    #[serde(skip)]
    pub skipped_addons: Vec<SkippedAddon>,
}

impl CollectionResponse {
    // Whether the account has addons that are missing from `addons`.
    // Saving `addons` to the API would then delete them from the account.
    pub fn is_partial(&self) -> bool {
        !self.skipped_addons.is_empty()
    }
}

// An addon from the API collection that could not be parsed
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SkippedAddon {
    // Only the origin, because the path of a configured addon can contain credentials
    pub transport_origin: Option<String>,
    pub error: String,
}

impl SkippedAddon {
    fn new(transport_url: Option<Url>, error: impl fmt::Display) -> Self {
        match transport_url {
            Some(transport_url) => Self {
                transport_origin: Some(transport_url.origin().ascii_serialization()),
                error: error.to_string(),
            },
            // The original error would include the invalid URL
            None => Self {
                transport_origin: None,
                error: "missing or invalid transportUrl".to_owned(),
            },
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCollectionResponse {
    addons: AddonCollection,
    last_modified: DateTime<Utc>,
}

impl From<RawCollectionResponse> for CollectionResponse {
    fn from(response: RawCollectionResponse) -> Self {
        Self {
            addons: response.addons.addons,
            last_modified: response.last_modified,
            skipped_addons: response.addons.skipped_addons,
        }
    }
}

struct AddonCollection {
    addons: Vec<Descriptor>,
    skipped_addons: Vec<SkippedAddon>,
}

impl<'de> Deserialize<'de> for AddonCollection {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct AddonCollectionVisitor;

        impl<'de> Visitor<'de> for AddonCollectionVisitor {
            type Value = AddonCollection;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a sequence of addons")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut addons = vec![];
                let mut skipped_addons = vec![];
                while let Some(value) = seq.next_element::<serde_json::Value>()? {
                    let transport_url = value
                        .get("transportUrl")
                        .and_then(|transport_url| Url::deserialize(transport_url).ok());
                    match serde_path_to_error::deserialize::<_, Descriptor>(value) {
                        Ok(addon) => addons.push(addon),
                        Err(error) => {
                            let skipped_addon = SkippedAddon::new(transport_url, error);
                            warn!(?skipped_addon, "Skipped an addon that failed to parse");
                            skipped_addons.push(skipped_addon);
                        }
                    }
                }
                match skipped_addons.first() {
                    Some(SkippedAddon { error, .. }) if addons.is_empty() => Err(A::Error::custom(
                        format!("none of the addons could be parsed: {error}"),
                    )),
                    _ => Ok(AddonCollection {
                        addons: addons
                            .into_iter()
                            .unique_by(DescriptorUniqueVecAdapter::hash)
                            .collect(),
                        skipped_addons,
                    }),
                }
            }
        }

        deserializer.deserialize_seq(AddonCollectionVisitor)
    }
}

#[derive(Serialize, Deserialize)]
pub struct AuthResponse {
    #[serde(rename = "authKey")]
    pub key: AuthKey,
    pub user: User,
}

impl fmt::Debug for AuthResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthResponse")
            .field("key", &"<SENSITIVE>")
            .field("user", &self.user)
            .finish()
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataExportResponse {
    pub export_id: String,
}

#[derive(PartialEq, Eq, Deserialize, Debug)]
pub struct LibraryItemModified(
    pub String,
    #[serde(with = "ts_milliseconds")] pub DateTime<Utc>,
);

#[derive(Debug, Serialize, Deserialize)]
pub struct SuccessResponse {
    pub success: True,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub struct LinkCodeResponse {
    pub code: String,
    pub link: String,
    pub qrcode: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkAuthKey {
    pub auth_key: String,
}

impl fmt::Debug for LinkAuthKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LinkAuthKey")
            .field("auth_key", &"<SENSITIVE>")
            .finish()
    }
}

#[derive(Clone, TryInto, Serialize, Deserialize, Debug)]
#[cfg_attr(test, derive(PartialEq, Eq))]
#[serde(untagged)]
pub enum LinkDataResponse {
    AuthKey(LinkAuthKey),
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ModalAddon {
    pub name: String,
    pub manifest_url: Url,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct GetModalResponse {
    pub id: String,
    pub title: String,
    pub message: String,
    pub image_url: Url,
    pub addon: Option<ModalAddon>,
    pub external_url: Option<Url>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct GetNotificationResponse {
    pub id: String,
    pub title: String,
    pub message: String,
    pub external_url: Option<Url>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub struct GeoResponse {
    pub country: Option<String>,
}

/// API response for the [`LibraryItem`]s which skips invalid items
/// when deserializing.
#[serde_as]
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(transparent)]
pub struct LibraryItemsResponse(#[serde_as(as = "VecSkipError<_>")] pub Vec<LibraryItem>);

impl LibraryItemsResponse {
    pub fn new() -> Self {
        Self(Vec::new())
    }
}

#[serde_as]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SkipGapsResponse {
    /// Returns the matched attribute: Opensubtitles Hash, File name or season/episode
    ///
    /// Primarily used for debugging
    pub accuracy: String,
    /// The key of the map is the duration of video
    /// and the value is the skip gaps - skip history and outro
    #[serde_as(as = "HashMap<DisplayFromStr, _>")]
    pub gaps: HashMap<u64, SkipGaps>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SkipGaps {
    #[serde(default)]
    pub seek_history: Vec<SeekEvent>,
    #[serde(default)]
    pub outro: Option<u64>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SeekEvent {
    pub records: u64,
    #[serde(rename = "seekFrom")]
    pub from: u64,
    #[serde(rename = "seekTo")]
    pub to: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthenticateProfileResponse {
    #[serde(rename = "authKey")]
    pub auth_key: AuthKey,
    pub user: User,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportAccountCounts {
    pub library_items: u64,
    pub addons: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportAccountResponse {
    pub profile_id: UserId,
    pub imported: ImportAccountCounts,
    pub skipped: ImportAccountCounts,
}

/// Response for batch profile data fetching
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfilesAddonsResponse {
    pub profiles: HashMap<String, ProfileDataEntry>,
}

#[serde_as]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileDataEntry {
    #[serde_as(deserialize_as = "UniqueVec<Vec<_>, DescriptorUniqueVecAdapter>")]
    pub addons: Vec<Descriptor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub catalog_weights: Option<CatalogWeights>,
}

pub type GetVideoInfoResponse = VideoInfo;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SupporterTokenResponse {
    pub token: String,
    pub expires_in: i64,
}

#[cfg(test)]
mod test {
    use serde_json::json;

    use super::*;

    #[test]
    fn deserialize_skip_gaps_response() {
        {
            let skip_outro_response = json!({
                "result": {
                    "accuracy": "",
                    "gaps": {},
                },
            });

            let response =
                serde_json::from_value::<APIResult<SkipGapsResponse>>(skip_outro_response)
                    .expect("Should deserialize empty response");

            match response {
                APIResult::Ok(result) => {
                    assert_eq!(
                        result,
                        SkipGapsResponse {
                            accuracy: "".into(),
                            gaps: HashMap::default(),
                        }
                    )
                }
                APIResult::Err(error) => panic!("Expected success and not an error: {error:?}"),
            }
        }

        // Gaps returned - intro and outro gaps
        {
            let skip_outro_response = json!({
                "result": {
                    "accuracy": "byEpisode",
                    "gaps": {
                        "1295200": {
                            "seekHistory": [],
                            "outro":null
                        },
                        "1295189": {
                            "seekHistory": [],
                            "outro": 1167627
                        },
                        "1340131": {
                            "seekHistory": [
                                {"records": 71, "seekFrom": 103856, "seekTo": 147857}
                            ],
                            "outro": 1218668
                        },
                        "1340171": {
                            "seekHistory": [
                                {"records": 15, "seekFrom": 104865, "seekTo": 147452}
                            ],
                            "outro": 1238020
                        }
                    }
                },
            });

            let response =
                serde_json::from_value::<APIResult<SkipGapsResponse>>(skip_outro_response)
                    .expect("Should deserialize response");
            match response {
                APIResult::Ok(result) => {
                    assert_eq!("byEpisode", result.accuracy,);
                    assert_eq!(4, result.gaps.len());
                }
                APIResult::Err(error) => panic!("Expected success and not an error: {error:?}"),
            }
        }
    }

    #[test]
    fn deserialization_of_api_response_with_path_and_without() {
        {
            let api_response_error = json!({
                "error": {
                    "message": "Failed to do XX",
                    "code": 400,
                }
            });
            let deserialized_result =
                serde_json::from_value::<APIResult<Vec<()>>>(api_response_error)
                    .expect("Should deserialize");
            assert_eq!(
                APIResult::Err(APIError {
                    message: "Failed to do XX".into(),
                    code: 400
                }),
                deserialized_result
            );
        }

        {
            let api_response_result = json!({
                "result": [],
            });

            let deserialized_result =
                serde_json::from_value::<APIResult<Vec<()>>>(api_response_result)
                    .expect("Should deserialize");
            assert_eq!(APIResult::<Vec<()>>::Ok(vec![]), deserialized_result);
        }

        // bad API response - error and result present, should return error
        {
            let api_response_result = json!({
                "error": {
                    "message": "Failed to do XX",
                    "code": 400,
                },
                "result": [],
            });

            let deserialized_err =
                serde_json::from_value::<APIResult<Vec<()>>>(api_response_result)
                    .expect_err("Should return an error");

            assert_eq!(
                deserialized_err.to_string(),
                "invalid value: map, expected map with a single key"
            )
        }

        // bad API response - error and result present, should return error
        {
            let api_response_result = json!({
                "error": null,
                "result": [],
            })
            .to_string();

            let mut deserializer = serde_json::Deserializer::from_str(api_response_result.as_str());

            let deserialized_err =
                serde_path_to_error::deserialize::<_, APIResult<Vec<()>>>(&mut deserializer)
                    .expect_err("Should return an error being null");
            assert_eq!(
                deserialized_err.inner().to_string(),
                "invalid type: null, expected struct APIError at line 1 column 13"
            )
        }
    }
}
