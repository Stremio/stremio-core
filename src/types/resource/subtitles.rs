#[cfg(test)]
use derivative::Derivative;
use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[cfg_attr(test, derive(Derivative))]
#[cfg_attr(test, derivative(Default))]
#[serde(rename_all = "camelCase", from = "SubtitlesResponse")]
pub struct Subtitles {
    pub id: String,
    pub lang: String,
    #[cfg_attr(
        test,
        derivative(Default(value = "Url::parse(\"protocol://host\").unwrap()"))
    )]
    pub url: Url,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Optional filename or release name for the player's release-details view.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_group: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_group_offset: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fonts: Vec<Url>,
}

#[derive(Deserialize)]
#[serde(rename = "Subtitles", rename_all = "camelCase")]
struct SubtitlesResponse {
    id: String,
    lang: String,
    url: Url,
    label: Option<String>,
    release_label: Option<String>,
    subtitle_file_name: Option<String>,
    movie_release_name: Option<String>,
    sub_group: Option<u32>,
    sub_group_offset: Option<i64>,
    #[serde(default)]
    fonts: Vec<Url>,
}

impl From<SubtitlesResponse> for Subtitles {
    fn from(response: SubtitlesResponse) -> Self {
        Self {
            id: response.id,
            lang: response.lang,
            url: response.url,
            label: response.label,
            release_label: response
                .release_label
                .or(response.subtitle_file_name)
                .or(response.movie_release_name),
            sub_group: response.sub_group,
            sub_group_offset: response.sub_group_offset,
            fonts: response.fonts,
        }
    }
}
