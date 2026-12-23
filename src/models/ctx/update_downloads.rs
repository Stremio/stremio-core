use futures::{future, FutureExt};
use itertools::Itertools;
use url::Url;

use crate::{
    constants::{
        DOWNLOAD_SUBTITLES_PER_LANGUAGE, SUBTITLES_RESOURCE_NAME, VIDEO_FILENAME_EXTRA_PROP,
        VIDEO_HASH_EXTRA_PROP, VIDEO_SIZE_EXTRA_PROP,
    },
    models::ctx::CtxError,
    runtime::{
        msg::{Action, ActionCtx, ActionDownloads, Event, Internal, Msg},
        Effect, EffectFuture, Effects, Env, EnvError, EnvFutureExt,
    },
    types::{
        addon::{AggrRequest, Descriptor, ExtraExt, ResourcePath, ResourceRequest},
        downloads::{
            AddDownloadAsset, AddDownloadRequest, DownloadOwner, DownloadPackage, DownloadStatus,
            DownloadsIndex,
        },
        library::LibraryBucket,
        profile::Profile,
        resource::{MetaItem, Stream, StreamSource, Subtitles},
        streams::ConvertedStreamSource,
    },
};

pub fn update_downloads<E: Env + 'static>(
    downloads: &mut DownloadsIndex,
    profile: &Profile,
    library: &LibraryBucket,
    msg: &Msg,
) -> Effects {
    let server_url = &profile.settings.streaming_server_url;
    match msg {
        Msg::Action(Action::Ctx(ActionCtx::Downloads(action))) => match action {
            ActionDownloads::NativeLocation(location) => {
                downloads.location = Some(location.clone());
                Effects::none().unchanged()
            }
            ActionDownloads::NativeItem { download, meta } => {
                let finished = download.status == DownloadStatus::Finished;
                if let Some(meta) = meta {
                    downloads
                        .meta_items
                        .insert(meta.preview.id.clone(), (**meta).clone());
                }
                let running = download.status == DownloadStatus::Running;
                if running {
                    downloads
                        .progress_at
                        .entry(download.id.clone())
                        .or_insert_with(|| E::now().timestamp_millis());
                } else {
                    downloads.progress_at.remove(&download.id);
                }
                let previous_finished = if let Some(item) = downloads
                    .items
                    .iter_mut()
                    .find(|item| item.id == download.id)
                {
                    let was_finished = item.status == DownloadStatus::Finished;
                    // An asset or metadata update does not restart the video's speed sample.
                    let speed = item.speed;
                    let continuing = running && item.status == DownloadStatus::Running;
                    item.clone_from(download);
                    if continuing {
                        item.speed = speed;
                    }
                    was_finished
                } else {
                    downloads.items.push((**download).clone());
                    false
                };
                Effects::msg(Msg::Internal(Internal::DownloadsChanged(
                    finished || previous_finished,
                )))
                .unchanged()
            }
            ActionDownloads::NativeProgress(updates) => {
                let now = E::now().timestamp_millis();
                let mut changed = false;
                for item in downloads
                    .items
                    .iter_mut()
                    .filter(|item| item.status == DownloadStatus::Running)
                {
                    if let Some(update) = updates.get(&item.id) {
                        let total = update.total.unwrap_or(0);
                        if (item.downloaded, item.total) != (update.received, total) {
                            let last = downloads
                                .progress_at
                                .insert(item.id.clone(), now)
                                .unwrap_or(now);
                            let elapsed = now.saturating_sub(last);
                            item.speed = if elapsed > 0 {
                                update
                                    .received
                                    .saturating_sub(item.downloaded)
                                    .saturating_mul(1000)
                                    / elapsed as u64
                            } else {
                                0
                            };
                            item.downloaded = update.received;
                            item.total = total;
                            item.progress = if total == 0 {
                                0.0
                            } else {
                                (100.0 * update.received as f64 / total as f64).min(100.0)
                            };
                            changed = true;
                        }
                    }
                }
                if changed {
                    Effects::msg(Msg::Internal(Internal::DownloadsChanged(false))).unchanged()
                } else {
                    Effects::none().unchanged()
                }
            }
            ActionDownloads::NativeRemove(id) => {
                downloads.progress_at.remove(id);
                downloads.items.retain(|d| &d.id != id);
                downloads
                    .meta_items
                    .retain(|key, _| downloads.items.iter().any(|d| d.meta_id() == Some(key)));
                Effects::msg(Msg::Internal(Internal::DownloadsChanged(true))).unchanged()
            }
            ActionDownloads::NativeReady(ok) => {
                let failed = !ok;
                if downloads.loaded && downloads.failed == failed {
                    return Effects::none().unchanged();
                }
                downloads.loaded = true;
                downloads.failed = failed;
                Effects::msg(Msg::Internal(Internal::DownloadsChanged(false))).unchanged()
            }
            ActionDownloads::Add { .. } | ActionDownloads::AddSeason { .. }
                if downloads.location.is_none()
                    || !downloads.loaded
                    || downloads.failed
                    || !profile.has_feature::<E>(|features| features.downloads) =>
            {
                Effects::none().unchanged()
            }
            ActionDownloads::Refresh => Effects::future(EffectFuture::Concurrent(
                E::download_command("refresh", serde_json::Value::Null)
                    .map(|result| {
                        Msg::Internal(Internal::DownloadsRefreshResult(result.map(|_| ())))
                    })
                    .boxed_env(),
            ))
            .unchanged(),
            ActionDownloads::Add {
                stream,
                stream_request,
                meta_request,
            } => Effects::one(add_download::<E>(
                server_url,
                profile,
                stream,
                stream_request,
                meta_request,
            ))
            .unchanged(),
            ActionDownloads::AddSeason {
                stream,
                stream_request,
                meta_request,
            } => Effects::one(add_season::<E>(
                server_url,
                profile,
                library,
                downloads,
                stream,
                stream_request,
                meta_request,
            ))
            .unchanged(),
            ActionDownloads::PauseAll => downloads
                .visible(&profile.uid())
                .filter(|item| item.status == DownloadStatus::Running)
                .map(|item| control::<E>("pause", &item.id, Internal::DownloadsUpdateResult))
                .fold(Effects::none().unchanged(), Effects::join),
            ActionDownloads::Pause(id)
            | ActionDownloads::Resume(id)
            | ActionDownloads::Remove(id)
                if !downloads
                    .visible(&profile.uid())
                    .any(|download| download.id == *id) =>
            {
                Effects::none().unchanged()
            }
            ActionDownloads::Pause(id) => {
                control::<E>("pause", id, Internal::DownloadsUpdateResult)
            }
            ActionDownloads::Resume(id) => {
                control::<E>("resume", id, Internal::DownloadsUpdateResult)
            }
            ActionDownloads::Remove(id) => {
                control::<E>("remove", id, Internal::DownloadsRemoveResult)
            }
        },
        Msg::Internal(Internal::DownloadsAddResult(download_url, result)) => {
            let event = Event::DownloadAdded {
                download_url: download_url.to_owned(),
            };
            match result {
                Ok(_) => Effects::msg(Msg::Event(event)).unchanged(),
                Err(error) => Effects::msg(Msg::Event(Event::Error {
                    error: CtxError::Env(error.to_owned()),
                    source: Box::new(event),
                }))
                .unchanged(),
            }
        }
        Msg::Internal(Internal::DownloadsSeasonAddResult(result)) => {
            let event = match result {
                Ok((download_ids, skipped)) => Event::DownloadSeasonAdded {
                    download_ids: download_ids.to_owned(),
                    skipped: *skipped,
                },
                Err(error) => Event::Error {
                    error: CtxError::Env(error.to_owned()),
                    source: Box::new(Event::DownloadSeasonAdded {
                        download_ids: vec![],
                        skipped: 0,
                    }),
                },
            };
            Effects::msg(Msg::Event(event)).unchanged()
        }
        Msg::Internal(Internal::DownloadsUpdateResult(id, Err(error))) => {
            if let Some(item) = downloads.items.iter_mut().find(|item| item.id == *id) {
                item.error = Some(error.to_string());
                Effects::msg(Msg::Internal(Internal::DownloadsChanged(false))).unchanged()
            } else {
                Effects::none().unchanged()
            }
        }
        Msg::Internal(Internal::DownloadsRefreshResult(Err(_))) => {
            downloads.loaded = true;
            downloads.failed = true;
            Effects::msg(Msg::Internal(Internal::DownloadsChanged(false))).unchanged()
        }
        Msg::Internal(Internal::DownloadsRemoveResult(id, result)) => {
            let event = Event::DownloadRemoved { id: id.to_owned() };
            match result {
                Ok(_) => Effects::msg(Msg::Event(event)).unchanged(),
                Err(error) => Effects::msg(Msg::Event(Event::Error {
                    error: CtxError::Env(error.to_owned()),
                    source: Box::new(event),
                }))
                .unchanged(),
            }
        }
        _ => Effects::none().unchanged(),
    }
}

fn control<E: Env + 'static>(
    method: &'static str,
    id: &str,
    result_msg: fn(String, Result<(), EnvError>) -> Internal,
) -> Effects {
    let id = id.to_owned();
    Effects::future(EffectFuture::Concurrent(
        E::download_command(method, serde_json::json!(id))
            .map(move |result| Msg::Internal(result_msg(id, result.map(|_| ()))))
            .boxed_env(),
    ))
    .unchanged()
}

struct AddContext {
    addons: Vec<Descriptor>,
    owner: Option<DownloadOwner>,
    languages: Vec<String>,
    meta_request: ResourceRequest,
}

impl AddContext {
    fn new(profile: &Profile, meta_request: &ResourceRequest) -> Self {
        AddContext {
            addons: profile.addons.to_owned(),
            owner: profile.auth.as_ref().map(|auth| DownloadOwner {
                profile_id: auth.user.id.clone(),
                account_id: auth
                    .user
                    .parent_id
                    .clone()
                    .unwrap_or_else(|| auth.user.id.clone()),
            }),
            languages: [
                &profile.settings.subtitles_language,
                &profile.settings.secondary_subtitles_language,
            ]
            .into_iter()
            .flatten()
            .cloned()
            .unique()
            .collect(),
            meta_request: meta_request.to_owned(),
        }
    }
}

fn add_download<E: Env + 'static>(
    server_url: &Url,
    profile: &Profile,
    stream: &Stream,
    stream_request: &ResourceRequest,
    meta_request: &ResourceRequest,
) -> Effect {
    let download_url = download_url(stream, server_url);
    let result_download_url = download_url
        .as_ref()
        .map(Url::to_string)
        .unwrap_or_default();
    let context = AddContext::new(profile, meta_request);
    let stream = stream.to_owned();
    let stream_request = stream_request.to_owned();
    EffectFuture::Concurrent(
        async move {
            let download_url = download_url
                .ok_or_else(|| EnvError::Other("Stream cannot be downloaded".to_owned()))?;
            let meta_item = fetch_meta_item::<E>(&context.meta_request).await?;
            submit_download::<E>(&context, &meta_item, download_url, stream, stream_request)
                .await
                .map(|_| ())
        }
        .map(move |result| Msg::Internal(Internal::DownloadsAddResult(result_download_url, result)))
        .boxed_env(),
    )
    .into()
}

fn add_season<E: Env + 'static>(
    server_url: &Url,
    profile: &Profile,
    library: &LibraryBucket,
    downloads: &DownloadsIndex,
    stream: &Stream,
    stream_request: &ResourceRequest,
    meta_request: &ResourceRequest,
) -> Effect {
    let picked_url = download_url(stream, server_url);
    let context = AddContext::new(profile, meta_request);
    let library_item = library.items.get(&meta_request.path.id).cloned();
    let uid = profile.uid();
    let downloaded = downloads
        .items
        .iter()
        .filter(|download| {
            download
                .owner()
                .is_none_or(|owner| Some(&owner.profile_id) == uid.as_ref())
        })
        .filter(|download| download.meta_id() == Some(&meta_request.path.id))
        .filter_map(|download| download.video_id())
        .map(ToOwned::to_owned)
        .collect::<Vec<_>>();
    let now = E::now();
    let server_url = server_url.to_owned();
    let stream = stream.to_owned();
    let stream_request = stream_request.to_owned();
    EffectFuture::Concurrent(
        async move {
            let picked_url = picked_url
                .ok_or_else(|| EnvError::Other("Stream cannot be downloaded".to_owned()))?;
            let meta_item = fetch_meta_item::<E>(&context.meta_request).await?;
            let season = meta_item
                .videos
                .iter()
                .find(|video| video.id == stream_request.path.id)
                .and_then(|video| video.series_info.as_ref())
                .map(|series_info| series_info.season)
                .ok_or_else(|| EnvError::Other("Stream is not an episode".to_owned()))?;
            let watched = library_item
                .map(|library_item| library_item.state.watched_bitfield(&meta_item.videos));
            let episodes = meta_item
                .videos_by_season(season)
                .into_iter()
                .filter(|video| video.released.is_none_or(|released| released <= now))
                .filter(|video| {
                    !watched
                        .as_ref()
                        .is_some_and(|watched| watched.get_video(&video.id))
                })
                .filter(|video| !downloaded.contains(&video.id))
                .collect::<Vec<_>>();
            let results = future::join_all(episodes.into_iter().map(|video| async {
                if video.id == stream_request.path.id {
                    return Some(
                        submit_download::<E>(
                            &context,
                            &meta_item,
                            picked_url.to_owned(),
                            stream.to_owned(),
                            stream_request.to_owned(),
                        )
                        .await,
                    );
                }
                stream.behavior_hints.binge_group.as_ref()?;
                let mut episode_request = stream_request.to_owned();
                episode_request.path.id.clone_from(&video.id);
                let response =
                    E::addon_transport(&episode_request.base).resource(&episode_request.path);
                let streams = Vec::<Stream>::try_from(response.await.ok()?).ok()?;
                let matches = streams
                    .into_iter()
                    .filter(|episode_stream| episode_stream.is_binge_match(&stream))
                    .collect::<Vec<_>>();
                let episode_stream = matches
                    .iter()
                    .find(|episode_stream| is_same_torrent(episode_stream, &stream))
                    .or_else(|| matches.first())?
                    .to_owned();
                let episode_url = download_url(&episode_stream, &server_url)?;
                Some(
                    submit_download::<E>(
                        &context,
                        &meta_item,
                        episode_url,
                        episode_stream,
                        episode_request,
                    )
                    .await,
                )
            }))
            .await;
            let episodes_count = results.len();
            let (download_ids, errors): (Vec<_>, Vec<_>) =
                results.into_iter().flatten().partition_result();
            let skipped = episodes_count - download_ids.len();
            match errors.into_iter().next() {
                Some(error) if download_ids.is_empty() => Err(error),
                _ => Ok((download_ids, skipped)),
            }
        }
        .map(|result| Msg::Internal(Internal::DownloadsSeasonAddResult(result)))
        .boxed_env(),
    )
    .into()
}

fn is_same_torrent(a: &Stream, b: &Stream) -> bool {
    matches!(
        (&a.source, &b.source),
        (
            StreamSource::Torrent { info_hash: a, .. },
            StreamSource::Torrent { info_hash: b, .. },
        ) if a == b
    )
}

async fn fetch_meta_item<E: Env + 'static>(
    meta_request: &ResourceRequest,
) -> Result<MetaItem, EnvError> {
    let meta_response = E::addon_transport(&meta_request.base).resource(&meta_request.path);
    let mut meta_item = MetaItem::try_from(meta_response.await?)
        .map_err(|_| EnvError::Other("Meta response is not a meta item".to_owned()))?;
    meta_item
        .videos
        .iter_mut()
        .for_each(|video| video.streams.clear());
    Ok(meta_item)
}

async fn submit_download<E: Env + 'static>(
    context: &AddContext,
    meta_item: &MetaItem,
    download_url: Url,
    stream: Stream,
    stream_request: ResourceRequest,
) -> Result<String, EnvError> {
    let video = meta_item
        .videos
        .iter()
        .find(|video| video.id == stream_request.path.id)
        .cloned();

    let subtitles_path = ResourcePath {
        resource: SUBTITLES_RESOURCE_NAME.to_owned(),
        r#type: stream_request.path.r#type.to_owned(),
        id: stream_request.path.id.to_owned(),
        extra: vec![]
            .extend_one(
                &VIDEO_HASH_EXTRA_PROP,
                stream.behavior_hints.video_hash.to_owned(),
            )
            .extend_one(
                &VIDEO_SIZE_EXTRA_PROP,
                stream
                    .behavior_hints
                    .video_size
                    .map(|size| size.to_string()),
            )
            .extend_one(
                &VIDEO_FILENAME_EXTRA_PROP,
                stream.behavior_hints.filename.to_owned(),
            ),
    };
    let subtitles_responses = AggrRequest::AllOfResource(subtitles_path)
        .plan(&context.addons)
        .into_iter()
        .map(|(_, request)| E::addon_transport(&request.base).resource(&request.path))
        .collect::<Vec<_>>();
    let addon_subtitles = future::join_all(subtitles_responses)
        .await
        .into_iter()
        .filter_map(Result::ok)
        .filter_map(|response| Vec::<Subtitles>::try_from(response).ok())
        .flatten();
    let subtitles = stream
        .subtitles
        .iter()
        .cloned()
        .chain(addon_subtitles)
        .filter(|subtitles| is_http(&subtitles.url))
        .collect::<Vec<_>>();
    let subtitles_assets = context
        .languages
        .iter()
        .flat_map(|language| {
            subtitles
                .iter()
                .filter(|subtitles| subtitles.lang.eq_ignore_ascii_case(language))
                .take(DOWNLOAD_SUBTITLES_PER_LANGUAGE)
        })
        .enumerate()
        .map(|(index, subtitles)| AddDownloadAsset {
            provider: E::downloader(&subtitles.url).to_owned(),
            key: format!("subtitles-{index}"),
            url: subtitles.url.clone(),
            lang: Some(subtitles.lang.to_owned()),
            label: subtitles.label.to_owned(),
            id: Some(subtitles.id.to_owned()),
        });

    let artwork = [
        ("poster", meta_item.preview.poster.to_owned()),
        ("background", meta_item.preview.background.to_owned()),
        ("logo", meta_item.preview.logo.to_owned()),
        (
            "thumbnail",
            video
                .as_ref()
                .and_then(|video| video.thumbnail.as_deref())
                .and_then(|thumbnail| Url::parse(thumbnail).ok()),
        ),
    ];
    let artwork_assets = artwork.into_iter().filter_map(|(key, url)| {
        let url = url.filter(is_http)?;
        Some(AddDownloadAsset {
            provider: E::downloader(&url).to_owned(),
            key: key.to_owned(),
            url,
            lang: None,
            label: None,
            id: None,
        })
    });

    let package = DownloadPackage {
        meta_request: context.meta_request.to_owned(),
        stream_request,
        stream,
        meta: meta_item.preview.to_owned(),
        video,
        owner: context.owner.to_owned(),
    };
    let request = AddDownloadRequest {
        provider: E::downloader(&download_url).to_owned(),
        url: download_url,
        package,
        meta: meta_item.clone(),
        assets: artwork_assets.chain(subtitles_assets).collect(),
    };
    let id = E::download_command("submit", serde_json::to_value(request)?).await?;
    Ok(serde_json::from_value(id)?)
}

fn is_http(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

fn download_url(stream: &Stream, server_url: &Url) -> Option<Url> {
    if let StreamSource::Torrent {
        info_hash,
        file_idx,
        announce,
        ..
    } = &stream.source
    {
        let mut url =
            Url::parse(&format!("magnet:?xt=urn:btih:{}", hex::encode(info_hash))).ok()?;
        // The native torrent engine understands both tracker: and dht: sources.
        if let Some(name) = &stream.name {
            url.query_pairs_mut().append_pair("dn", name);
        }
        url.query_pairs_mut()
            .extend_pairs(announce.iter().map(|source| ("tr", source)));
        if let Some(idx) = file_idx {
            url.query_pairs_mut().append_pair("so", &idx.to_string());
        }
        return Some(url);
    }
    match stream.convert(Some(server_url)).ok()?.source {
        ConvertedStreamSource::Url { url } if is_http(&url) || url.scheme() == "magnet" => {
            Some(url)
        }
        _ => None,
    }
}
