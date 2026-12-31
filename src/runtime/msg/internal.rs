use chrono::{DateTime, Utc};
use url::Url;

use crate::{
    models::{
        common::ResourceLoadable, ctx::CtxError, link::LinkError, local_search::Searchable,
        player::SupporterSubtitlesAutoSyncContext, streaming_server::PlaybackDevice,
    },
    runtime::EnvError,
    types::{
        addon::{Descriptor, Manifest, ResourceRequest, ResourceResponse},
        api::{
            APIRequest, AuthRequest, DataExportResponse, DatastoreRequest, GeoResponse,
            GetModalResponse, GetVideoInfoRequest, GetVideoInfoResponse, ImportAccountResponse,
            LinkCodeResponse, LinkDataResponse, ProfilesAddonsResponse, PutVideoInfoRequest,
            SeekLogRequest, SkipGapsRequest, SkipGapsResponse, SuccessResponse,
            SupporterTokenResponse,
        },
        downloads::Download,
        library::{LibraryBucket, LibraryItem, LibraryItemId},
        profile::{Auth, AuthKey, Profile, Settings, User},
        rating::{RatingGetStatusResponse, RatingSendResponse},
        remote_config::RemoteConfigResponse,
        resource::{MetaItem, MetaItemId, Stream},
        streaming_server::{
            DeviceInfo, DownloadInfo, GetHTTPSResponse, NetworkInfo, SettingsResponse, Statistics,
            StatisticsRequest,
        },
        streams::StreamItemState,
        torrent::InfoHash,
    },
};

pub type CtxStorageResponse = (
    Option<Profile>,
    Option<LibraryBucket>,
    Option<LibraryBucket>,
);

#[derive(Debug)]
pub struct CtxAuthResponse {
    pub auth: Auth,
    pub addons_result: Result<Vec<Descriptor>, CtxError>,
    pub library_items_result: Result<Vec<LibraryItem>, CtxError>,
}

pub type LibraryPlanResponse = (Vec<String>, Vec<String>);

//
// Those messages are meant to be dispatched and handled only inside stremio-core crate
//
#[derive(Debug)]
pub enum Internal {
    /// Result for authenticate to API.
    CtxAuthResult(AuthRequest, Result<CtxAuthResponse, CtxError>),
    /// Result for pull addons from API.
    AddonsAPIResult {
        auth_key: AuthKey,
        /// Addon generation at the time the pull was sent.
        generation: u64,
        result: Result<Vec<Descriptor>, CtxError>,
    },
    /// Result for pull user from API.
    UserAPIResult {
        request: APIRequest,
        result: Result<User, CtxError>,
        /// In case we want to use a token directly to pull user data from the API.
        ///
        /// The field indicates whether or not we have overwritten the token from the profile
        overwritten: bool,
    },
    /// Dispatched when profile switch completes
    ProfileSwitched {
        auth: Auth,
        master_key: Option<AuthKey>,
    },
    /// Result for deleting account from API.
    DeleteAccountAPIResult(APIRequest, Result<SuccessResponse, CtxError>),
    /// Result for library sync plan with API.
    LibrarySyncPlanResult(DatastoreRequest, Result<LibraryPlanResponse, CtxError>),
    /// Result for pull library items from API.
    LibraryPullResult(DatastoreRequest, Result<Vec<LibraryItem>, CtxError>),
    /// Dispatched when the user session needs to be cleared with a flag if the session was already deleted server-side
    Logout(bool),
    /// Internal event dispatched on user action or login
    /// to install the addon if it's not present
    InstallTraktAddon,
    /// Dispatched when addons needs to be installed.
    InstallAddon {
        addon: Descriptor,
        update_all_profiles: bool,
    },
    /// Dispatched when addons needs to be uninstalled.
    UninstallAddon {
        addon: Descriptor,
        update_all_profiles: bool,
    },
    UninstallTraktAddon,
    /// Dispatched when a new stream is loaded into the Player.
    StreamLoaded {
        stream: Stream,
        stream_request: Option<ResourceRequest>,
        meta_item: ResourceLoadable<MetaItem>,
        state_saved_before_meta: bool,
    },
    /// Dispatched when stream item's state has changed
    StreamStateChanged {
        state: StreamItemState,
        stream: Stream,
        stream_request: ResourceRequest,
        meta_item: ResourceLoadable<MetaItem>,
    },
    /// Dispatched when requesting search on catalogs.
    CatalogsWithExtraSearch {
        query: String,
    },
    /// Dispatched when library item needs to be updated in the memory, storage and API.
    UpdateLibraryItem(LibraryItem),
    /// Dispatched during playback to save the progress of a library item only in the storage.
    SaveLibraryItemProgress(LibraryItem),
    /// Dispatched when some of auth, addons or settings changed.
    ProfileChanged,
    /// ProfilesManager model has changed
    ProfilesManagerChanged,
    /// Dispatched when library changes with a flag if its already persisted.
    LibraryChanged(bool),
    /// Dispatched when streams bucket changes with a flag if its already persisted.
    StreamsChanged(bool),
    /// Search history has changed.
    SearchHistoryChanged,
    /// Server URLs bucket has changed.
    StreamingServerUrlsBucketChanged,
    /// User notifications have changed
    NotificationsChanged,
    /// Content settings have changed
    ContentSettingsChanged,
    /// Stream Presets have changed
    StreamPresetsChanged,
    /// Pulling of notifications triggered either by the user (with an action) or
    /// internally in core.
    PullNotifications,
    /// Dismiss all Notifications for a given [`MetaItemId`].
    ///
    /// [`MetaItemId`]: crate::types::resource::MetaItemId
    DismissNotificationItem(LibraryItemId),
    /// Result for loading link code.
    LinkCodeResult(Result<LinkCodeResponse, LinkError>),
    /// Result for loading link data.
    LinkDataResult(String, Result<LinkDataResponse, LinkError>),
    /// Result for loading streaming server settings.
    StreamingServerSettingsResult(Url, Result<SettingsResponse, EnvError>),
    /// Result for loading streaming server base url.
    StreamingServerBaseURLResult(Url, Result<Url, EnvError>),
    // Result for loading streaming server playback devices.
    StreamingServerPlaybackDevicesResult(Url, u64, Result<Vec<PlaybackDevice>, EnvError>),
    // Result for network info.
    StreamingServerNetworkInfoResult(Url, Result<NetworkInfo, EnvError>),
    // Result for device info.
    StreamingServerDeviceInfoResult(Url, Result<DeviceInfo, EnvError>),
    /// Result for updating streaming server settings.
    StreamingServerUpdateSettingsResult(Url, u64, Result<(), EnvError>),
    /// Result for a confirmed cache directory change.
    StreamingServerUpdateCacheRootResult(Url, u64, Result<String, EnvError>),
    /// Result for creating a torrent.
    StreamingServerCreateTorrentResult(InfoHash, Result<(), EnvError>),
    /// Result for playing on device.
    StreamingServerPlayOnDeviceResult(String, Result<(), EnvError>),
    StreamingServerCastingResult(u64, Result<(), EnvError>),
    // Result for get https endpoint request
    StreamingServerGetHTTPSResult(Url, Result<GetHTTPSResponse, EnvError>),
    /// Result for streaming server statistics.
    ///
    /// Server will return None (or `null`) in response for [`Statistics`]`,
    /// when stream has been fully loaded up to 100%
    StreamingServerStatisticsResult(
        (Url, StatisticsRequest),
        Result<Option<Statistics>, EnvError>,
    ),
    /// Result for adding a download.
    StreamingServerAddDownloadResult(String, Result<DownloadInfo, EnvError>),
    /// Result for getting all downloads.
    StreamingServerGetAllDownloadsResult(Result<Vec<DownloadInfo>, EnvError>),
    /// Result for getting download by id.
    StreamingServerGetDownloadByIdResult(String, Result<DownloadInfo, EnvError>),
    /// Result for pausing download by id.
    StreamingServerPauseDownloadResult(String, Result<(), EnvError>),
    /// Result for resuming download by id.
    StreamingServerResumeDownloadResult(String, Result<(), EnvError>),
    /// Result for removing download by id.
    StreamingServerRemoveDownloadResult(String, Result<(), EnvError>),
    DownloadsListResult(Url, String, Result<Vec<Download>, EnvError>),
    DownloadsMetaItemResult(String, Result<MetaItem, EnvError>),
    DownloadsAddResult(String, Result<(), EnvError>),
    DownloadsSeasonAddResult(Result<(Vec<String>, usize), EnvError>),
    DownloadsUpdateResult(String, Result<(), EnvError>),
    DownloadsRemoveResult(String, Result<(), EnvError>),
    /// Dispatched when downloads change with a flag if the finished downloads changed.
    DownloadsChanged(bool),
    /// Result for fetching resource from addons.
    ResourceRequestResult(ResourceRequest, Box<Result<ResourceResponse, EnvError>>),
    /// Result for fetching manifest from addon.
    ManifestRequestResult(Url, Result<Manifest, EnvError>),
    /// TODO: write some obvious comment about what it is
    NotificationsRequestResult(ResourceRequest, Box<Result<ResourceResponse, EnvError>>),
    /// Result for requesting a `dataExport` of user data.
    DataExportResult(AuthKey, Result<DataExportResponse, CtxError>),
    /// Result for submitting SeekLogs request for a played stream.
    ///
    /// Applicable only to movie series and torrents.
    SeekLogsResult(SeekLogRequest, Result<SuccessResponse, CtxError>),
    /// Retrieve the skip gaps for skipping intro and outro.
    SkipGapsResult(SkipGapsRequest, Result<SkipGapsResponse, CtxError>),
    SupporterSubtitlesAutoSyncResult(
        u64,
        SupporterSubtitlesAutoSyncContext,
        Result<ResourceResponse, CtxError>,
    ),
    SupporterSubtitlesTokenResult(
        u64,
        SupporterSubtitlesAutoSyncContext,
        AuthKey,
        Result<SupporterTokenResponse, CtxError>,
    ),
    SupporterSubtitlesLocalFetchResult(u64, Result<String, CtxError>),
    /// Result for PutVideoInfo request
    PutVideoInfoResult(PutVideoInfoRequest, Result<SuccessResponse, EnvError>),
    /// Result for GetVideoInfo request
    GetVideoInfoResult(GetVideoInfoRequest, Result<GetVideoInfoResponse, EnvError>),
    /// The result of querying the data for LocalSearch
    LoadLocalSearchResult(Url, Result<Vec<Searchable>, EnvError>),
    /// Result for getModal request
    GetModalResult(APIRequest, Result<Option<GetModalResponse>, CtxError>),
    RemoteConfigResult(DateTime<Utc>, Result<RemoteConfigResponse, EnvError>),
    GeoResult(DateTime<Utc>, Result<GeoResponse, CtxError>),
    RemoteConfigEventsResult(DateTime<Utc>, u64, Result<SuccessResponse, CtxError>),
    RemoteConfigBucketChanged,
    UpdateSettings(Settings),
    /// When dismissed events changed
    DismissedEventsChanged,
    RatingGetStatusResult(MetaItemId, Result<RatingGetStatusResponse, EnvError>),
    RatingSendResult(MetaItemId, Result<RatingSendResponse, EnvError>),
    /// Result for batch profile data fetching (for manage profiles page)
    ProfilesAddonsResult(APIRequest, Result<ProfilesAddonsResponse, CtxError>),
    /// Result for profile modification (create, update, delete) from API.
    ProfileModificationResult {
        request: APIRequest,
        result: Result<User, CtxError>,
    },
    /// Result for importing another account into a profile
    ImportAccountResult(Result<ImportAccountResponse, CtxError>),
    /// The active profile received imported data and must pull it
    ActiveProfileDataImported,
    /// Internal to core, sends the watched update when needed:
    /// Mark video as watched
    /// Mark Season as watched (meta item)
    /// Mark move as watched (meta item)
    WatchedSendResult(MetaItemId, Result<RatingSendResponse, EnvError>),
    AddonEventResult(ResourceRequest, Box<Result<ResourceResponse, EnvError>>),
}
