use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum VideoScale {
    Contain,
    Cover,
    Fill,
}

#[derive(Clone, Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IntroOutro {
    pub intro: Option<IntroData>,
    pub outro: Option<u64>,
}

#[derive(Clone, Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IntroData {
    pub from: u64,
    pub to: u64,
    pub duration: Option<u64>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct VideoParams {
    /// Opensubtitles hash usually retrieved from a streaming server endpoint.
    ///
    /// It's used for requesting subtitles from Opensubtitles.
    #[serde(rename = "osHash", alias = "hash")]
    pub hash: Option<String>,
    #[serde(rename = "fileSize", alias = "size")]
    pub size: Option<u64>,
    #[serde(rename = "fileName", alias = "filename")]
    pub filename: Option<String>,
    #[serde(skip_serializing)]
    pub fps_milli: Option<u32>,
    #[serde(skip_serializing)]
    pub embedded_subtitle_signature: Option<String>,
}

#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct VideoInfo {
    pub height: Option<u64>,
    pub width: Option<u64>,
    // in microseconds
    pub frame_rate: Option<u64>,
}
