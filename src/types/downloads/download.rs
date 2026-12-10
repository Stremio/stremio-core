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
    #[serde(rename(deserialize = "running"))]
    Running,
    #[serde(rename(deserialize = "paused"))]
    Paused,
    #[serde(rename(deserialize = "finished"))]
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
    pub url: Option<Url>,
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

#[serde_as]
#[derive(Deserialize, Debug)]
#[serde(transparent)]
pub struct DownloadsResponse(#[serde_as(deserialize_as = "VecSkipError<_>")] pub Vec<Download>);

#[derive(Serialize, Debug)]
pub struct AddDownloadRequest {
    pub url: Url,
    pub package: DownloadPackage,
    pub assets: Vec<AddDownloadAsset>,
}

#[derive(Serialize, Debug)]
pub struct AddDownloadAsset {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<Url>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<MetaItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}
