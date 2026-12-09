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
        addon::{AggrRequest, ExtraExt, ResourcePath, ResourceRequest},
        downloads::{
            downloader_url, AddDownloadAsset, AddDownloadRequest, Download, DownloadOwner,
            DownloadPackage, DownloadStatus, DownloadsIndex, DownloadsResponse,
        },
        profile::Profile,
        resource::{get_download_url, MetaItem, Stream, Subtitles},
        streams::ConvertedStreamSource,
    },
};

pub fn update_downloads<E: Env + 'static>(
    downloads: &mut DownloadsIndex,
    profile: &Profile,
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
                ActionDownloads::Add { .. } => Effects::none().unchanged(),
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
                    Effects::one(update_download::<E>(server_url, ipc_key, "remove", id))
                        .unchanged()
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
        Msg::Internal(Internal::DownloadsUpdateResult(..)) => {
            refresh_effects::<E>(downloads, server_url)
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
    if downloads.items == items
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
    let url = downloader_url(server_url, ipc_key, route, &[("id", id)]);
    let request = Request::get(url.as_str())
        .body(())
        .expect("request builder failed");
    let id = id.to_owned();
    EffectFuture::Concurrent(
        E::fetch::<_, serde_json::Value>(request)
            .map(move |result| {
                Msg::Internal(Internal::DownloadsUpdateResult(id, result.map(|_| ())))
            })
            .boxed_env(),
    )
    .into()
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
    let url = downloader_url(server_url, ipc_key, "add", &[]);
    let addons = profile.addons.to_owned();
    let owner = profile.auth.as_ref().map(|auth| DownloadOwner {
        profile_id: auth.user.id.clone(),
        account_id: auth
            .user
            .parent_id
            .clone()
            .unwrap_or_else(|| auth.user.id.clone()),
    });
    let languages = [
        &profile.settings.subtitles_language,
        &profile.settings.secondary_subtitles_language,
    ]
    .into_iter()
    .flatten()
    .cloned()
    .unique()
    .collect::<Vec<_>>();
    let stream = stream.to_owned();
    let stream_request = stream_request.to_owned();
    let meta_request = meta_request.to_owned();
    EffectFuture::Concurrent(
        async move {
            let download_url = download_url
                .ok_or_else(|| EnvError::Other("Stream cannot be downloaded".to_owned()))?;
            let meta_response = E::addon_transport(&meta_request.base).resource(&meta_request.path);
            let mut meta_item = MetaItem::try_from(meta_response.await?)
                .map_err(|_| EnvError::Other("Meta response is not a meta item".to_owned()))?;
            meta_item
                .videos
                .iter_mut()
                .for_each(|video| video.streams.clear());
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
                .plan(&addons)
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
                .collect::<Vec<_>>();
            let subtitles_assets = languages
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
                    url: Some(url?),
                    content: None,
                    lang: None,
                    label: None,
                    id: None,
                })
            });

            let package = DownloadPackage {
                meta_request,
                stream_request,
                stream,
                meta: meta_item.preview.to_owned(),
                video,
                owner,
            };
            let meta_asset = AddDownloadAsset {
                key: "meta".to_owned(),
                url: None,
                content: Some(meta_item),
                lang: None,
                label: None,
                id: None,
            };
            let request = Request::post(url.as_str())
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
            E::fetch::<_, Download>(request).await.map(|_| ())
        }
        .map(move |result| Msg::Internal(Internal::DownloadsAddResult(result_download_url, result)))
        .boxed_env(),
    )
    .into()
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
