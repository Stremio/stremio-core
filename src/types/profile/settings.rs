use crate::constants::STREAMING_SERVER_URL;
use crate::types::addon::ResourceRequest;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub interface_language: String,
    pub interface_scale: u8,
    pub interface_theme: Option<String>,
    pub hide_spoilers: bool,
    pub gamepad_support: bool,
    #[serde(deserialize_with = "deserialize_streaming_server_url")]
    pub streaming_server_url: Url,
    pub player_type: Option<String>,
    pub binge_watching: bool,
    pub play_in_background: bool,
    pub hardware_decoding: bool,
    pub gpu_video_processing: bool,
    pub video_mode: Option<String>,
    pub frame_rate_matching_strategy: FrameRateMatchingStrategy,
    pub next_video_notification_duration: u32,
    pub audio_passthrough: bool,
    pub audio_language: Option<String>,
    pub secondary_audio_language: Option<String>,
    pub subtitles_language: Option<String>,
    pub secondary_subtitles_language: Option<String>,
    pub subtitles_auto_select: bool,
    pub subtitles_size: u8,
    pub subtitles_font: String,
    pub subtitles_bold: bool,
    pub subtitles_offset: u8,
    pub subtitles_text_color: String,
    pub subtitles_background_color: String,
    pub subtitles_outline_color: String,
    pub subtitles_opacity: u8,
    pub ass_subtitles_styling: bool,
    /// Whether or not the Escape key should exists from the app when in Full screen.
    pub esc_exit_fullscreen: bool,
    /// The Seek time duration (in milliseconds) is when using the Arrow keys
    pub seek_time_duration: u32,
    /// The Seek short time duration (in milliseconds) is when we are finer seeking,
    /// e.g. using the Arrow keys + Shift
    pub seek_short_time_duration: u32,
    /// Whether we should pause the playback when the application get's minimized
    pub pause_on_minimize: bool,
    /// Wheter we should quit the application when closing the window
    pub quit_on_close: bool,
    pub surround_sound: bool,
    pub streaming_server_warning_dismissed: Option<DateTime<Utc>>,
    pub server_in_foreground: bool,
    pub send_crash_reports: bool,
    #[serde(default)]
    pub supporters_welcome_dismissed: Option<DateTime<Utc>>,
    #[serde(default)]
    pub appearance: AppearanceSettings,
    pub discord_rpc_enabled: bool,
    pub profile_lock_timeout: Option<u32>,
    #[serde(default)]
    pub profile_lock_last_activity: Option<DateTime<Utc>>,
    #[serde(default)]
    pub player_landscape_lock: bool,
    #[serde(default)]
    pub show_clock_in_player: bool,
    #[serde(default)]
    pub subtitles_hide_other_langs: bool,
    #[serde(default)]
    pub board_spotlight: BoardSpotlight,
    /// Show torrent statistics on the player while loading
    #[serde(default)]
    pub player_loading_statistics: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppearanceSettings {
    pub navigation_style: String,
    #[serde(default = "default_continue_watching_style")]
    pub continue_watching_style: String,
}

fn default_continue_watching_style() -> String {
    "standard".to_owned()
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        AppearanceSettings {
            navigation_style: "standard".to_owned(),
            continue_watching_style: default_continue_watching_style(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BoardSpotlight {
    pub enabled: bool,
    pub catalogs: Vec<ResourceRequest>,
    pub show_catalog_rows: bool,
}

impl Default for BoardSpotlight {
    fn default() -> Self {
        BoardSpotlight {
            enabled: false,
            catalogs: vec![],
            show_catalog_rows: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameRateMatchingStrategy {
    Disabled,
    FrameRateOnly,
    FrameRateAndResolution,
}

/// Ensures the streaming server URL path ends with `/`, so that request URLs
/// built with relative `Url::join` calls keep the configured path. Without it,
/// a server served under e.g. `https://host/stremio` would lose `/stremio` as
/// soon as `join("settings")` (or any other relative path) is applied.
pub(crate) fn ensure_trailing_slash(url: &mut Url) {
    if !url.path().ends_with('/') {
        url.set_path(&format!("{}/", url.path()));
    }
}

fn deserialize_streaming_server_url<'de, D>(deserializer: D) -> Result<Url, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let mut url = Url::deserialize(deserializer)?;
    ensure_trailing_slash(&mut url);
    Ok(url)
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            player_type: None,
            binge_watching: true,
            play_in_background: true,
            hardware_decoding: true,
            gpu_video_processing: false,
            video_mode: None,
            hide_spoilers: false,
            gamepad_support: false,
            frame_rate_matching_strategy: FrameRateMatchingStrategy::Disabled,
            next_video_notification_duration: 35000,
            audio_passthrough: false,
            streaming_server_url: STREAMING_SERVER_URL.to_owned(),
            interface_language: "eng".to_owned(),
            interface_scale: 100,
            interface_theme: None,
            audio_language: Some("eng".to_owned()),
            secondary_audio_language: None,
            subtitles_language: Some("eng".to_owned()),
            secondary_subtitles_language: None,
            subtitles_auto_select: true,
            subtitles_size: 100,
            subtitles_font: "Roboto".to_owned(),
            subtitles_bold: false,
            subtitles_offset: 5,
            subtitles_text_color: "#FFFFFFFF".to_owned(),
            subtitles_background_color: "#00000000".to_owned(),
            subtitles_outline_color: "#000000".to_owned(),
            subtitles_opacity: 100,
            ass_subtitles_styling: false,
            esc_exit_fullscreen: true,
            seek_time_duration: 10000,
            seek_short_time_duration: 3000,
            pause_on_minimize: false,
            quit_on_close: true,
            surround_sound: false,
            streaming_server_warning_dismissed: None,
            server_in_foreground: false,
            send_crash_reports: true,
            supporters_welcome_dismissed: None,
            appearance: AppearanceSettings::default(),
            discord_rpc_enabled: false,
            profile_lock_timeout: Some(0),
            profile_lock_last_activity: None,
            player_landscape_lock: false,
            show_clock_in_player: false,
            subtitles_hide_other_langs: false,
            board_spotlight: BoardSpotlight::default(),
            player_loading_statistics: false,
        }
    }
}
