use serde::{Deserialize, Serialize};
use serde_with::serde_as;
use url::Url;

mod device_info;
pub use device_info::*;

mod network_info;
pub use network_info::*;

mod response;
pub use response::*;

mod request;
pub use request::*;

mod settings;
pub use settings::*;

mod statistics;
pub use statistics::*;

mod download_info;
pub use download_info::*;

use super::resource::SeriesInfo;
use crate::types::{torrent::InfoHash, DefaultOnBool};

///
/// # Examples
///
/// ```
/// use stremio_core::types::streaming_server::CreatedTorrent;
/// let json = serde_json::json!({
///     "torrent": {
///         "infoHash": "df389295484b3059a4726dc6d8a57f71bb5f4c81",
///     },
///     "peerSearch": { "min": 40, "max": 100, "sources": ["dht:df389295484b3059a4726dc6d8a57f71bb5f4c81", "https://exmaple.com/source"]},
///     "guessFileIdx": false,
/// });
///
/// let created_torrent = serde_json::from_value::<CreatedTorrent>(json).expect("Should deserialize");
/// assert!(created_torrent.guess_file_idx.is_none());
/// ```
#[serde_as]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedTorrent {
    pub torrent: Torrent,
    pub peer_search: PeerSearch,
    /// Make the server guess the `fileIdx` based on [`SeriesInfo`].
    ///
    /// `stremio-video` sends `false` when no Guessing should be done.
    /// If `None, the server will perform no guessing
    #[serde_as(deserialize_as = "DefaultOnBool")]
    #[serde(default)]
    pub guess_file_idx: Option<SeriesInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Torrent {
    pub info_hash: InfoHash,
}

pub(crate) fn join_path<I>(base_url: &Url, segments: I) -> Option<Url>
where
    I: IntoIterator,
    I::Item: AsRef<str>,
{
    let mut url = base_url.clone();
    url.set_query(None);
    url.set_fragment(None);
    url.path_segments_mut()
        .ok()?
        .pop_if_empty()
        .extend(segments);
    Some(url)
}

pub(crate) fn join_path_with_query<I, Q, K, V>(base_url: &Url, segments: I, query: Q) -> Option<Url>
where
    I: IntoIterator,
    I::Item: AsRef<str>,
    Q: IntoIterator<Item = (K, V)>,
    K: AsRef<str>,
    V: AsRef<str>,
{
    let mut url = join_path(base_url, segments)?;
    let mut query = query.into_iter().peekable();
    if query.peek().is_some() {
        url.query_pairs_mut().extend_pairs(query);
    }
    Some(url)
}
