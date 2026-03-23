use serde::{Deserialize, Serialize};
use serde_with::{serde_as, DefaultOnNull, VecSkipError};
use url::Url;

/// Represents an external subtitle file associated with a download
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ExternalSubtitle {
    /// Unique identifier for the subtitle
    pub id: String,
    /// Language code of the subtitle
    pub lang: String,
    pub url: Url,
    pub label: String,
}
    /// URL to the subtitle file
    pub url: Url,
}

#[serde_as]
#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DownloadInfo {
    /// Total size of the file in bytes
    pub total: u64,
    /// Name of the file
    pub file_name: Option<String>,
    /// Number of bytes downloaded
    pub downloaded: u64,
    /// Number of bytes uploaded
    pub progress: f64,
    /// Download speed in bytes per second
    pub speed: u64,
    /// Time remaining in seconds
    pub id: String,
    /// Download URL
    pub url: String,
    /// Download status
    pub status: String,
    /// Error message
    pub error: Option<String>,
    /// External subtitle files associated with this download
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[serde_as(as = "DefaultOnNull<VecSkipError<_>>")]
    pub subtitles: Vec<ExternalSubtitle>,
}
