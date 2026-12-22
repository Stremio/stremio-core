use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_with::{serde_as, DefaultOnError, DefaultOnNull, TimestampMilliSeconds, VecSkipError};
use url::Url;

use crate::types::{
    addon::ResourceRequest,
    profile::UserId,
    resource::{MetaItem, MetaItemPreview, Stream, Video},
};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum DownloadStatus {
    #[serde(rename(deserialize = "running"), alias = "Running")]
    Running,
    #[serde(rename(deserialize = "paused"), alias = "Paused")]
    Paused,
    #[serde(rename(deserialize = "canceled"), alias = "Canceled")]
    Canceled,
    #[serde(rename(deserialize = "finished"), alias = "Finished")]
    Finished,
    #[serde(other)]
    Error,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DownloadOwner {
    pub profile_id: UserId,
    pub account_id: UserId,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DownloadPackage {
    pub meta_request: ResourceRequest,
    pub stream_request: ResourceRequest,
    pub stream: Stream,
    pub meta: MetaItemPreview,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<Video>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<DownloadOwner>,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "lowercase")]
pub enum DownloadAssetStatus {
    Pending,
    Finished,
    Error,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DownloadAsset {
    pub key: String,
    pub status: DownloadAssetStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_file: Option<DownloadFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

#[serde_as]
#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Download {
    pub id: String,
    #[serde(default = "server_provider")]
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_file: Option<DownloadFile>,
    pub status: DownloadStatus,
    pub progress: f64,
    #[serde_as(deserialize_as = "DefaultOnNull")]
    pub total: u64,
    pub downloaded: u64,
    pub speed: u64,
    pub error: Option<String>,
    pub file_name: Option<String>,
    #[serde(default)]
    #[serde_as(deserialize_as = "Option<TimestampMilliSeconds<i64>>")]
    pub created_at: Option<DateTime<Utc>>,
    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnError")]
    pub package: Option<DownloadPackage>,
    #[serde(default)]
    #[serde_as(deserialize_as = "DefaultOnNull<VecSkipError<_>>")]
    pub assets: Vec<DownloadAsset>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DownloadFile {
    pub relative: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadLocation {
    pub folder_url: Url,
    pub server_url: Url,
}

impl DownloadFile {
    fn append_to(&self, mut base: Url) -> Option<Url> {
        let mut path = base.path_segments_mut().ok()?;
        path.pop_if_empty();
        for segment in self.relative.split('/') {
            if matches!(segment, "" | "." | "..") {
                return None;
            }
            path.push(segment);
        }
        drop(path);
        Some(base)
    }

    pub fn file_url(&self, location: &DownloadLocation) -> Option<Url> {
        self.append_to(location.folder_url.clone())
    }

    pub fn playback_url(&self, location: &DownloadLocation) -> Option<Url> {
        self.append_to(crate::types::streaming_server::join_path(
            &location.server_url,
            ["downloads"],
        )?)
    }
}

fn server_provider() -> String {
    "server".to_owned()
}

impl Download {
    pub fn meta_id(&self) -> Option<&str> {
        self.package
            .as_ref()
            .map(|package| package.meta_request.path.id.as_str())
    }

    pub fn video_id(&self) -> Option<&str> {
        self.package
            .as_ref()
            .map(|package| package.stream_request.path.id.as_str())
    }

    pub fn owner(&self) -> Option<&DownloadOwner> {
        self.package
            .as_ref()
            .and_then(|package| package.owner.as_ref())
    }

    pub fn finished_asset(&self, key: &str) -> Option<&DownloadAsset> {
        self.assets
            .iter()
            .find(|asset| asset.key == key && asset.status == DownloadAssetStatus::Finished)
    }
}

#[derive(Serialize, Deserialize, Debug)]
pub struct AddDownloadRequest {
    pub provider: String,
    pub url: Url,
    pub package: DownloadPackage,
    pub meta: MetaItem,
    pub assets: Vec<AddDownloadAsset>,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct AddDownloadAsset {
    pub provider: String,
    pub key: String,
    pub url: Url,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}
