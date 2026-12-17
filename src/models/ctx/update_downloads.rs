use enclose::enclose;
use futures::{future, FutureExt};
use http::Request;
use itertools::Itertools;
use url::Url;

use crate::{
    constants::{
        DOWNLOAD_SUBTITLES_PER_LANGUAGE, SUBTITLES_RESOURCE_NAME, VIDEO_FILENAME_EXTRA_PROP,
        VIDEO_HASH_EXTRA_PROP, VIDEO_SIZE_EXTRA_PROP,
    },
    models::{common::Loadable, ctx::CtxError},
    runtime::{
        msg::{Action, ActionCtx, ActionDownloads, ActionStreamingServer, Event, Internal, Msg},
        Effect, EffectFuture, Effects, Env, EnvError, EnvFutureExt,
    },
    types::{
        addon::{AggrRequest, Descriptor, ExtraExt, ResourcePath, ResourceRequest},
        api::SuccessResponse,
        downloads::{
            downloader_url, AddDownloadAsset, AddDownloadRequest, Download, DownloadOwner,
            DownloadPackage, DownloadStatus, DownloadsIndex, DownloadsResponse,
        },
        library::LibraryBucket,
        profile::Profile,
        resource::{get_download_url, MetaItem, Stream, StreamSource, Subtitles},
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
        Msg::Action(Action::StreamingServer(ActionStreamingServer::SetIpcKey(ipc_key))) => {
            downloads.ipc_key = Some(ipc_key.to_owned());
            Effects::one(get_downloads::<E>(server_url, ipc_key)).unchanged()
        }
        Msg::Action(Action::Ctx(ActionCtx::Downloads(action))) => {
            let Some(ipc_key) = &downloads.ipc_key else {
                return Effects::none().unchanged();
            };
            match action {
                ActionDownloads::Refresh => {
                    Effects::one(get_downloads::<E>(server_url, ipc_key)).unchanged()
                }
                ActionDownloads::Add {
                    stream,
                    stream_request,
                    meta_request,
                } if profile.has_feature::<E>(|features| features.downloads) => {
                    Effects::one(add_download::<E>(
                        server_url,
                        ipc_key,
                        profile,
                        stream,
                        stream_request,
                        meta_request,
                    ))
                    .unchanged()
                }
                ActionDownloads::AddSeason {
                    stream,
                    stream_request,
                    meta_request,
                } if profile.has_feature::<E>(|features| features.downloads) => {
                    Effects::one(add_season::<E>(
                        server_url,
                        ipc_key,
                        profile,
                        library,
                        downloads,
                        stream,
                        stream_request,
                        meta_request,
                    ))
                    .unchanged()
                }
                ActionDownloads::Add { .. } | ActionDownloads::AddSeason { .. } => {
                    Effects::none().unchanged()
                }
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
                    Effects::one(update_download::<E>(server_url, ipc_key, "pause", id)).unchanged()
                }
                ActionDownloads::Resume(id) => {
                    Effects::one(update_download::<E>(server_url, ipc_key, "resume", id))
                        .unchanged()
                }
                ActionDownloads::Remove(id) => {
                    Effects::one(remove_download::<E>(server_url, ipc_key, id)).unchanged()
                }
            }
        }
        Msg::Internal(Internal::StreamingServerSettingsResult(url, result))
            if url == server_url =>
        {
            match result {
                Ok(_) => refresh_effects::<E>(downloads, server_url),
                Err(_) => items_update(downloads, vec![], true),
            }
        }
        Msg::Internal(Internal::DownloadsListResult(url, ipc_key, result))
            if url == server_url && downloads.ipc_key.as_ref() == Some(ipc_key) =>
        {
            items_update(
                downloads,
                result.to_owned().unwrap_or_default(),
                result.is_err(),
            )
            .join(meta_items_update::<E>(downloads, server_url))
        }
        Msg::Internal(Internal::DownloadsMetaItemResult(meta_id, result))
            if matches!(downloads.meta_items.get(meta_id), Some(Loadable::Loading)) =>
        {
            let meta_item = match result {
                Ok(meta_item) => Loadable::Ready(meta_item.to_owned()),
                Err(error) => Loadable::Err(error.to_owned()),
            };
            downloads.meta_items.insert(meta_id.to_owned(), meta_item);
            Effects::msg(Msg::Internal(Internal::DownloadsChanged(false))).unchanged()
        }
        Msg::Internal(Internal::DownloadsAddResult(download_url, result)) => {
            let event = Event::DownloadAdded {
                download_url: download_url.to_owned(),
            };
            let event_effects = match result {
                Ok(_) => Effects::msg(Msg::Event(event)).unchanged(),
                Err(error) => Effects::msg(Msg::Event(Event::Error {
                    error: CtxError::Env(error.to_owned()),
                    source: Box::new(event),
                }))
                .unchanged(),
            };
            event_effects.join(refresh_effects::<E>(downloads, server_url))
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
            Effects::msg(Msg::Event(event))
                .unchanged()
                .join(refresh_effects::<E>(downloads, server_url))
        }
        Msg::Internal(Internal::DownloadsUpdateResult(..)) => {
            refresh_effects::<E>(downloads, server_url)
        }
        Msg::Internal(Internal::DownloadsRemoveResult(id, result)) => {
            let event = Event::DownloadRemoved { id: id.to_owned() };
            let event_effects = match result {
                Ok(_) => Effects::msg(Msg::Event(event)).unchanged(),
                Err(error) => Effects::msg(Msg::Event(Event::Error {
                    error: CtxError::Env(error.to_owned()),
                    source: Box::new(event),
                }))
                .unchanged(),
            };
            event_effects.join(refresh_effects::<E>(downloads, server_url))
        }
        _ => Effects::none().unchanged(),
    }
}

fn refresh_effects<E: Env + 'static>(downloads: &DownloadsIndex, server_url: &Url) -> Effects {
    match &downloads.ipc_key {
        Some(ipc_key) => Effects::one(get_downloads::<E>(server_url, ipc_key)).unchanged(),
        None => Effects::none().unchanged(),
    }
}

fn items_update(downloads: &mut DownloadsIndex, items: Vec<Download>, failed: bool) -> Effects {
    let meta_items_len = downloads.meta_items.len();
    downloads.meta_items.retain(|meta_id, _| {
        items
            .iter()
            .any(|download| download.meta_id() == Some(meta_id))
    });
    if downloads.loaded
        && downloads.items == items
        && downloads.failed == failed
        && downloads.meta_items.len() == meta_items_len
    {
        return Effects::none().unchanged();
    }
    let finished = |download: &&Download| download.status == DownloadStatus::Finished;
    let finished_changed = downloads
        .items
        .iter()
        .filter(finished)
        .ne(items.iter().filter(finished));
    downloads.items = items;
    downloads.loaded = true;
    downloads.failed = failed;
    Effects::msg(Msg::Internal(Internal::DownloadsChanged(finished_changed))).unchanged()
}

fn meta_items_update<E: Env + 'static>(
    downloads: &mut DownloadsIndex,
    server_url: &Url,
) -> Effects {
    let requests = downloads
        .items
        .iter()
        .filter(|download| download.finished_asset("meta").is_some())
        .filter_map(|download| Some((download.meta_id()?, download)))
        .filter(|(meta_id, _)| !downloads.meta_items.contains_key(*meta_id))
        .into_group_map()
        .into_iter()
        .filter_map(|(meta_id, titles)| {
            let newest = titles
                .into_iter()
                .max_by_key(|download| download.created_at)?;
            let url = downloads.asset_url(server_url, newest, "meta")?;
            Some((meta_id.to_owned(), url))
        })
        .collect::<Vec<_>>();
    let effects = requests
        .into_iter()
        .map(|(meta_id, url)| {
            downloads
                .meta_items
                .insert(meta_id.to_owned(), Loadable::Loading);
            get_meta_item::<E>(meta_id, url)
        })
        .collect::<Vec<_>>();
    Effects::many(effects).unchanged()
}

fn get_downloads<E: Env + 'static>(server_url: &Url, ipc_key: &str) -> Effect {
    let request = Request::get(downloader_url(server_url, ipc_key, "getAll", &[]).as_str())
        .body(())
        .expect("request builder failed");
    let ipc_key = ipc_key.to_owned();
    EffectFuture::Concurrent(
        E::fetch::<_, DownloadsResponse>(request)
            .map(enclose!((server_url) move |result| {
                let result = result.map(|response| response.0);
                Msg::Internal(Internal::DownloadsListResult(server_url, ipc_key, result))
            }))
            .boxed_env(),
    )
    .into()
}

fn get_meta_item<E: Env + 'static>(meta_id: String, url: Url) -> Effect {
    let request = Request::get(url.as_str())
        .body(())
        .expect("request builder failed");
    EffectFuture::Concurrent(
        E::fetch::<_, MetaItem>(request)
            .map(move |result| Msg::Internal(Internal::DownloadsMetaItemResult(meta_id, result)))
            .boxed_env(),
    )
    .into()
}

fn update_download<E: Env + 'static>(
    server_url: &Url,
    ipc_key: &str,
    route: &str,
    id: &str,
) -> Effect {
    download_request::<E>(server_url, ipc_key, route, id, |id, result| {
        Msg::Internal(Internal::DownloadsUpdateResult(id, result))
    })
}

fn remove_download<E: Env + 'static>(server_url: &Url, ipc_key: &str, id: &str) -> Effect {
    download_request::<E>(server_url, ipc_key, "remove", id, |id, result| {
        Msg::Internal(Internal::DownloadsRemoveResult(id, result))
    })
}

fn download_request<E: Env + 'static>(
    server_url: &Url,
    ipc_key: &str,
    route: &str,
    id: &str,
    to_msg: fn(String, Result<(), EnvError>) -> Msg,
) -> Effect {
    let url = downloader_url(server_url, ipc_key, route, &[("id", id)]);
    let request = Request::get(url.as_str())
        .body(())
        .expect("request builder failed");
    let id = id.to_owned();
    EffectFuture::Concurrent(
        E::fetch::<_, SuccessResponse>(request)
            .map(move |result| to_msg(id, result.map(|_| ())))
            .boxed_env(),
    )
    .into()
}

struct AddContext {
    url: Url,
    addons: Vec<Descriptor>,
    owner: Option<DownloadOwner>,
    languages: Vec<String>,
    meta_request: ResourceRequest,
}

impl AddContext {
    fn new(
        server_url: &Url,
        ipc_key: &str,
        profile: &Profile,
        meta_request: &ResourceRequest,
    ) -> Self {
        AddContext {
            url: downloader_url(server_url, ipc_key, "add", &[]),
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
    ipc_key: &str,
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
    let context = AddContext::new(server_url, ipc_key, profile, meta_request);
    let stream = stream.to_owned();
    let stream_request = stream_request.to_owned();
    EffectFuture::Concurrent(
        async move {
            let download_url = download_url
                .ok_or_else(|| EnvError::Other("Stream cannot be downloaded".to_owned()))?;
            let meta_item = fetch_meta_item::<E>(&context.meta_request).await?;
            post_download::<E>(&context, &meta_item, download_url, stream, stream_request)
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
    ipc_key: &str,
    profile: &Profile,
    library: &LibraryBucket,
    downloads: &DownloadsIndex,
    stream: &Stream,
    stream_request: &ResourceRequest,
    meta_request: &ResourceRequest,
) -> Effect {
    let picked_url = download_url(stream, server_url);
    let context = AddContext::new(server_url, ipc_key, profile, meta_request);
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
        .filter_map(Download::video_id)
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
                        post_download::<E>(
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
                    post_download::<E>(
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
            let (download_ids, errors): (Vec<_>, Vec<_>) = results
                .into_iter()
                .flatten()
                .map_ok(|download| download.id)
                .partition_result();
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

async fn post_download<E: Env + 'static>(
    context: &AddContext,
    meta_item: &MetaItem,
    download_url: Url,
    stream: Stream,
    stream_request: ResourceRequest,
) -> Result<Download, EnvError> {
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
            key: format!("subtitles-{index}"),
            url: Some(subtitles.url.to_owned()),
            content: None,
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
        Some(AddDownloadAsset {
            key: key.to_owned(),
            url: Some(url.filter(is_http)?),
            content: None,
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
    let meta_asset = AddDownloadAsset {
        key: "meta".to_owned(),
        url: None,
        content: Some(meta_item.to_owned()),
        lang: None,
        label: None,
        id: None,
    };
    let request = Request::post(context.url.as_str())
        .header(http::header::CONTENT_TYPE, "application/json")
        .body(AddDownloadRequest {
            url: download_url,
            package,
            assets: std::iter::once(meta_asset)
                .chain(artwork_assets)
                .chain(subtitles_assets)
                .collect(),
        })
        .expect("request builder failed");
    E::fetch::<_, Download>(request).await
}

fn is_http(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

fn download_url(stream: &Stream, server_url: &Url) -> Option<Url> {
    let converted = stream.convert(Some(server_url)).ok()?;
    match &converted.source {
        ConvertedStreamSource::Url { url } if url.origin() == server_url.origin() => {
            let mut url = url.to_owned();
            url.query_pairs_mut()
                .append_pair("external", "1")
                .append_pair("download", "1");
            Some(url)
        }
        ConvertedStreamSource::Url { .. } | ConvertedStreamSource::Torrent { .. } => {
            get_download_url(&converted, Some(server_url))
        }
        _ => None,
    }
}
