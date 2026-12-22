use std::ops::Range;

use serde::{Deserialize, Serialize};
use url::Url;

use crate::{
    models::{
        addon_details::Selected as AddonDetailsSelected,
        board_catalogs::Selected as BoardCatalogsSelected, calendar::Selected as CalendarSelected,
        catalog_with_filters::Selected as CatalogWithFiltersSelected,
        catalogs_with_extra::Selected as CatalogsWithExtraSelected,
        installed_addons_with_filters::Selected as InstalledAddonsWithFiltersSelected,
        library_by_type::Selected as LibraryByTypeSelected,
        library_with_filters::Selected as LibraryWithFiltersSelected,
        live_tv_guide::Selected as LiveTvGuideSelected,
        meta_details::Selected as MetaDetailsSelected, player::Selected as PlayerSelected,
        profiles_manager::Selected as ProfilesManagerSelected,
    },
    types::{
        addon::{Descriptor, ResourceRequest},
        api::AuthRequest,
        content_settings::{CatalogWeights, ContentSettingsKey},
        library::LibraryItemId,
        player::{VideoInfo, VideoParams},
        profile::{AuthKey, Password, Settings as ProfileSettings, UserId},
        rating::Rating,
        resource::{MetaItemId, MetaItemPreview, Stream, Video},
        streaming_server::{
            Settings as StreamingServerSettings,
            StatisticsRequest as StreamingServerStatisticsRequest,
        },
        streams::StreamItemState,
    },
};

#[derive(Clone, Deserialize, Debug)]
#[serde(tag = "action", content = "args")]
pub enum ActionCtx {
    Authenticate(AuthRequest),
    Logout,
    DeleteAccount(Password),
    InstallAddon(Descriptor),
    /// Install addon for all profiles (master profile only)
    InstallAddonAllProfiles(Descriptor),
    InstallTraktAddon,
    LogoutTrakt,
    UpgradeAddon(Descriptor),
    UninstallAddon(Descriptor),
    /// Uninstall addon for all profiles (master profile only)
    UninstallAddonAllProfiles(Descriptor),
    UpdateSettings(ProfileSettings),
    AddToLibrary(MetaItemPreview),
    RemoveFromLibrary(String),
    RewindLibraryItem(String),
    LibraryItemMarkAsWatched {
        id: LibraryItemId,
        is_watched: bool,
    },
    /// Marks a meta item as watched, creating a temporary LibraryItem if one doesn't exist.
    /// Used for discover so we dont need to load metadetails model on each item preview focus
    MetaItemMarkAsWatched {
        meta_item: MetaItemPreview,
        is_watched: bool,
    },
    /// If boolean is set to `true` it will disable notifications for the LibraryItem.
    ToggleLibraryItemNotifications(LibraryItemId, bool),
    /// Dismiss all Notification for a given [`MetaItemId`].
    DismissNotificationItem(MetaItemId),
    /// Update catalog content position for active account
    UpdateContentPosition {
        key: ContentSettingsKey,
        position: usize,
    },
    /// Update catalog content visibility for active account
    UpdateContentVisibility {
        key: ContentSettingsKey,
        state: bool,
    },
    /// Update catalog content title for active account
    UpdateContentTitle {
        key: ContentSettingsKey,
        title: Option<String>,
    },
    ClearSearchHistory,
    PushUserToAPI,
    /// # Examples
    ///
    /// ```
    /// use stremio_core::runtime::msg::ActionCtx;
    ///
    /// let pull_user_with_token = serde_json::from_value::<ActionCtx>(serde_json::json!({
    ///     "action": "PullUserFromAPI",
    ///     "args": {
    ///         "token": "exampleToken1234",
    ///     },
    /// })).expect("Should be a valid action");
    ///
    /// let pull_user_with_profile_auth = serde_json::from_value::<ActionCtx>(serde_json::json!({
    ///     "action": "PullUserFromAPI",
    ///     "args": {},
    /// })).expect("Should be a valid action");
    /// ```
    PullUserFromAPI {
        /// Optional auth token of the user to be fetched
        ///
        /// if `None` is provided, the `ctx.profile.auth`
        /// will be used to pull the user (if one exists)
        #[serde(default)]
        token: Option<AuthKey>,
    },
    PushAddonsToAPI,
    PullAddonsFromAPI,
    SyncLibraryWithAPI,
    /// Pull notifications for all [`LibraryItem`]s that we should pull notifications for.
    ///
    /// **Warning:** The action will **always** trigger requests to the addons.
    ///
    /// See `LibraryItem::should_pull_notifications()`
    ///
    /// [`LibraryItem`]: crate::types::library::LibraryItem
    PullNotifications,
    /// Push content settings to API
    PushContentSettingsToAPI,
    /// Make request to api to get the events modal
    GetEvents,
    /// Dismiss an event by id, either a Modal or Notification
    DismissEvent(String),
    /// Add a server URL to the list of available streaming servers
    AddServerUrl(Url),
    /// Delete a server URL from the list of available streaming servers
    DeleteServerUrl(Url),
    /// Create a new stream preset
    CreateStreamPreset(String, Vec<String>, Vec<String>),
    /// Delete a stream preset
    DeleteStreamPreset(String),
    /// Select a stream preset
    SelectStreamPreset(String),
    /// Switch to a profile or master account
    /// If profile_id is provided, authenticate and switch to that profile
    /// If profile_id is None, switch back to master account
    SwitchProfile {
        profile_id: Option<UserId>,
        pin: Option<String>,
    },
    RemoteConfig(ActionRemoteConfig),
    /// Downloads kept by the streaming server, see `ctx.downloads`.
    Downloads(ActionDownloads),
}

#[derive(Clone, Deserialize, Debug)]
#[serde(tag = "action", content = "args")]
pub enum ActionDownloads {
    /// Reload the download list from the streaming server.
    Refresh,
    /// Download a stream with its meta, artwork and subtitles (Supporters only).
    #[serde(rename_all = "camelCase")]
    Add {
        stream: Stream,
        stream_request: ResourceRequest,
        meta_request: ResourceRequest,
    },
    /// Download the missing episodes of the picked episode's season (Supporters only).
    #[serde(rename_all = "camelCase")]
    AddSeason {
        stream: Stream,
        stream_request: ResourceRequest,
        meta_request: ResourceRequest,
    },
    /// Pause a download by its id.
    Pause(String),
    /// Resume a download by its id.
    Resume(String),
    /// Remove a download and its files by its id.
    Remove(String),
}

#[derive(Clone, Deserialize, Debug)]
#[serde(tag = "action", content = "args")]
pub enum ActionRemoteConfig {
    Pull,
    NotificationShown(String),
    NotificationAction { id: String, button: String },
    DismissNotification(String),
    ExperimentExposed(String),
    ExperimentEvent { id: String, event: String },
}

#[derive(Clone, Deserialize, Debug)]
#[serde(tag = "action", content = "args")]
pub enum ActionCatalogWithFilters {
    LoadNextPage,
}

#[derive(Clone, Deserialize, Debug)]
#[serde(tag = "action", content = "args")]
pub enum ActionCatalogsWithExtra {
    LoadRange(Range<usize>),
    LoadNextPage(usize),
}

#[derive(Clone, Deserialize, Debug)]
#[serde(tag = "action", content = "args")]
pub enum ActionLibraryByType {
    LoadNextPage(usize),
}

#[derive(Clone, Deserialize, Debug)]
#[serde(tag = "action", content = "args")]
pub enum ActionLiveTvGuide {
    LoadNextPage,
    /// Retry failed pages without discarding channels that already loaded.
    Retry,
    RefreshLive,
}

#[derive(Clone, Deserialize, Debug)]
#[serde(tag = "action", content = "args")]
pub enum ActionLiveTvContinueWatching {
    RefreshLive,
}

#[derive(Clone, Deserialize, Debug)]
#[serde(tag = "action", content = "args")]
pub enum ActionLibraryWithFilters {
    LoadNextPage,
}

#[derive(Clone, Deserialize, Debug)]
#[serde(tag = "action", content = "args")]
pub enum ActionMetaDetails {
    /// Reports activity on a live channel page so Core can refresh expired schedules.
    RefreshLive,
    /// Marks the [`LibraryItem`] as watched.
    ///
    /// Applicable when you have single-video (e.g. a movie) and multi-video (e.g. a movie series) item.
    ///
    /// [`LibraryItem`]: crate::types::library::LibraryItem
    MarkAsWatched(bool),
    /// Marks the given [`Video`] of the [`LibraryItem`] as watched.
    ///
    /// Applicable only when you have a multi-video (e.g. movie series) item.
    ///
    /// [`LibraryItem`]: crate::types::library::LibraryItem
    MarkVideoAsWatched(Video, bool),
    /// Mark all videos from given season as watched
    MarkSeasonAsWatched(u32, bool),
    /// Updates the selected video's progress from an external player callback.
    ///
    /// `time` is in milliseconds.
    #[serde(rename_all = "camelCase")]
    ExternalPlayerProgressChanged { time: u64 },
    /// Records the given [`Stream`] as the last used one after opening it in an external player.
    ExternalPlayerStreamOpened(Stream),
    /// Rate the current meta item
    Rate(Option<Rating>),
}

#[derive(Clone, Deserialize, Debug)]
#[serde(untagged)]
pub enum CreateTorrentArgs {
    File(Vec<u8>),
    Magnet(Url),
}

#[derive(Clone, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PlayOnDeviceArgs {
    pub device: String,
    pub source: String,
    pub time: Option<u64>,
    pub subtitles: Option<CastingSubtitles>,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct CastingSubtitles {
    pub subtitles_src: Option<Url>,
    #[serde(default)]
    pub subtitles_delay: i64,
}

#[derive(Clone, Deserialize, Debug)]
#[serde(untagged)]
pub enum AddDownloadArgs {
    Url(String),
    Detailed {
        url: String,
        #[serde(default, alias = "playerUrl")]
        player_url: Option<String>,
    },
}

impl AddDownloadArgs {
    pub fn url(&self) -> &str {
        match self {
            AddDownloadArgs::Url(url) => url,
            AddDownloadArgs::Detailed { url, .. } => url,
        }
    }

    pub fn player_url(&self) -> Option<&str> {
        match self {
            AddDownloadArgs::Url(_) => None,
            AddDownloadArgs::Detailed { player_url, .. } => player_url.as_deref(),
        }
    }
}

#[derive(Clone, Deserialize, Debug)]
#[serde(tag = "action", content = "args")]
pub enum ActionStreamingServer {
    Reload,
    SetIpcKey(String),
    RefreshPlaybackDevices,
    UpdateSettings(StreamingServerSettings),
    #[serde(rename_all = "camelCase")]
    UpdateCacheRoot {
        transport_url: Url,
        cache_root: String,
    },
    CreateTorrent(CreateTorrentArgs),
    GetStatistics(StreamingServerStatisticsRequest),
    PlayOnDevice(PlayOnDeviceArgs),
    GetDownloads,
    GetDownloadById(String),
    AddDownload(AddDownloadArgs),
    PauseDownload(String),
    ResumeDownload(String),
    RemoveDownload(String),
    OpenDownload(String),
    CastToDevice(PlayOnDeviceArgs),
    SetCastingSubtitles {
        id: u64,
        subtitles: CastingSubtitles,
    },
    StopCasting,
}

#[derive(Clone, Deserialize, Debug)]
#[serde(tag = "action", content = "args")]
pub enum ActionLink {
    ReadData,
}

#[derive(Clone, Default, PartialEq, Eq, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SupporterSubtitlesAutoSyncArgs {
    pub subtitles_language: Option<String>,
    #[serde(default)]
    pub subtitles_disabled: bool,
    pub addon_transport_url: Option<Url>,
    pub subtitle_id: Option<String>,
    pub subtitle_url: Option<Url>,
    pub subtitle_cues: Option<Vec<(u64, u64)>>,
    pub subtitle_body: Option<String>,
}

#[derive(Clone, Deserialize, Debug)]
#[serde(tag = "action", content = "args")]
pub enum ActionPlayer {
    /// Re-evaluate live programme metadata after activation or clock changes.
    RefreshLive,
    #[serde(rename_all = "camelCase")]
    VideoParamsChanged {
        video_params: Option<VideoParams>,
    },
    SupporterSubtitlesAutoSync(Option<SupporterSubtitlesAutoSyncArgs>),
    StreamStateChanged {
        state: StreamItemState,
    },
    /// Seek performed by the user when using the seekbar or
    /// the shortcuts for seeking.
    ///
    /// When transitioning from Seek to TimeChanged and vice-versa
    /// we need to make sure to update the other accordingly
    /// if we have any type of throttling of these events,
    /// otherwise we will get wrong `LibraryItem.state.time_offset`!
    Seek {
        time: u64,
        duration: u64,
        device: String,
    },
    /// A normal playback by the video player
    ///
    /// The time from one TimeChanged action to another can only grow (move forward)
    /// and should never go backwards, except when a [`ActionPlayer::Seek`] happen
    /// and moves the time backwards.
    TimeChanged {
        time: u64,
        duration: u64,
        device: String,
    },
    PausedChanged {
        paused: bool,
    },
    /// User has clicked on the next video button.
    ///
    /// Used by both premium and basic users.
    /// Collects data only from basic non-guests users
    NextVideo,
    /// Video player has ended.
    ///
    /// 2 scenarios are possible:
    /// - We've watched a movie to the last second
    /// - We've watched a movie series to the last second
    Ended,
    /// Playback error, keeps the progress on unload until playback resumes.
    PlaybackFailed,
    /// Marks the given [`Video`] of the [`LibraryItem`] as watched.
    ///
    /// Applicable only when you have a multi-video (e.g. movie series) item.
    ///
    /// [`LibraryItem`]: crate::types::library::LibraryItem
    MarkVideoAsWatched(Video, bool),
    /// Mark all videos from given season as watched
    MarkSeasonAsWatched(u32, bool),
    PutVideoInfo {
        #[serde(flatten)]
        params: Option<VideoParams>,
        #[serde(flatten)]
        info: VideoInfo,
    },
    GetVideoInfo {
        #[serde(flatten)]
        params: Option<VideoParams>,
    },
}

#[derive(Clone, Deserialize, Debug)]
#[serde(tag = "model", content = "args")]
/// Action to load a specific Model.
pub enum ActionLoad {
    AddonDetails(AddonDetailsSelected),
    BoardCatalogs(BoardCatalogsSelected),
    CatalogWithFilters(Option<CatalogWithFiltersSelected>),
    /// Guide-aware clients delegate EPG content to LiveTvGuide while retaining filters.
    CatalogWithFiltersSelection(Option<CatalogWithFiltersSelected>),
    CatalogsWithExtra(CatalogsWithExtraSelected),
    DataExport,
    InstalledAddonsWithFilters(InstalledAddonsWithFiltersSelected),
    LibraryWithFilters(LibraryWithFiltersSelected),
    LibraryByType(LibraryByTypeSelected),
    /// Loads the Calendar Model
    Calendar(Option<CalendarSelected>),
    /// Loads the LiveTvGuide Model
    LiveTvGuide(Option<LiveTvGuideSelected>),
    /// Loads the LiveTvContinueWatching Model
    LiveTvContinueWatching,
    /// Loads the data required for Local search
    LocalSearch,
    MetaDetails(MetaDetailsSelected),
    Player(Box<PlayerSelected>),
    Link,
    /// Loads the ProfilesManager Model for manage profiles page
    ProfilesManager(Option<ProfilesManagerSelected>),
}

#[derive(Clone, Deserialize, Debug)]
#[serde(tag = "action", content = "args")]
pub enum ActionSearch {
    /// Request for Search queries
    #[serde(rename_all = "camelCase")]
    Search {
        search_query: String,
        max_results: usize,
    },
}

#[derive(Clone, Deserialize, Debug)]
#[serde(tag = "type")]
pub enum ImportAccountTarget {
    Existing {
        profile_id: UserId,
    },
    New {
        name: Option<String>,
        pin: Option<String>,
        avatar: Option<i32>,
        gravatar_hash: Option<String>,
        can_manage_addons: Option<bool>,
    },
}

#[derive(Clone, Deserialize, Debug)]
#[serde(tag = "action", content = "args")]
pub enum ActionProfilesManager {
    /// Select a profile to view/edit
    ProfileSelected { profile_id: Option<UserId> },

    /// Create a new profile
    CreateProfile {
        name: Option<String>,
        clone_addons: bool,
        pin: Option<String>,
        can_manage_addons: Option<bool>,
        avatar: Option<i32>,
        gravatar_hash: Option<String>,
    },

    /// Update an existing profile
    UpdateProfile {
        profile_id: UserId,
        name: Option<String>,
        pin: Option<String>,
        can_manage_addons: Option<bool>,
        avatar: Option<i32>,
        gravatar_hash: Option<String>,
    },

    /// Delete a profile
    DeleteProfile { profile_id: UserId },

    /// Import another account into a profile (master only)
    ImportAccount {
        source: AuthRequest,
        target: ImportAccountTarget,
    },

    /// Install addon for a specific profile (master only)
    InstallAddonForProfile {
        profile_id: UserId,
        addon: Descriptor,
    },

    /// Uninstall addon from a specific profile (master only)
    UninstallAddonForProfile {
        profile_id: UserId,
        addon: Descriptor,
    },

    /// Update content settings (catalog weights) for a specific profile (master only)
    UpdateContentSettingsForProfile {
        profile_id: UserId,
        catalog_weights: CatalogWeights,
    },

    /// Update catalog content position for a specific profile
    UpdateContentPositionForProfile {
        profile_id: UserId,
        key: ContentSettingsKey,
        position: usize,
    },

    /// Update catalog content visibility for a specific profile
    UpdateContentVisibilityForProfile {
        profile_id: UserId,
        key: ContentSettingsKey,
        state: bool,
    },

    /// Update catalog content title for a specific profile
    UpdateContentTitleForProfile {
        profile_id: UserId,
        key: ContentSettingsKey,
        title: Option<String>,
    },
}

/// Action messages
///
/// Those messages are meant to be dispatched only by the users of the
/// `stremio-core` crate and handled by the `stremio-core` crate.
#[derive(Clone, Deserialize, Debug)]
#[serde(tag = "action", content = "args")]
pub enum Action {
    Ctx(ActionCtx),
    Link(ActionLink),
    CatalogWithFilters(ActionCatalogWithFilters),
    CatalogsWithExtra(ActionCatalogsWithExtra),
    LibraryByType(ActionLibraryByType),
    LibraryWithFilters(ActionLibraryWithFilters),
    LiveTvGuide(ActionLiveTvGuide),
    LiveTvContinueWatching(ActionLiveTvContinueWatching),
    MetaDetails(ActionMetaDetails),
    StreamingServer(ActionStreamingServer),
    Player(ActionPlayer),
    Load(ActionLoad),
    Search(ActionSearch),
    ProfilesManager(ActionProfilesManager),
    Unload,
}
