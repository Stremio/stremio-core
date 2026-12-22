use enclose::enclose;
use futures::{FutureExt, TryFutureExt};
use http::request::Request;
use magnet_url::{Magnet, MagnetError};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use url::Url;

use crate::constants::META_RESOURCE_NAME;
use crate::models::common::{eq_update, Loadable};
use crate::models::ctx::{Ctx, CtxError};
use crate::runtime::msg::{
    Action, ActionStreamingServer, CreateTorrentArgs, Event, Internal, Msg, PlayOnDeviceArgs,
};
use crate::runtime::{
    ConditionalSend, Effect, EffectFuture, Effects, Env, EnvError, EnvFutureExt, UpdateWithCtx,
};
use crate::types::addon::ResourcePath;
use crate::types::api::SuccessResponse;
use crate::types::empty_string_as_null;
use crate::types::profile::{AuthKey, Profile};
use crate::types::streaming_server::{
    join_path, join_path_with_query, CreateMagnetRequest, CreateTorrentBlobRequest, DeviceInfo,
    DownloadInfo, GetHTTPSResponse, NetworkInfo, Settings, SettingsOption, SettingsResponse,
    Statistics, StatisticsRequest, TorrentStatisticsRequest,
};
use crate::types::torrent::InfoHash;

mod casting;
pub use casting::{CastingSession, CastingStatus};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackDevice {
    pub id: String,
    pub name: String,
    /// E.g. `external`
    pub r#type: String,
}

#[derive(Clone, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Selected {
    pub transport_url: Url,
    pub statistics: Option<StatisticsRequest>,
}

#[derive(Clone, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct StreamingServer {
    pub selected: Selected,
    pub settings: Loadable<Settings, EnvError>,
    pub settings_options: Vec<SettingsOption>,
    pub ipc_key: Option<String>,
    #[serde(skip)]
    settings_update_generation: u64,
    pub cache_root_update: Option<Loadable<String, EnvError>>,
    #[serde(skip)]
    pub cache_root_update_generation: u64,
    pub base_url: Option<Url>,
    pub remote_url: Option<Url>,
    pub playback_devices: Loadable<Vec<PlaybackDevice>, EnvError>,
    #[serde(skip)]
    pub playback_devices_generation: u64,
    pub casting: Option<CastingSession>,
    #[serde(skip)]
    casting_requests: std::collections::VecDeque<casting::CastingRequest>,
    #[serde(skip)]
    casting_generation: u64,
    pub network_info: Loadable<NetworkInfo, EnvError>,
    pub device_info: Loadable<DeviceInfo, EnvError>,
    pub torrent: Option<(InfoHash, Loadable<ResourcePath, EnvError>)>,
    /// [`Loadable::Loading`] is used on the first fetch for each statistics selection.
    pub statistics: Option<Loadable<Statistics, EnvError>>,
    pub downloads: Option<Loadable<Vec<DownloadInfo>, EnvError>>,
}

impl StreamingServer {
    pub fn new<E: Env + 'static>(profile: &Profile) -> (Self, Effects) {
        let effects = Effects::many(vec![
            get_settings::<E>(&profile.settings.streaming_server_url),
            get_playback_devices::<E>(&profile.settings.streaming_server_url, 0),
            get_network_info::<E>(&profile.settings.streaming_server_url),
            get_device_info::<E>(&profile.settings.streaming_server_url),
        ]);
        (
            Self {
                selected: Selected {
                    transport_url: profile.settings.streaming_server_url.to_owned(),
                    statistics: None,
                },
                ipc_key: None,
                settings: Loadable::Loading,
                settings_options: vec![],
                settings_update_generation: 0,
                cache_root_update: None,
                cache_root_update_generation: 0,
                base_url: None,
                remote_url: None,
                playback_devices: Loadable::Loading,
                playback_devices_generation: 0,
                casting: None,
                casting_requests: Default::default(),
                casting_generation: 0,
                network_info: Loadable::Loading,
                device_info: Loadable::Loading,
                torrent: None,
                statistics: None,
                downloads: None,
            },
            effects.unchanged(),
        )
    }
}

impl<E: Env + 'static> UpdateWithCtx<E> for StreamingServer {
    fn update(&mut self, msg: &Msg, ctx: &Ctx) -> Effects {
        match msg {
            Msg::Action(Action::StreamingServer(ActionStreamingServer::Reload)) => {
                self.settings_update_generation += 1;
                self.cache_root_update_generation += 1;
                self.cache_root_update = None;
                let settings_effects = eq_update(&mut self.settings, Loadable::Loading);
                let network_info_effects = eq_update(&mut self.network_info, Loadable::Loading);
                let device_info_effects = eq_update(&mut self.device_info, Loadable::Loading);
                let settings_options_effects = eq_update(&mut self.settings_options, vec![]);
                let base_url_effects = eq_update(&mut self.base_url, None);
                let remote_url_effects = eq_update(&mut self.remote_url, None);
                self.playback_devices_generation += 1;
                let mut effects_vec = vec![
                    get_settings::<E>(&self.selected.transport_url),
                    get_playback_devices::<E>(
                        &self.selected.transport_url,
                        self.playback_devices_generation,
                    ),
                    get_network_info::<E>(&self.selected.transport_url),
                    get_device_info::<E>(&self.selected.transport_url),
                ];
                if let Some(ref key) = self.ipc_key {
                    effects_vec.push(get_all_downloads::<E>(&self.selected.transport_url, key));
                }
                Effects::many(effects_vec)
                    .unchanged()
                    .join(settings_effects)
                    .join(settings_options_effects)
                    .join(network_info_effects)
                    .join(device_info_effects)
                    .join(base_url_effects)
                    .join(remote_url_effects)
            }
            Msg::Action(Action::StreamingServer(ActionStreamingServer::SetIpcKey(key))) => {
                let key_effects = eq_update(&mut self.ipc_key, Some(key.clone()));
                Effects::one(get_all_downloads::<E>(&self.selected.transport_url, key))
                    .join(key_effects)
            }
            Msg::Action(Action::StreamingServer(ActionStreamingServer::RefreshPlaybackDevices)) => {
                self.playback_devices_generation += 1;
                Effects::one(get_playback_devices::<E>(
                    &self.selected.transport_url,
                    self.playback_devices_generation,
                ))
                .unchanged()
            }
            Msg::Action(Action::StreamingServer(ActionStreamingServer::UpdateSettings(
                settings,
            ))) if self.settings.is_ready()
                && !matches!(self.cache_root_update, Some(Loadable::Loading)) =>
            {
                let cache_root_changed =
                    self.settings.ready().unwrap().cache_root != settings.cache_root;
                let settings_effects =
                    eq_update(&mut self.settings, Loadable::Ready(settings.to_owned()));
                let remote_url_effects =
                    update_remote_url::<E>(&mut self.remote_url, &self.selected, settings, ctx);
                self.settings_update_generation += 1;
                Effects::one(set_settings::<E>(
                    &self.selected.transport_url,
                    settings,
                    cache_root_changed,
                    self.settings_update_generation,
                ))
                .unchanged()
                .join(settings_effects)
                .join(remote_url_effects)
            }
            Msg::Action(Action::StreamingServer(ActionStreamingServer::UpdateCacheRoot {
                transport_url,
                cache_root,
            })) if self.selected.transport_url == *transport_url
                && self.settings.is_ready()
                && !matches!(self.cache_root_update, Some(Loadable::Loading)) =>
            {
                self.cache_root_update_generation += 1;
                self.cache_root_update = Some(Loadable::Loading);
                Effects::one(set_cache_root::<E>(
                    &self.selected.transport_url,
                    cache_root,
                    self.cache_root_update_generation,
                ))
            }
            Msg::Action(Action::StreamingServer(ActionStreamingServer::CreateTorrent(
                CreateTorrentArgs::Magnet(magnet),
            ))) => match parse_magnet(magnet) {
                Ok((info_hash, announce)) => {
                    let torrent_effects =
                        eq_update(&mut self.torrent, Some((info_hash, Loadable::Loading)));
                    Effects::many(vec![
                        create_magnet::<E>(&self.selected.transport_url, info_hash, &announce),
                        Effect::Msg(Box::new(Msg::Event(Event::MagnetParsed {
                            magnet: magnet.to_owned(),
                        }))),
                    ])
                    .unchanged()
                    .join(torrent_effects)
                }
                Err(_) => {
                    let torrent_effects = eq_update(&mut self.torrent, None);
                    Effects::msg(Msg::Event(Event::Error {
                        error: CtxError::Env(EnvError::Other(
                            "Failed to parse magnet url".to_owned(),
                        )),
                        source: Box::new(Event::MagnetParsed {
                            magnet: magnet.to_owned(),
                        }),
                    }))
                    .unchanged()
                    .join(torrent_effects)
                }
            },
            Msg::Action(Action::StreamingServer(ActionStreamingServer::CreateTorrent(
                CreateTorrentArgs::File(torrent),
            ))) => match parse_torrent(torrent) {
                Ok((info_hash, _)) => {
                    let torrent_effects = eq_update(
                        &mut self.torrent,
                        Some((info_hash.to_owned(), Loadable::Loading)),
                    );
                    Effects::many(vec![
                        create_torrent_request::<E>(
                            &self.selected.transport_url,
                            info_hash,
                            torrent,
                        ),
                        Effect::Msg(Box::new(Msg::Event(Event::TorrentParsed {
                            torrent: torrent.to_owned(),
                        }))),
                    ])
                    .unchanged()
                    .join(torrent_effects)
                }
                Err(error) => {
                    let torrent_effects = eq_update(&mut self.torrent, None);
                    Effects::msg(Msg::Event(Event::Error {
                        error: CtxError::Env(EnvError::Other(format!(
                            "Failed to parse stream from file: {error}"
                        ))),
                        source: Box::new(Event::TorrentParsed {
                            torrent: torrent.to_owned(),
                        }),
                    }))
                    .unchanged()
                    .join(torrent_effects)
                }
            },
            Msg::Action(Action::StreamingServer(ActionStreamingServer::GetStatistics(request))) => {
                let selected_effects =
                    eq_update(&mut self.selected.statistics, Some(request.to_owned()));
                let statistics_effects = match (&self.statistics, selected_effects.has_changed) {
                    (None, _) | (_, true) => {
                        eq_update(&mut self.statistics, Some(Loadable::Loading))
                    }
                    _ => Effects::none().unchanged(),
                };
                Effects::one(get_torrent_statistics::<E>(
                    &self.selected.transport_url,
                    request,
                ))
                .unchanged()
                .join(selected_effects)
                .join(statistics_effects)
            }
            Msg::Action(Action::StreamingServer(ActionStreamingServer::PlayOnDevice(args))) => {
                match Url::parse(&args.source).is_ok() {
                    true => match &mut self.playback_devices {
                        Loadable::Ready(playback_devices) => {
                            let device_exists = playback_devices
                                .iter()
                                .any(|device| device.id == args.device);
                            match device_exists {
                                true => Effects::one(play_on_device::<E>(
                                    &self.selected.transport_url,
                                    args,
                                ))
                                .unchanged(),
                                _ => Effects::none().unchanged(),
                            }
                        }
                        _ => Effects::none().unchanged(),
                    },
                    _ => Effects::none().unchanged(),
                }
            }
            Msg::Action(Action::StreamingServer(ActionStreamingServer::AddDownload(args)))
                if ctx.profile.has_feature::<E>(|features| features.downloads)
                    && self.ipc_key.is_some() =>
            {
                let key = self.ipc_key.as_ref().unwrap();
                Effects::one(add_download::<E>(
                    &self.selected.transport_url,
                    args.url(),
                    args.player_url(),
                    key,
                ))
            }
            Msg::Action(Action::StreamingServer(ActionStreamingServer::GetDownloads))
                if ctx.profile.has_feature::<E>(|features| features.downloads)
                    && self.ipc_key.is_some() =>
            {
                let key = self.ipc_key.as_ref().unwrap();
                Effects::one(get_all_downloads::<E>(&self.selected.transport_url, key))
            }
            Msg::Action(Action::StreamingServer(ActionStreamingServer::GetDownloadById(id)))
                if ctx.profile.has_feature::<E>(|features| features.downloads)
                    && self.ipc_key.is_some() =>
            {
                let key = self.ipc_key.as_ref().unwrap();
                Effects::one(get_download_by_id::<E>(
                    &self.selected.transport_url,
                    id,
                    key,
                ))
            }
            Msg::Action(Action::StreamingServer(ActionStreamingServer::PauseDownload(id)))
                if ctx.profile.has_feature::<E>(|features| features.downloads)
                    && self.ipc_key.is_some() =>
            {
                let key = self.ipc_key.as_ref().unwrap();
                Effects::one(pause_download::<E>(&self.selected.transport_url, id, key))
            }
            Msg::Action(Action::StreamingServer(ActionStreamingServer::ResumeDownload(id)))
                if ctx.profile.has_feature::<E>(|features| features.downloads)
                    && self.ipc_key.is_some() =>
            {
                let key = self.ipc_key.as_ref().unwrap();
                Effects::one(resume_download::<E>(&self.selected.transport_url, id, key))
            }
            Msg::Action(Action::StreamingServer(ActionStreamingServer::RemoveDownload(id)))
                if ctx.profile.has_feature::<E>(|features| features.downloads)
                    && self.ipc_key.is_some() =>
            {
                let key = self.ipc_key.as_ref().unwrap();
                Effects::one(remove_download::<E>(&self.selected.transport_url, id, key))
            }
            Msg::Internal(Internal::StreamingServerAddDownloadResult(download_url, result)) => {
                match result {
                    Ok(_) => {
                        if let Some(ref key) = self.ipc_key {
                            let downloads_effect =
                                get_all_downloads::<E>(&self.selected.transport_url, key);
                            let download_added_event = Msg::Event(Event::DownloadAdded {
                                download_url: download_url.clone(),
                            });
                            Effects::one(downloads_effect).join(Effects::msg(download_added_event))
                        } else {
                            Effects::msg(Msg::Event(Event::DownloadAdded {
                                download_url: download_url.clone(),
                            }))
                        }
                    }
                    Err(error) => {
                        let downloads_effects =
                            eq_update(&mut self.downloads, Some(Loadable::Err(error.clone())));
                        Effects::msg(Msg::Event(Event::Error {
                            error: CtxError::Env(EnvError::Other(format!(
                                "Failed to add download: {error}",
                            ))),
                            source: Box::new(Event::DownloadAdded {
                                download_url: download_url.to_owned(),
                            }),
                        }))
                        .unchanged()
                        .join(downloads_effects)
                    }
                }
            }
            Msg::Internal(Internal::StreamingServerGetAllDownloadsResult(result)) => match result {
                Ok(downloads) => eq_update(
                    &mut self.downloads,
                    Some(Loadable::Ready(downloads.clone())),
                ),
                Err(error) => eq_update(&mut self.downloads, Some(Loadable::Err(error.clone()))),
            },
            Msg::Internal(Internal::StreamingServerGetDownloadByIdResult(id, result)) => {
                match result {
                    Ok(download_info) => {
                        if let Some(Loadable::Ready(downloads)) = &mut self.downloads {
                            if let Some(existing_download) =
                                downloads.iter_mut().find(|d| d.id == *id)
                            {
                                *existing_download = download_info.clone();
                            }
                        }
                        Effects::none()
                    }
                    Err(_error) => Effects::none(),
                }
            }
            Msg::Internal(Internal::StreamingServerPauseDownloadResult(id, result))
            | Msg::Internal(Internal::StreamingServerResumeDownloadResult(id, result)) => {
                match result {
                    Ok(_) => {
                        if let Some(ref key) = self.ipc_key {
                            Effects::one(get_download_by_id::<E>(
                                &self.selected.transport_url,
                                id,
                                key,
                            ))
                        } else {
                            Effects::none()
                        }
                    }
                    Err(_error) => Effects::none(),
                }
            }
            Msg::Internal(Internal::StreamingServerRemoveDownloadResult(_, result)) => match result
            {
                Ok(_) => {
                    if let Some(ref key) = self.ipc_key {
                        Effects::one(get_all_downloads::<E>(&self.selected.transport_url, key))
                    } else {
                        Effects::none()
                    }
                }
                Err(_error) => Effects::none(),
            },
            Msg::Action(Action::StreamingServer(ActionStreamingServer::CastToDevice(args))) => {
                self.start_casting::<E>(args)
            }
            Msg::Action(Action::StreamingServer(ActionStreamingServer::SetCastingSubtitles {
                id,
                subtitles,
            })) => self.set_casting_subtitles::<E>(*id, subtitles),
            Msg::Action(Action::StreamingServer(ActionStreamingServer::StopCasting)) => {
                self.stop_casting::<E>()
            }
            Msg::Internal(Internal::StreamingServerCastingResult(id, result)) => {
                self.casting_result::<E>(*id, result)
            }
            Msg::Internal(Internal::ProfileChanged)
                if self.selected.transport_url != ctx.profile.settings.streaming_server_url =>
            {
                self.selected = Selected {
                    transport_url: ctx.profile.settings.streaming_server_url.to_owned(),
                    statistics: None,
                };
                self.settings = Loadable::Loading;
                self.settings_options = vec![];
                self.settings_update_generation += 1;
                self.cache_root_update_generation += 1;
                self.cache_root_update = None;
                self.network_info = Loadable::Loading;
                self.device_info = Loadable::Loading;
                self.base_url = None;
                self.remote_url = None;
                self.torrent = None;
                self.statistics = None;
                self.downloads = None;
                self.playback_devices_generation += 1;
                let mut effects_vec = vec![
                    get_settings::<E>(&self.selected.transport_url),
                    get_playback_devices::<E>(
                        &self.selected.transport_url,
                        self.playback_devices_generation,
                    ),
                    get_network_info::<E>(&self.selected.transport_url),
                    get_device_info::<E>(&self.selected.transport_url),
                ];
                if let Some(ref key) = self.ipc_key {
                    effects_vec.push(get_all_downloads::<E>(&self.selected.transport_url, key));
                }
                Effects::many(effects_vec)
            }
            Msg::Internal(Internal::StreamingServerSettingsResult(url, result))
                if self.selected.transport_url == *url && self.settings.is_loading() =>
            {
                match result {
                    Ok(settings) => {
                        let settings_effects = eq_update(
                            &mut self.settings,
                            Loadable::Ready(settings.values.to_owned()),
                        );
                        let settings_options_effects =
                            eq_update(&mut self.settings_options, settings.options.to_owned());
                        let base_url_effects =
                            eq_update(&mut self.base_url, Some(settings.base_url.to_owned()));
                        let remote_url_effects = update_remote_url::<E>(
                            &mut self.remote_url,
                            &self.selected,
                            &settings.values,
                            ctx,
                        );
                        settings_effects
                            .join(settings_options_effects)
                            .join(base_url_effects)
                            .join(remote_url_effects)
                    }
                    Err(error) => {
                        let base_url_effects = eq_update(&mut self.base_url, None);
                        let remote_url_effects = eq_update(&mut self.remote_url, None);
                        let settings_options_effects =
                            eq_update(&mut self.settings_options, vec![]);
                        let playback_devices_effects =
                            eq_update(&mut self.playback_devices, Loadable::Err(error.to_owned()));
                        let network_info_effects =
                            eq_update(&mut self.network_info, Loadable::Err(error.to_owned()));
                        let device_info_effects =
                            eq_update(&mut self.device_info, Loadable::Err(error.to_owned()));
                        let settings_effects =
                            eq_update(&mut self.settings, Loadable::Err(error.to_owned()));
                        let torrent_effects = eq_update(&mut self.torrent, None);
                        base_url_effects
                            .join(remote_url_effects)
                            .join(settings_options_effects)
                            .join(playback_devices_effects)
                            .join(network_info_effects)
                            .join(device_info_effects)
                            .join(settings_effects)
                            .join(torrent_effects)
                    }
                }
            }
            Msg::Internal(Internal::StreamingServerPlaybackDevicesResult(
                url,
                generation,
                result,
            )) if self.selected.transport_url == *url
                && self.playback_devices_generation == *generation =>
            {
                match result {
                    Ok(playback_devices) => eq_update(
                        &mut self.playback_devices,
                        Loadable::Ready(playback_devices.to_owned()),
                    ),
                    Err(error) if self.playback_devices.is_loading() => {
                        eq_update(&mut self.playback_devices, Loadable::Err(error.to_owned()))
                    }
                    Err(_) => Effects::none().unchanged(),
                }
            }
            Msg::Internal(Internal::StreamingServerNetworkInfoResult(url, result))
                if self.selected.transport_url == *url && self.network_info.is_loading() =>
            {
                match result {
                    Ok(network_info) => eq_update(
                        &mut self.network_info,
                        Loadable::Ready(network_info.to_owned()),
                    ),
                    Err(error) => {
                        eq_update(&mut self.network_info, Loadable::Err(error.to_owned()))
                    }
                }
            }
            Msg::Internal(Internal::StreamingServerDeviceInfoResult(url, result))
                if self.selected.transport_url == *url && self.device_info.is_loading() =>
            {
                match result {
                    Ok(device_info) => eq_update(
                        &mut self.device_info,
                        Loadable::Ready(device_info.to_owned()),
                    ),
                    Err(error) => eq_update(&mut self.device_info, Loadable::Err(error.to_owned())),
                }
            }
            Msg::Internal(Internal::StreamingServerUpdateCacheRootResult(
                url,
                generation,
                result,
            )) if self.selected.transport_url == *url
                && self.cache_root_update_generation == *generation =>
            {
                match result {
                    Ok(root) => {
                        if let Loadable::Ready(settings) = &mut self.settings {
                            settings.cache_root.clone_from(root);
                        }
                        eq_update(
                            &mut self.cache_root_update,
                            Some(Loadable::Ready(root.clone())),
                        )
                    }
                    Err(error) => eq_update(
                        &mut self.cache_root_update,
                        Some(Loadable::Err(error.clone())),
                    ),
                }
            }
            Msg::Internal(Internal::StreamingServerUpdateSettingsResult(
                url,
                generation,
                result,
            )) if self.selected.transport_url == *url
                && self.settings_update_generation == *generation =>
            {
                match result {
                    Ok(_) => Effects::none().unchanged(),
                    Err(error) => {
                        let base_url_effects = eq_update(&mut self.base_url, None);
                        let remote_url_effects = eq_update(&mut self.remote_url, None);
                        let settings_options_effects =
                            eq_update(&mut self.settings_options, vec![]);
                        let playback_devices_effects =
                            eq_update(&mut self.playback_devices, Loadable::Err(error.to_owned()));
                        let network_info_effects =
                            eq_update(&mut self.network_info, Loadable::Err(error.to_owned()));
                        let device_info_effects =
                            eq_update(&mut self.device_info, Loadable::Err(error.to_owned()));
                        let settings_effects =
                            eq_update(&mut self.settings, Loadable::Err(error.to_owned()));
                        let torrent_effects = eq_update(&mut self.torrent, None);
                        base_url_effects
                            .join(remote_url_effects)
                            .join(settings_options_effects)
                            .join(playback_devices_effects)
                            .join(network_info_effects)
                            .join(device_info_effects)
                            .join(settings_effects)
                            .join(torrent_effects)
                    }
                }
            }
            Msg::Internal(Internal::StreamingServerStatisticsResult((url, request), result))
                if self.selected.transport_url == *url
                    && self.selected.statistics.as_ref() == Some(request) =>
            {
                let loadable = match result {
                    Ok(Some(statistics)) => Loadable::Ready(statistics.to_owned()),
                    // we've loaded the whole stream, no need to update the statistics.
                    Ok(None) => return Effects::none().unchanged(),
                    Err(error) => Loadable::Err(error.to_owned()),
                };
                eq_update(&mut self.statistics, Some(loadable))
            }
            Msg::Internal(Internal::StreamingServerPlayOnDeviceResult(device, result)) => {
                match result {
                    Ok(_) => {
                        Effects::one(Effect::Msg(Box::new(Msg::Event(Event::PlayingOnDevice {
                            device: device.to_owned(),
                        }))))
                        .unchanged()
                    }
                    Err(_) => Effects::none().unchanged(),
                }
            }
            Msg::Internal(Internal::StreamingServerGetHTTPSResult(url, result))
                if self.selected.transport_url == *url =>
            {
                match result {
                    Ok(GetHTTPSResponse { domain, port, .. }) => {
                        let remote_url = Url::parse(&format!("https://{domain}:{port}")).ok();
                        eq_update(&mut self.remote_url, remote_url)
                    }
                    Err(_) => Effects::none().unchanged(),
                }
            }
            Msg::Internal(Internal::StreamingServerCreateTorrentResult(
                loading_info_hash,
                result,
            )) => match &mut self.torrent {
                Some((info_hash, loadable))
                    if info_hash == loading_info_hash && loadable.is_loading() =>
                {
                    *loadable = match result {
                        Ok(_) => Loadable::Ready(ResourcePath {
                            resource: META_RESOURCE_NAME.to_owned(),
                            r#type: "other".to_owned(),
                            id: format!("bt:{info_hash}"),
                            extra: vec![],
                        }),
                        Err(error) => Loadable::Err(error.to_owned()),
                    };
                    Effects::none()
                }
                _ => Effects::none().unchanged(),
            },
            _ => Effects::none().unchanged(),
        }
    }
}

fn get_settings<E: Env + 'static>(url: &Url) -> Effect {
    let endpoint = join_path(url, ["settings"]).expect("url builder failed");
    let request = Request::get(endpoint.as_str())
        .body(())
        .expect("request builder failed");
    EffectFuture::Concurrent(
        E::fetch::<_, SettingsResponse>(request)
            .map(enclose!((url) move |result| {
                Msg::Internal(Internal::StreamingServerSettingsResult(
                    url, result,
                ))
            }))
            .boxed_env(),
    )
    .into()
}

fn get_playback_devices<E: Env + 'static>(url: &Url, generation: u64) -> Effect {
    let endpoint = join_path(url, ["casting"]).expect("url builder failed");
    let request = Request::get(endpoint.as_str())
        .body(())
        .expect("request builder failed");
    EffectFuture::Concurrent(
        E::fetch::<_, Vec<PlaybackDevice>>(request)
            .map_ok(|resp| resp)
            .map(enclose!((url) move |result|
                Msg::Internal(Internal::StreamingServerPlaybackDevicesResult(url, generation, result))
            ))
            .boxed_env(),
    )
    .into()
}

fn get_network_info<E: Env + 'static>(url: &Url) -> Effect {
    let endpoint = join_path(url, ["network-info"]).expect("url builder failed");
    let request = Request::get(endpoint.as_str())
        .body(())
        .expect("request builder failed");
    EffectFuture::Concurrent(
        E::fetch::<_, NetworkInfo>(request)
            .map_ok(|resp| resp)
            .map(enclose!((url) move |result|
                Msg::Internal(Internal::StreamingServerNetworkInfoResult(url, result))
            ))
            .boxed_env(),
    )
    .into()
}

fn get_device_info<E: Env + 'static>(url: &Url) -> Effect {
    let endpoint = join_path(url, ["device-info"]).expect("url builder failed");
    let request = Request::get(endpoint.as_str())
        .body(())
        .expect("request builder failed");
    EffectFuture::Concurrent(
        E::fetch::<_, DeviceInfo>(request)
            .map_ok(|resp| resp)
            .map(enclose!((url) move |result|
                Msg::Internal(Internal::StreamingServerDeviceInfoResult(url, result))
            ))
            .boxed_env(),
    )
    .into()
}

fn set_cache_root<E: Env + 'static>(url: &Url, root: &str, generation: u64) -> Effect {
    let url = url.clone();
    let endpoint = join_path(&url, ["settings"]).expect("url builder failed");
    let request = Request::post(endpoint.as_str())
        .header(http::header::CONTENT_TYPE, "application/json")
        .body(serde_json::json!({ "cacheRoot": root }))
        .expect("request builder failed");
    EffectFuture::Concurrent(
        async move {
            let result = async {
                E::fetch::<_, SuccessResponse>(request).await?;
                E::fetch::<_, SettingsResponse>(
                    Request::get(endpoint.as_str())
                        .body(())
                        .expect("request builder failed"),
                )
                .await
                .map(|response| response.values.cache_root)
            }
            .await;
            Msg::Internal(Internal::StreamingServerUpdateCacheRootResult(
                url, generation, result,
            ))
        }
        .boxed_env(),
    )
    .into()
}

fn set_settings<E: Env + 'static>(
    url: &Url,
    settings: &Settings,
    cache_root_changed: bool,
    generation: u64,
) -> Effect {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Body {
        cache_size: Option<f64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_root: Option<String>,
        bt_max_connections: u64,
        bt_handshake_timeout: u64,
        bt_request_timeout: u64,
        bt_download_speed_soft_limit: f64,
        bt_download_speed_hard_limit: f64,
        bt_min_peers_for_stable: u64,
        #[serde(with = "empty_string_as_null")]
        remote_https: Option<String>,
        proxy_streams_enabled: bool,
        transcode_profile: Option<String>,
    }
    let body = Body {
        cache_size: settings.cache_size.to_owned(),
        cache_root: cache_root_changed.then(|| settings.cache_root.to_owned()),
        bt_max_connections: settings.bt_max_connections.to_owned(),
        bt_handshake_timeout: settings.bt_handshake_timeout.to_owned(),
        bt_request_timeout: settings.bt_request_timeout.to_owned(),
        bt_download_speed_soft_limit: settings.bt_download_speed_soft_limit.to_owned(),
        bt_download_speed_hard_limit: settings.bt_download_speed_hard_limit.to_owned(),
        bt_min_peers_for_stable: settings.bt_min_peers_for_stable.to_owned(),
        remote_https: settings.remote_https.to_owned(),
        proxy_streams_enabled: settings.proxy_streams_enabled.to_owned(),
        transcode_profile: settings.transcode_profile.to_owned(),
    };
    let endpoint = join_path(url, ["settings"]).expect("url builder failed");
    let request = Request::post(endpoint.as_str())
        .header(http::header::CONTENT_TYPE, "application/json")
        .body(body)
        .expect("request builder failed");
    EffectFuture::Concurrent(
        E::fetch::<_, SuccessResponse>(request)
            .map_ok(|_| ())
            .map(enclose!((url) move |result| {
                Msg::Internal(Internal::StreamingServerUpdateSettingsResult(
                    url, generation, result,
                ))
            }))
            .boxed_env(),
    )
    .into()
}

pub async fn create_magnet_request<E: Env + 'static>(
    url: Url,
    info_hash: InfoHash,
    announce: Vec<String>,
) -> Result<serde_json::Value, EnvError> {
    let request = CreateMagnetRequest {
        server_url: url.to_owned(),
        info_hash,
        announce: announce.to_vec(),
    };

    E::fetch::<_, serde_json::Value>(request.into()).await
}

fn create_magnet<E: Env + 'static>(url: &Url, info_hash: InfoHash, announce: &[String]) -> Effect {
    EffectFuture::Concurrent(
        create_magnet_request::<E>(url.to_owned(), info_hash, announce.to_vec())
            .map_ok(|_response| ())
            .map(enclose!((info_hash) move |result| {
                Msg::Internal(Internal::StreamingServerCreateTorrentResult(
                    info_hash, result,
                ))
            }))
            .boxed_env(),
    )
    .into()
}

pub fn create_torrent_request<E: Env + 'static>(
    url: &Url,
    info_hash: InfoHash,
    torrent: &[u8],
) -> Effect {
    let request = CreateTorrentBlobRequest {
        server_url: url.to_owned(),
        torrent: torrent.to_vec(),
    };

    EffectFuture::Concurrent(
        E::fetch::<_, serde_json::Value>(request.into())
            .map_ok(|_| ())
            .map(enclose!((info_hash) move |result| {
                Msg::Internal(Internal::StreamingServerCreateTorrentResult(
                    info_hash, result,
                ))
            }))
            .boxed_env(),
    )
    .into()
}

/// Decode the BTIH hash from a magnet link into raw bytes.
/// Supports Base32 (32 or 52 chars) and hex (40 or 64 chars).
fn decode_btih(magnet_uri: &str) -> Result<(Magnet, Vec<u8>), Box<dyn std::error::Error>> {
    let magnet = Magnet::new(magnet_uri).map_err(|err| err.to_string())?;

    /// Only BTIH is currently supported
    const BTIH_TYPE: &str = "btih";
    // (exact topic) parameters
    let (_hash_type, hash_str) = match (magnet.hash_type(), magnet.hash()) {
        (None, Some(_)) => return Err("No hash type in exact topic parameter found".into()),
        (Some(_), None) => return Err("No hash in exact topic parameter found".into()),
        (Some(btih_type), Some(hash_str)) if btih_type == BTIH_TYPE => (btih_type, hash_str),
        (Some(_other_type), Some(_hash_str)) => {
            return Err("No BTIH hash type in exact topic parameter found".into())
        }
        (None, None) => return Err("No hash and no hash type provided".into()),
    };
    let hash_str = hash_str.trim();

    // Choose decoder based on length and character set
    let decoded = match hash_str.len() {
        // Base32 (SHA-1 or SHA-256)
        32 | 52 => data_encoding::BASE32.decode(hash_str.as_bytes())?,
        40 | 64 if hash_str.chars().all(|c| c.is_ascii_hexdigit()) => {
            hex::decode(hash_str.as_bytes())?
        }
        _ => return Err(format!("Unrecognized hash format: {}", hash_str).into()),
    };

    Ok((magnet, decoded))
}

fn parse_magnet(magnet: &Url) -> Result<(InfoHash, Vec<String>), MagnetError> {
    let (magnet, hash_vec) =
        decode_btih(magnet.as_str()).map_err(|_err| MagnetError::NotAMagnetURL)?;
    let mut hash: [u8; 20] = [0_u8; 20];

    if hash_vec.len() != 20 {
        return Err(MagnetError::NotAMagnetURL);
    }
    hash.copy_from_slice(&hash_vec[..20]);

    let info_hash = InfoHash::new(hash);

    let announce = magnet.trackers();
    Ok((info_hash, announce.to_vec()))
}

fn parse_torrent(torrent: &[u8]) -> Result<(InfoHash, Vec<String>), serde_bencode::Error> {
    #[derive(Deserialize)]
    struct TorrentFile {
        info: serde_bencode::value::Value,
        #[serde(default)]
        announce: Option<String>,
        #[serde(default)]
        #[serde(rename = "announce-list")]
        announce_list: Option<Vec<Vec<String>>>,
    }
    let torrent_file = serde_bencode::from_bytes::<TorrentFile>(torrent)?;
    let info_bytes = serde_bencode::to_bytes(&torrent_file.info)?;
    let mut hasher = Sha1::new();
    hasher.update(info_bytes);
    let info_hash = InfoHash::new(hasher.finalize().into());

    let mut announce = vec![];
    if let Some(announce_entry) = torrent_file.announce {
        announce.push(announce_entry);
    };
    if let Some(announce_lists) = torrent_file.announce_list {
        for announce_list in announce_lists {
            announce.extend(announce_list.into_iter());
        }
    };
    announce.dedup();
    Ok((info_hash, announce))
}

fn get_torrent_statistics<E: Env + 'static>(url: &Url, request: &StatisticsRequest) -> Effect {
    let fetch_fut = enclose!((url, request) async move {
        let request = TorrentStatisticsRequest {
            server_url: url,
            request,
        };

        let statistics: Option<Statistics> = E::fetch(request.into()).await?;

        Ok(statistics)
    });

    // let statistics_request = request.to_owned();
    // It's happening when the engine is destroyed for inactivity:
    // If it was downloaded to 100% and that the stream is paused, then played,
    // it will create a new engine and return the correct stats
    EffectFuture::Concurrent(
        fetch_fut
            .map(enclose!((url, request) move |result|
                Msg::Internal(Internal::StreamingServerStatisticsResult((url, request), result))
            ))
            .boxed_env(),
    )
    .into()
}

fn play_on_device<E: Env + 'static>(url: &Url, args: &PlayOnDeviceArgs) -> Effect {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Body {
        source: String,
        time: u64,
    }
    let device = args.device.clone();
    let endpoint = join_path(url, ["casting", &device, "player"]).expect("url builder failed");
    let body = Body {
        source: args.source.to_owned(),
        time: args.time.unwrap_or(0),
    };
    let request = Request::post(endpoint.as_str())
        .header(http::header::CONTENT_TYPE, "application/json")
        .body(body)
        .expect("request builder failed");
    EffectFuture::Concurrent(
        E::fetch::<_, serde_json::Value>(request)
            .map_ok(|_| ())
            .map(enclose!(() move |result|
                Msg::Internal(Internal::StreamingServerPlayOnDeviceResult(device, result))
            ))
            .boxed_env(),
    )
    .into()
}

fn get_https_endpoint<E: Env + 'static>(url: &Url, auth_key: &AuthKey, ip_address: &str) -> Effect {
    let endpoint = join_path_with_query(
        url,
        ["get-https"],
        [("authKey", auth_key.0.as_str()), ("ipAddress", ip_address)],
    )
    .expect("url builder failed");
    let request = Request::get(endpoint.as_str())
        .header(http::header::CONTENT_TYPE, "application/json")
        .body(())
        .expect("request builder failed");
    EffectFuture::Concurrent(
        E::fetch::<_, GetHTTPSResponse>(request)
            .map(enclose!((url) move |result|
                Msg::Internal(Internal::StreamingServerGetHTTPSResult(url, result))
            ))
            .boxed_env(),
    )
    .into()
}

fn update_remote_url<E: Env + 'static>(
    remote_url: &mut Option<Url>,
    selected: &Selected,
    settings: &Settings,
    ctx: &Ctx,
) -> Effects {
    match (settings.remote_https.as_ref(), ctx.profile.auth_key()) {
        (Some(ip_address), Some(auth_key)) if !ip_address.is_empty() => Effects::one(
            get_https_endpoint::<E>(&selected.transport_url, auth_key, ip_address),
        )
        .unchanged(),
        _ => eq_update(remote_url, None),
    }
}

fn download_request<E: Env + 'static, OUT, F>(
    url: &Url,
    ipc_key: &str,
    action: &str,
    query: &[(&str, &str)],
    map: F,
) -> Effect
where
    OUT: for<'de> Deserialize<'de> + ConditionalSend + 'static,
    F: FnOnce(Result<OUT, EnvError>) -> Msg + ConditionalSend + 'static,
{
    let endpoint =
        join_path_with_query(url, [ipc_key, "downloader", action], query.iter().copied())
            .expect("URL construction failed");

    let request = Request::get(endpoint.as_str())
        .body(())
        .expect("Request construction failed");

    EffectFuture::Concurrent(E::fetch::<_, OUT>(request).map(map).boxed_env()).into()
}

fn add_download<E: Env + 'static>(
    url: &Url,
    download_url: &str,
    player_url: Option<&str>,
    ipc_key: &str,
) -> Effect {
    let mut query = vec![("url", download_url)];
    if let Some(player_url) = player_url {
        query.push(("playerUrl", player_url));
    }
    let download_url_owned = download_url.to_owned();
    download_request::<E, DownloadInfo, _>(url, ipc_key, "add", &query, move |result| {
        Msg::Internal(Internal::StreamingServerAddDownloadResult(
            download_url_owned,
            result,
        ))
    })
}

fn get_all_downloads<E: Env + 'static>(url: &Url, ipc_key: &str) -> Effect {
    download_request::<E, Vec<DownloadInfo>, _>(url, ipc_key, "getAll", &[], move |result| {
        Msg::Internal(Internal::StreamingServerGetAllDownloadsResult(result))
    })
}

fn get_download_by_id<E: Env + 'static>(url: &Url, id: &str, ipc_key: &str) -> Effect {
    let id_owned = id.to_owned();
    download_request::<E, DownloadInfo, _>(url, ipc_key, "get", &[("id", id)], move |result| {
        Msg::Internal(Internal::StreamingServerGetDownloadByIdResult(
            id_owned, result,
        ))
    })
}

fn pause_download<E: Env + 'static>(url: &Url, id: &str, ipc_key: &str) -> Effect {
    let id_owned = id.to_owned();
    download_request::<E, serde_json::Value, _>(
        url,
        ipc_key,
        "pause",
        &[("id", id)],
        move |result| {
            let res = result.map(|_| ());
            Msg::Internal(Internal::StreamingServerPauseDownloadResult(id_owned, res))
        },
    )
}

fn resume_download<E: Env + 'static>(url: &Url, id: &str, ipc_key: &str) -> Effect {
    let id_owned = id.to_owned();
    download_request::<E, serde_json::Value, _>(
        url,
        ipc_key,
        "resume",
        &[("id", id)],
        move |result| {
            let res = result.map(|_| ());
            Msg::Internal(Internal::StreamingServerResumeDownloadResult(id_owned, res))
        },
    )
}

fn remove_download<E: Env + 'static>(url: &Url, id: &str, ipc_key: &str) -> Effect {
    let id_owned = id.to_owned();
    download_request::<E, serde_json::Value, _>(
        url,
        ipc_key,
        "remove",
        &[("id", id)],
        move |result| {
            let res = result.map(|_| ());
            Msg::Internal(Internal::StreamingServerRemoveDownloadResult(id_owned, res))
        },
    )
}

#[cfg(test)]
mod tests {
    use magnet_url::Magnet;

    use crate::models::streaming_server::decode_btih;

    #[test]
    fn test_magnet_hash() {
        let magnet = Magnet::new("magnet:?xt=urn:btih:0d54e2339706f173ac20f4effb4ad42d9c7a84e9&dn=Halo.S02.1080p.WEBRip.x265.DDP5.1.Atmos-WAR").expect("Should be valid magnet Url");

        // assert_eq!(magnet.xt)
        dbg!(magnet);
    }

    #[test]
    fn test_magnet() {
        {
            let magnet_1 = "magnet:?xt=urn:btih:8C3C23F2D1635FA63968C43D3366329E7A14EB39&dn=Pluribus%20S01E05%201080p%20WEB%20h264-ETHEL&tr=udp%3A%2F%2Ftracker.opentrackr.org%3A1337&tr=udp%3A%2F%2Fopen.stealth.si%3A80%2Fannounce&tr=udp%3A%2F%2Ftracker.torrent.eu.org%3A451%2Fannounce&tr=udp%3A%2F%2Ftracker.bittor.pw%3A1337%2Fannounce&tr=udp%3A%2F%2Fpublic.popcorn-tracker.org%3A6969%2Fannounce&tr=udp%3A%2F%2Ftracker.dler.org%3A6969%2Fannounce&tr=udp%3A%2F%2Fexodus.desync.com%3A6969&tr=udp%3A%2F%2Fopen.demonii.com%3A1337%2Fannounce&tr=udp%3A%2F%2Fglotorrents.pw%3A6969%2Fannounce&tr=udp%3A%2F%2Ftracker.coppersurfer.tk%3A6969&tr=udp%3A%2F%2Ftorrent.gresille.org%3A80%2Fannounce&tr=udp%3A%2F%2Fp4p.arenabg.com%3A1337&tr=udp%3A%2F%2Ftracker.internetwarriors.net%3A1337";

            let (_magnet, _hash) = decode_btih(magnet_1).expect("Should parse BTIH hash");
        }
        {
            let magnet_2 = "magnet:?xt=urn:btih:AA145F3937E74AA9235A4AB00D5B9BCFDBB08C78&dn=Pluribus.S01E01.1080p.x265-ELiTE&tr=udp%3A%2F%2Ftracker.torrent.eu.org%3A451%2Fannounce&tr=udp%3A%2F%2Fopen.stealth.si%3A80%2Fannounce&tr=udp%3A%2F%2Fopen.demonii.com%3A1337%2Fannounce&tr=udp%3A%2F%2Ftracker.opentrackr.org%3A1337%2Fannounce&tr=udp%3A%2F%2Fexplodie.org%3A6969%2Fannounce&tr=udp%3A%2F%2Fp4p.arenabg.com%3A1337%2Fannounce&tr=http%3A%2F%2Ftracker.bt4g.com%3A2095%2Fannounce&tr=http%3A%2F%2Ftracker.renfei.net%3A8080%2Fannounce&tr=udp%3A%2F%2Ftracker.opentrackr.org%3A1337%2Fannounce&tr=http%3A%2F%2Ftracker.openbittorrent.com%3A80%2Fannounce&tr=udp%3A%2F%2Fopentracker.i2p.rocks%3A6969%2Fannounce&tr=udp%3A%2F%2Ftracker.internetwarriors.net%3A1337%2Fannounce&tr=udp%3A%2F%2Ftracker.leechers-paradise.org%3A6969%2Fannounce&tr=udp%3A%2F%2Fcoppersurfer.tk%3A6969%2Fannounce&tr=udp%3A%2F%2Ftracker.zer0day.to%3A1337%2Fannounce";
            let (_magnet, _hash) = decode_btih(magnet_2).expect("Should parse BTIH hash");
        }
    }
}
