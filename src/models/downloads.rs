#[cfg(feature = "native-downloads")]
mod packages;
#[cfg(feature = "native-downloads")]
pub use packages::{DownloadPackages, TransferCommand, TransferEvent};

use std::cmp::Reverse;

use itertools::Itertools;
use serde::Serialize;

use crate::{
    models::{common::eq_update, ctx::Ctx},
    runtime::{
        msg::{Internal, Msg},
        Effects, Env, UpdateWithCtx,
    },
    types::{
        downloads::{Download, DownloadsIndex},
        library::{LibraryBucket, LibraryItem},
        profile::{UserId, UID},
        resource::MetaItemPreview,
    },
};

#[derive(Default, Clone, PartialEq, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Downloads {
    pub titles: Vec<DownloadsTitle>,
    pub loaded: bool,
    pub failed: bool,
}

#[derive(Clone, PartialEq, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DownloadsTitle {
    pub meta: Option<MetaItemPreview>,
    pub owner_profile_id: Option<UserId>,
    pub size: u64,
    pub items: Vec<DownloadsItem>,
}

#[derive(Clone, PartialEq, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DownloadsItem {
    pub download: Download,
    pub watched: bool,
    pub playback_progress: f64,
    pub playback_time_left: u64,
}

impl<E: Env + 'static> UpdateWithCtx<E> for Downloads {
    fn update(&mut self, msg: &Msg, ctx: &Ctx) -> Effects {
        match msg {
            Msg::Internal(
                Internal::DownloadsChanged(_)
                | Internal::LibraryChanged(_)
                | Internal::ProfileChanged,
            ) => eq_update(
                &mut self.titles,
                titles(&ctx.downloads, &ctx.library, &ctx.profile.uid()),
            )
            .join(eq_update(&mut self.loaded, ctx.downloads.loaded))
            .join(eq_update(&mut self.failed, ctx.downloads.failed)),
            _ => Effects::none().unchanged(),
        }
    }
}

fn titles(downloads: &DownloadsIndex, library: &LibraryBucket, uid: &UID) -> Vec<DownloadsTitle> {
    downloads
        .visible(uid)
        .into_group_map_by(|download| {
            (
                download.meta_id(),
                download.owner().map(|owner| owner.profile_id.as_ref()),
            )
        })
        .into_iter()
        .map(|((meta_id, owner_profile_id), mut items)| {
            let newest = items
                .iter()
                .max_by_key(|download| download.created_at)
                .copied();
            let library_item = meta_id.and_then(|meta_id| library.items.get(meta_id));
            let meta_item = meta_id.and_then(|id| downloads.meta_item(id));
            let watched = library_item
                .zip(meta_item)
                .map(|(library_item, meta_item)| {
                    library_item.state.watched_bitfield(&meta_item.videos)
                });
            items.sort_by_key(|download| {
                (
                    download
                        .package
                        .as_ref()
                        .and_then(|package| package.video.as_ref())
                        .and_then(|video| video.series_info.as_ref())
                        .map(|series_info| (series_info.season, series_info.episode)),
                    Reverse(download.created_at),
                )
            });
            let items = items
                .into_iter()
                .map(|download| {
                    let video_id = download.video_id().unwrap_or_default();
                    let playing = library_item.filter(|library_item| {
                        library_item.state.video_id.as_deref() == Some(video_id)
                    });
                    DownloadsItem {
                        download: download.to_owned(),
                        watched: match (library_item, &watched) {
                            (Some(library_item), _) if meta_id == Some(video_id) => {
                                library_item.watched()
                            }
                            (_, Some(watched)) => watched.get_video(video_id),
                            _ => false,
                        },
                        playback_progress: playing.map_or(0.0, LibraryItem::progress),
                        playback_time_left: playing
                            .filter(|library_item| library_item.state.time_offset > 0)
                            .map_or(0, |library_item| {
                                library_item
                                    .state
                                    .duration
                                    .saturating_sub(library_item.state.time_offset)
                            }),
                    }
                })
                .collect::<Vec<_>>();
            (
                (
                    meta_id.is_none(),
                    Reverse(newest.and_then(|download| download.created_at)),
                    meta_id,
                    owner_profile_id,
                ),
                DownloadsTitle {
                    meta: newest
                        .and_then(|download| download.package.as_ref())
                        .map(|package| package.meta.to_owned()),
                    owner_profile_id: newest
                        .and_then(Download::owner)
                        .map(|owner| owner.profile_id.clone()),
                    size: items.iter().map(|item| item.download.total).sum(),
                    items,
                },
            )
        })
        .sorted_by(|(a, _), (b, _)| a.cmp(b))
        .map(|(_, title)| title)
        .collect()
}
