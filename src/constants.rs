use std::collections::HashMap;

use once_cell::sync::Lazy;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC};
use tracing::trace;
use url::Url;

use crate::types::addon::{Descriptor, ExtraProp, OptionsLimit};

pub const SCHEMA_VERSION_STORAGE_KEY: &str = "schema_version";
pub const PROFILE_STORAGE_KEY: &str = "profile";
pub const PROFILE_PIN_STORAGE_KEY: &str = "profile_pin";
pub const LIBRARY_STORAGE_KEY: &str = "library";
pub const LIBRARY_RECENT_STORAGE_KEY: &str = "library_recent";
pub const STREAMS_STORAGE_KEY: &str = "streams";
pub const SEARCH_HISTORY_STORAGE_KEY: &str = "search_history";
pub const STREAMING_SERVER_URLS_STORAGE_KEY: &str = "streaming_server_urls";
pub const NOTIFICATIONS_STORAGE_KEY: &str = "notifications";
pub const CALENDAR_STORAGE_KEY: &str = "calendar";
pub const DISMISSED_EVENTS_STORAGE_KEY: &str = "dismissed_events";
pub const CONTENT_SETTINGS_STORAGE_KEY: &str = "content_settings";
pub const STREAM_PRESETS_STORAGE_KEY: &str = "stream_presets";
pub const REMOTE_CONFIG_STORAGE_KEY: &str = "remote_config";
pub const LIBRARY_COLLECTION_NAME: &str = "libraryItem";
/// How far back an incremental library sync looks before the last clean sync.
/// Covers clock differences between devices and pushes that failed after it.
pub const LIBRARY_SYNC_SINCE_MARGIN_DAYS: i64 = 7;
/// Incremental library syncs fall back to a full one this often, to catch items whose mtime
/// is older than the margin when they reach the API (edited on a device that was offline).
pub const LIBRARY_FULL_SYNC_INTERVAL_HOURS: i64 = 24;
pub const SEARCH_EXTRA_NAME: &str = "search";
pub const LAST_VIDEOS_IDS_EXTRA_NAME: &str = "lastVideosIds";
pub const CALENDAR_VIDEOS_IDS_EXTRA_NAME: &str = "calendarVideosIds";
/// `https://{ADDON_UR}/meta/...` resource
pub const META_RESOURCE_NAME: &str = "meta";
pub const STREAM_RESOURCE_NAME: &str = "stream";
/// `https://{ADDON_URL}/catalog/...` resource
pub const CATALOG_RESOURCE_NAME: &str = "catalog";
pub const SUBTITLES_RESOURCE_NAME: &str = "subtitles";
pub const PLAYER_RESOURCE_NAME: &str = "player";
pub const LIBRARY_RESOURCE_NAME: &str = "library";
pub const ADDON_MANIFEST_PATH: &str = "/manifest.json";
pub const ADDON_LEGACY_PATH: &str = "/stremio/v1";
pub const CATALOG_PAGE_SIZE: usize = 100;
pub const CATALOG_PREVIEW_SIZE: usize = 100;
pub const LIBRARY_RECENT_COUNT: usize = 200;
pub const NOTIFICATION_ITEMS_COUNT: usize = 100;
/// Maximum calendar items to fetch from `calendarIds` resource
pub const CALENDAR_ITEMS_COUNT: usize = 100;
pub const LIBRARY_EVENT_VIDEOS_COUNT: usize = 100;

/// Account age in days to be considered a new user
pub const NEW_USER_DAYS: chrono::Duration = chrono::Duration::days(30);

pub const REMOTE_CONFIG_DEFAULT_REFRESH_SECONDS: u64 = 300;
pub const REMOTE_CONFIG_MIN_REFRESH_SECONDS: u64 = 60;
pub const REMOTE_CONFIG_MAX_REFRESH_SECONDS: u64 = 86400;
pub const REMOTE_CONFIG_RETRY_INTERVAL: chrono::Duration = chrono::Duration::seconds(60);
pub const REMOTE_CONFIG_MAX_AGE: chrono::Duration = chrono::Duration::days(7);
pub const REMOTE_CONFIG_GEO_MAX_AGE: chrono::Duration = chrono::Duration::hours(24);
pub const REMOTE_CONFIG_DEFAULT_COOLDOWN_SECONDS: u64 = 86400;
pub const REMOTE_CONFIG_MAX_COOLDOWN_SECONDS: u64 = 2_592_000;
pub const REMOTE_CONFIG_OUTBOX_CAPACITY: usize = 50;
pub const REMOTE_CONFIG_OUTBOX_MAX_AGE: chrono::Duration = chrono::Duration::days(7);
pub const REMOTE_CONFIG_EVENTS_BATCH_SIZE: usize = 20;
pub const REMOTE_CONFIG_RECORD_MAX_AGE: chrono::Duration = chrono::Duration::days(365);
pub const REMOTE_CONFIG_ASSIGNMENT_MAX_ABSENCE: chrono::Duration = chrono::Duration::days(30);
pub const REMOTE_CONFIG_MAX_ACCOUNT_KEYS: usize = 8;

pub const OPEN_SUBTITLES_ADDON_ID: &str = "org.stremio.opensubtitlesv3";
pub const SUPPORTER_SUBTITLES_MAX_OFFSET_MS: i64 = 30_000;
pub const SUPPORTER_SUBTITLES_OFFSET_STEP_MS: i64 = 250;
pub const SUPPORTER_SUBTITLES_MAX_APPENDED_PER_LANGUAGE: usize = 3;
pub const SUPPORTER_SUBTITLES_MAX_FALLBACK_CANDIDATES: usize = 3;
pub const SUPPORTER_TOKEN_RENEW_BEFORE_SECONDS: i64 = 60;

/// A `LibraryItem` is considered watched once we've watched more than the `duration * threshold`:
///
/// `LibraryItem.state.time_watched` > `LibraryItem.state.duration` * [`WATCHED_THRESHOLD_COEF`]
pub const WATCHED_THRESHOLD_COEF: f64 = 0.7;
pub const DOWNLOAD_SUBTITLES_PER_LANGUAGE: usize = 2;
pub const CREDITS_THRESHOLD_COEF: f64 = 0.9;
/// The latest migration scheme version
pub const SCHEMA_VERSION: u32 = 31;
pub const IMDB_LINK_CATEGORY: &str = "imdb";
pub const GENRES_LINK_CATEGORY: &str = "Genres";
pub const CINEMETA_TOP_CATALOG_ID: &str = "top";
/// Only found in Cinemeta catalogs, i.e. [`CINEMETA_CATALOGS_URL`]
pub const CINEMETA_FEED_CATALOG_ID: &str = "feed.json";
pub const IMDB_TITLE_PATH: &str = "title";
pub const YOUTUBE_ADDON_ID_PREFIX: &str = "yt_id:";
pub const URI_COMPONENT_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');

pub const USER_LIKES_SUPPORTED_ID_PREFIXES: &[&str] = &["tt", "tmdb", "kitsu"];

pub const USER_LIKES_SUPPORTED_TYPES: &[&str] = &["movie", "series"];

/// In milliseconds
pub const PLAYER_IGNORE_SEEK_AFTER: u64 = 600_000;

pub static BASE64: base64::engine::general_purpose::GeneralPurpose =
    base64::engine::general_purpose::STANDARD;

pub static CINEMETA_CATALOGS_URL: Lazy<Url> = Lazy::new(|| {
    Url::parse("https://cinemeta-catalogs.strem.io").expect("CINEMETA_URL parse failed")
});

/// Manifest URL for Cinemeta V3
pub static CINEMETA_URL: Lazy<Url> = Lazy::new(|| {
    Url::parse("https://v3-cinemeta.strem.io/manifest.json").expect("CINEMETA_URL parse failed")
});
pub static USER_LIKES_API_URL: Lazy<Url> =
    Lazy::new(|| Url::parse("https://likes.stremio.com").expect("API_URL parse failed"));
pub static API_URL: Lazy<Url> =
    Lazy::new(|| Url::parse("https://api.strem.io").expect("API_URL parse failed"));
pub static LINK_API_URL: Lazy<Url> =
    Lazy::new(|| Url::parse("https://link.stremio.com").expect("LINK_API_URL parse failed"));
pub static STREAMING_SERVER_URL: Lazy<Url> =
    Lazy::new(|| Url::parse("http://127.0.0.1:11470").expect("STREAMING_SERVER_URL parse failed"));
pub static IMDB_URL: Lazy<Url> =
    Lazy::new(|| Url::parse("https://imdb.com").expect("IMDB_URL parse failed"));
pub static OFFICIAL_ADDONS: Lazy<Vec<Descriptor>> = Lazy::new(|| {
    if std::env::var("EMPTY_OFFICIAL_ADDONS").unwrap_or("0".to_string()) == "1" {
        trace!("Official addons are disabled");
        return serde_json::from_str("[]").expect("OFFICIAL_ADDONS parse failed");
    } else {
        let addons_str = stremio_official_addons::get_addons_string();
        return serde_json::from_slice(&addons_str).expect("OFFICIAL_ADDONS parse failed");
    }
});
pub static SKIP_EXTRA_PROP: Lazy<ExtraProp> = Lazy::new(|| ExtraProp {
    name: "skip".to_owned(),
    is_required: false,
    options: vec![],
    options_limit: OptionsLimit::default(),
});
pub static VIDEO_HASH_EXTRA_PROP: Lazy<ExtraProp> = Lazy::new(|| ExtraProp {
    name: "videoHash".to_owned(),
    is_required: false,
    options: vec![],
    options_limit: OptionsLimit::default(),
});
pub static VIDEO_SIZE_EXTRA_PROP: Lazy<ExtraProp> = Lazy::new(|| ExtraProp {
    name: "videoSize".to_owned(),
    is_required: false,
    options: vec![],
    options_limit: OptionsLimit::default(),
});
pub static VIDEO_FILENAME_EXTRA_PROP: Lazy<ExtraProp> = Lazy::new(|| ExtraProp {
    name: "filename".to_owned(),
    is_required: false,
    options: vec![],
    options_limit: OptionsLimit::default(),
});
pub static LAST_VIDEOS_IDS_EXTRA_PROP: Lazy<ExtraProp> = Lazy::new(|| ExtraProp {
    name: "lastVideosIds".to_owned(),
    is_required: false,
    options: vec![],
    options_limit: OptionsLimit(1),
});
pub static CALENDAR_IDS_EXTRA_PROP: Lazy<ExtraProp> = Lazy::new(|| ExtraProp {
    name: "calendarVideosIds".to_owned(),
    is_required: false,
    options: vec![],
    options_limit: OptionsLimit(1),
});
pub static EPG_DATE_EXTRA_PROP: Lazy<ExtraProp> = Lazy::new(|| ExtraProp {
    name: "date".to_owned(),
    is_required: false,
    options: vec![],
    options_limit: OptionsLimit(1),
});
pub static TYPE_PRIORITIES: Lazy<HashMap<&'static str, i32>> = Lazy::new(|| {
    vec![
        ("all", 5),
        ("movie", 4),
        ("series", 3),
        ("channel", 2),
        ("tv", 1),
        ("other", i32::MIN),
    ]
    .into_iter()
    .collect()
});
