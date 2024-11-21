use serde::{Deserialize, Serialize};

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
    /// Streaming Url
    pub streaming_url: Option<String>,
}
