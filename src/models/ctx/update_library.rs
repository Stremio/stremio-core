use std::{
    collections::{HashMap, HashSet},
    marker::PhantomData,
};

use chrono::{DateTime, Duration, Utc};
use futures::{
    future::{self, Either},
    FutureExt, TryFutureExt,
};

use crate::{
    constants::{
        LIBRARY_COLLECTION_NAME, LIBRARY_FULL_SYNC_INTERVAL_HOURS, LIBRARY_RECENT_COUNT,
        LIBRARY_RECENT_STORAGE_KEY, LIBRARY_STORAGE_KEY, LIBRARY_SYNC_SINCE_MARGIN_DAYS,
    },
    models::{
        common::{
            addon_events_effects, item_watched_event_path, library_event_path, LibraryEventAction,
        },
        ctx::{CtxError, CtxStatus, OtherError},
    },
    runtime::{
        msg::{Action, ActionCtx, CtxAuthResponse, Event, Internal, Msg},
        Effect, EffectFuture, Effects, Env, EnvFutureExt,
    },
    types::{
        api::{
            fetch_api, APIResult, DatastoreCommand, DatastoreRequest, LibraryItemModified,
            LibraryItemsResponse, SuccessResponse,
        },
        library::{LibraryBucket, LibraryBucketSliceRef, LibraryItem},
        profile::{AuthKey, Profile, UserId, UID},
    },
};

/// The last time the library synced with the API without any differences.
///
/// Everything modified before it was already in sync, so the next sync only needs to compare
/// the items modified since (minus [`LIBRARY_SYNC_SINCE_MARGIN_DAYS`]), on both sides: the
/// API lists only those, and only those local items are candidates for a push. Without the
/// local filter, every item missing from the shorter list would be pushed back again.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LibrarySyncWatermark {
    pub uid: UID,
    pub synced_at: DateTime<Utc>,
    /// The last clean full sync; see [`LIBRARY_FULL_SYNC_INTERVAL_HOURS`]
    pub full_synced_at: DateTime<Utc>,
}

pub fn update_library<E: Env + 'static>(
    library: &mut LibraryBucket,
    sync_watermark: &mut Option<LibrarySyncWatermark>,
    profile: &Profile,
    status: &CtxStatus,
    msg: &Msg,
) -> Effects {
    let auth_key = profile.auth_key();
    match msg {
        Msg::Internal(Internal::Logout(_)) => reset_library(library, sync_watermark, None, vec![]),
        Msg::Internal(Internal::ProfileSwitched { auth, .. }) => {
            let reset_effects = if library.uid.as_ref() == Some(&auth.user.id) {
                Effects::none().unchanged()
            } else {
                reset_library(
                    library,
                    sync_watermark,
                    Some(auth.user.id.to_owned()),
                    vec![],
                )
            };
            let sync_effects =
                Effects::one(plan_sync_with_api::<E>(library, sync_watermark, &auth.key))
                    .unchanged();
            reset_effects.join(sync_effects)
        }
        Msg::Internal(Internal::ActiveProfileDataImported) => match auth_key {
            Some(auth_key) => {
                // The import keeps the source account's mtimes, which can be older than the
                // watermark, so only a full listing shows the imported items
                *sync_watermark = None;
                Effects::one(plan_sync_with_api::<E>(library, sync_watermark, auth_key)).unchanged()
            }
            _ => Effects::none().unchanged(),
        },
        Msg::Action(Action::Ctx(ActionCtx::AddToLibrary(meta_preview))) => {
            let prev_library_item = library.items.get(&meta_preview.id);
            let addon_events = match prev_library_item {
                Some(library_item) if !library_item.removed => Effects::none().unchanged(),
                _ => addon_events_effects::<E>(
                    &profile.addons,
                    vec![library_event_path(
                        &meta_preview.r#type,
                        &meta_preview.id,
                        LibraryEventAction::LibraryAdd,
                        None,
                    )],
                ),
            };
            let mut library_item = match prev_library_item {
                Some(library_item) => LibraryItem::from((meta_preview, library_item)),
                _ => LibraryItem::from((meta_preview, PhantomData::<E>)),
            };
            library_item.removed = false;
            library_item.temp = false;
            Effects::msg(Msg::Internal(Internal::UpdateLibraryItem(library_item)))
                .join(Effects::msg(Msg::Event(Event::LibraryItemAdded {
                    id: meta_preview.id.to_owned(),
                })))
                .join(addon_events)
                .unchanged()
        }
        Msg::Action(Action::Ctx(ActionCtx::RemoveFromLibrary(id))) => match library.items.get(id) {
            Some(library_item) => {
                let addon_events = if library_item.removed {
                    Effects::none().unchanged()
                } else {
                    addon_events_effects::<E>(
                        &profile.addons,
                        vec![library_event_path(
                            &library_item.r#type,
                            &library_item.id,
                            LibraryEventAction::LibraryRemove,
                            None,
                        )],
                    )
                };
                let mut library_item = library_item.to_owned();
                library_item.removed = true;
                library_item.temp = false;

                // Dismiss any notification for the LibraryItem
                // whether no_notifs is enabled or not, we do not care.
                // we will dismiss the notifs. and remove the item from CW.
                let notifications_effects = Effects::msg(Msg::Internal(
                    Internal::DismissNotificationItem(id.to_owned()),
                ))
                .unchanged();

                Effects::msg(Msg::Internal(Internal::UpdateLibraryItem(library_item)))
                    .join(notifications_effects)
                    .join(Effects::msg(Msg::Event(Event::LibraryItemRemoved {
                        id: id.to_owned(),
                    })))
                    .join(addon_events)
                    .unchanged()
            }
            _ => Effects::msg(Msg::Event(Event::Error {
                error: CtxError::from(OtherError::LibraryItemNotFound),
                source: Box::new(Event::LibraryItemRemoved { id: id.to_owned() }),
            }))
            .unchanged(),
        },
        Msg::Action(Action::Ctx(ActionCtx::RewindLibraryItem(id))) => match library.items.get(id) {
            Some(library_item) => {
                let mut library_item = library_item.to_owned();
                library_item.state.time_offset = 0;
                if library_item.is_live() {
                    library_item.state.last_watched = None;
                }

                Effects::msg(Msg::Internal(Internal::UpdateLibraryItem(library_item)))
                    .join(Effects::msg(Msg::Event(Event::LibraryItemRewinded {
                        id: id.to_owned(),
                    })))
                    .unchanged()
            }
            _ => Effects::msg(Msg::Event(Event::Error {
                error: CtxError::from(OtherError::LibraryItemNotFound),
                source: Box::new(Event::LibraryItemRewinded { id: id.to_owned() }),
            }))
            .unchanged(),
        },
        Msg::Action(Action::Ctx(ActionCtx::ToggleLibraryItemNotifications(id, state))) => {
            match library.items.get(id) {
                Some(library_item) => {
                    let mut library_item = library_item.to_owned();
                    library_item.state.no_notif = *state;

                    // if we have `no_notif` set to `true` (we don't want notifications for the LibraryItem)
                    // we want to dismiss any notifications for the LibraryItem that exist
                    let notifications_effects = if library_item.state.no_notif {
                        Effects::msg(Msg::Internal(Internal::DismissNotificationItem(
                            id.to_owned(),
                        )))
                        .unchanged()
                    } else {
                        Effects::none().unchanged()
                    };

                    Effects::msg(Msg::Internal(Internal::UpdateLibraryItem(library_item)))
                        .join(Effects::msg(Msg::Event(
                            Event::LibraryItemNotificationsToggled { id: id.to_owned() },
                        )))
                        .join(notifications_effects)
                        .unchanged()
                }
                _ => Effects::msg(Msg::Event(Event::Error {
                    error: CtxError::from(OtherError::LibraryItemNotFound),
                    source: Box::new(Event::LibraryItemNotificationsToggled { id: id.to_owned() }),
                }))
                .unchanged(),
            }
        }
        Msg::Action(Action::Ctx(ActionCtx::SyncLibraryWithAPI)) => match auth_key {
            Some(auth_key) => {
                Effects::one(plan_sync_with_api::<E>(library, sync_watermark, auth_key)).unchanged()
            }
            _ => Effects::msg(Msg::Event(Event::Error {
                error: CtxError::from(OtherError::UserNotLoggedIn),
                source: Box::new(Event::LibrarySyncWithAPIPlanned {
                    uid: profile.uid(),
                    plan: Default::default(),
                }),
            }))
            .unchanged(),
        },
        Msg::Action(Action::Ctx(ActionCtx::LibraryItemMarkAsWatched { id, is_watched })) => {
            match library.items.get(id) {
                Some(library_item) => {
                    let mut library_item = library_item.to_owned();
                    library_item.mark_as_watched::<E>(*is_watched);
                    let addon_events = addon_events_effects::<E>(
                        &profile.addons,
                        vec![item_watched_event_path(&library_item, *is_watched)],
                    );
                    Effects::msg(Msg::Internal(Internal::UpdateLibraryItem(library_item)))
                        .unchanged()
                        .join(addon_events)
                }
                _ => Effects::none().unchanged(),
            }
        }
        Msg::Action(Action::Ctx(ActionCtx::MetaItemMarkAsWatched {
            meta_item,
            is_watched,
        })) => {
            let mut library_item = match library.items.get(&meta_item.id) {
                Some(library_item) => library_item.to_owned(),
                _ if *is_watched => LibraryItem::from((meta_item, PhantomData::<E>)),
                _ => return Effects::none().unchanged(),
            };
            library_item.mark_as_watched::<E>(*is_watched);
            let addon_events = addon_events_effects::<E>(
                &profile.addons,
                vec![item_watched_event_path(&library_item, *is_watched)],
            );
            Effects::msg(Msg::Internal(Internal::UpdateLibraryItem(library_item)))
                .unchanged()
                .join(addon_events)
        }
        Msg::Internal(Internal::UpdateLibraryItem(library_item))
            if library
                .items
                .get(&library_item.id)
                .map(|prev_library_item| !library_item.eq_no_mtime(prev_library_item))
                .unwrap_or(true) =>
        {
            let mut library_item = library_item.to_owned();
            library_item.mtime = E::now();

            // Same rule as the full sync (`plan_sync_with_api`): items that are never synced,
            // e.g. `other` (local files and torrents played via the streaming server),
            // are kept locally only and must not be pushed on every update either.
            let push_to_api_effects = match auth_key {
                Some(auth_key) if library_item.should_sync::<E>() => Effects::one(
                    push_items_to_api::<E>(vec![library_item.to_owned()], auth_key),
                )
                .unchanged(),
                _ => Effects::none().unchanged(),
            };

            let push_to_storage_effects = Effects::one(update_and_push_items_to_storage::<E>(
                library,
                vec![library_item],
            ));

            push_to_api_effects
                .join(push_to_storage_effects)
                .join(Effects::msg(Msg::Internal(Internal::LibraryChanged(true))))
        }
        Msg::Internal(Internal::LibraryChanged(persisted)) if !persisted => {
            Effects::one(push_library_to_storage::<E>(library)).unchanged()
        }
        Msg::Internal(Internal::CtxAuthResult(auth_request, result)) => match (status, result) {
            (
                CtxStatus::Loading(loading_auth_request),
                Ok(CtxAuthResponse {
                    auth,
                    library_items_result,
                    ..
                }),
            ) if loading_auth_request == auth_request => {
                let items = library_items_result.to_owned().unwrap_or_default();
                reset_library(
                    library,
                    sync_watermark,
                    Some(auth.user.id.to_owned()),
                    items,
                )
            }
            _ => Effects::none().unchanged(),
        },
        Msg::Internal(Internal::LibrarySyncPlanResult(
            DatastoreRequest {
                auth_key: loading_auth_key,
                command,
                ..
            },
            result,
        )) if Some(loading_auth_key) == auth_key => match result {
            Ok((pull_ids, push_ids)) => {
                // Advance only after a sync with nothing to do: then everything modified so far
                // is known to be in sync. After a sync with pushes or pulls, the next sync
                // compares the same range again, which also covers a push or pull that failed.
                if pull_ids.is_empty() && push_ids.is_empty() {
                    let now = E::now();
                    match (command, sync_watermark.as_mut()) {
                        (DatastoreCommand::Meta { since: Some(_) }, Some(watermark))
                            if watermark.uid == library.uid =>
                        {
                            watermark.synced_at = now;
                        }
                        (DatastoreCommand::Meta { since: None }, _) => {
                            *sync_watermark = Some(LibrarySyncWatermark {
                                uid: library.uid.to_owned(),
                                synced_at: now,
                                full_synced_at: now,
                            });
                        }
                        _ => {}
                    }
                }
                let mut seen_push_ids = HashSet::<&str>::new();
                let push_items = push_ids
                    .iter()
                    .filter(|push_id| seen_push_ids.insert(push_id.as_str()))
                    .filter_map(|push_id| library.items.get(push_id))
                    .cloned()
                    .collect::<Vec<_>>();
                let push_items_to_api_effects = if push_items.is_empty() {
                    Effects::none().unchanged()
                } else {
                    Effects::one(push_items_to_api::<E>(push_items, loading_auth_key)).unchanged()
                };
                let pull_items_from_api_effects = if pull_ids.is_empty() {
                    Effects::none().unchanged()
                } else {
                    Effects::one(pull_items_from_api::<E>(
                        pull_ids.to_owned(),
                        loading_auth_key,
                    ))
                    .unchanged()
                };
                Effects::msg(Msg::Event(Event::LibrarySyncWithAPIPlanned {
                    uid: profile.uid(),
                    plan: (pull_ids.to_owned(), push_ids.to_owned()),
                }))
                .join(push_items_to_api_effects)
                .join(pull_items_from_api_effects)
                .unchanged()
            }
            Err(error) => Effects::msg(Msg::Event(Event::Error {
                error: error.to_owned(),
                source: Box::new(Event::LibrarySyncWithAPIPlanned {
                    uid: profile.uid(),
                    plan: Default::default(),
                }),
            }))
            .unchanged(),
        },
        Msg::Internal(Internal::LibraryPullResult(
            DatastoreRequest {
                auth_key: loading_auth_key,
                command: DatastoreCommand::Get { ids, .. },
                ..
            },
            result,
        )) if Some(loading_auth_key) == auth_key => match result {
            Ok(items) => {
                // send an event that the missing library is now present
                let pulled_events_effects = Effects::msg(Msg::Event(Event::UserLibraryMissing {
                    library_missing: false,
                }))
                .unchanged();

                let pulled_events_effects = pulled_events_effects
                    .join(
                        Effects::msg(Msg::Event(Event::LibraryItemsPulledFromAPI {
                            ids: ids.to_owned(),
                        }))
                        .unchanged(),
                    )
                    .join(Effects::msg(Msg::Internal(Internal::PullNotifications)).unchanged());

                if should_update_library_with_items(library, items) {
                    pulled_events_effects
                        .join(Effects::one(update_and_push_items_to_storage::<E>(
                            library,
                            items.to_owned(),
                        )))
                        .join(Effects::msg(Msg::Internal(Internal::LibraryChanged(true))))
                } else {
                    pulled_events_effects
                }
            }
            Err(error) => Effects::msg(Msg::Event(Event::Error {
                error: error.to_owned(),
                source: Box::new(Event::LibraryItemsPulledFromAPI {
                    ids: ids.to_owned(),
                }),
            }))
            .unchanged(),
        },
        _ => Effects::none().unchanged(),
    }
}

/// Replaces the library and drops the sync watermark: whatever the watermark covered (even
/// for the same user, e.g. after switching profile A -> B -> A) is no longer in the library,
/// so the next sync must list everything.
fn reset_library(
    library: &mut LibraryBucket,
    sync_watermark: &mut Option<LibrarySyncWatermark>,
    uid: Option<UserId>,
    items: Vec<LibraryItem>,
) -> Effects {
    *sync_watermark = None;
    let next_library = LibraryBucket::new(uid, items);
    if *library != next_library {
        *library = next_library;
        Effects::msg(Msg::Internal(Internal::LibraryChanged(false)))
    } else {
        Effects::none().unchanged()
    }
}

fn should_update_library_with_items(library: &LibraryBucket, items: &[LibraryItem]) -> bool {
    items.iter().any(|item| match library.items.get(&item.id) {
        Some(current_item) => item.mtime >= current_item.mtime && item != current_item,
        None => true,
    })
}

fn update_and_push_items_to_storage<E: Env + 'static>(
    library: &mut LibraryBucket,
    items: Vec<LibraryItem>,
) -> Effect {
    let ids = items
        .iter()
        .map(|item| &item.id)
        .cloned()
        .collect::<Vec<_>>();
    let are_items_in_recent = library.are_ids_in_recent(&ids);
    library.merge_items(items);
    let push_to_storage_future = if library.items.len() <= LIBRARY_RECENT_COUNT {
        Either::Left(
            future::try_join_all(vec![
                E::set_storage(LIBRARY_RECENT_STORAGE_KEY, Some(&library)),
                E::set_storage::<()>(LIBRARY_STORAGE_KEY, None),
            ])
            .map_ok(|_| ()),
        )
    } else if are_items_in_recent {
        Either::Right(Either::Left(E::set_storage(
            LIBRARY_RECENT_STORAGE_KEY,
            Some(&LibraryBucketSliceRef {
                uid: &library.uid,
                items: &library.recent_items(),
            }),
        )))
    } else {
        let (recent_items, other_items) = library.split_items_by_recent();
        Either::Right(Either::Right(
            future::try_join_all(vec![
                E::set_storage(
                    LIBRARY_RECENT_STORAGE_KEY,
                    Some(&LibraryBucketSliceRef {
                        uid: &library.uid,
                        items: &recent_items,
                    }),
                ),
                E::set_storage(
                    LIBRARY_STORAGE_KEY,
                    Some(&LibraryBucketSliceRef {
                        uid: &library.uid,
                        items: &other_items,
                    }),
                ),
            ])
            .map_ok(|_| ()),
        ))
    };
    EffectFuture::Sequential(
        push_to_storage_future
            .map(move |result| match result {
                Ok(_) => Msg::Event(Event::LibraryItemsPushedToStorage { ids }),
                Err(error) => Msg::Event(Event::Error {
                    error: CtxError::from(error),
                    source: Box::new(Event::LibraryItemsPushedToStorage { ids }),
                }),
            })
            .boxed_env(),
    )
    .into()
}

fn push_library_to_storage<E: Env + 'static>(library: &LibraryBucket) -> Effect {
    let ids = library.items.keys().cloned().collect();
    let (recent_items, other_items) = library.split_items_by_recent();
    EffectFuture::Sequential(
        future::try_join_all(vec![
            E::set_storage(
                LIBRARY_RECENT_STORAGE_KEY,
                Some(&LibraryBucketSliceRef {
                    uid: &library.uid,
                    items: &recent_items,
                }),
            ),
            E::set_storage(
                LIBRARY_STORAGE_KEY,
                Some(&LibraryBucketSliceRef {
                    uid: &library.uid,
                    items: &other_items,
                }),
            ),
        ])
        .map(move |result| match result {
            Ok(_) => Msg::Event(Event::LibraryItemsPushedToStorage { ids }),
            Err(error) => Msg::Event(Event::Error {
                error: CtxError::from(error),
                source: Box::new(Event::LibraryItemsPushedToStorage { ids }),
            }),
        })
        .boxed_env(),
    )
    .into()
}

fn push_items_to_api<E: Env + 'static>(items: Vec<LibraryItem>, auth_key: &AuthKey) -> Effect {
    let ids = items.iter().map(|item| &item.id).cloned().collect();
    EffectFuture::Concurrent(
        fetch_api::<E, _, _, SuccessResponse>(&DatastoreRequest {
            auth_key: auth_key.to_owned(),
            collection: LIBRARY_COLLECTION_NAME.to_owned(),
            command: DatastoreCommand::Put { changes: items },
        })
        .map_err(CtxError::from)
        .and_then(|result| match result {
            APIResult::Ok(result) => future::ok(result),
            APIResult::Err(error) => future::err(CtxError::from(error)),
        })
        .map(move |result| match result {
            Ok(_) => Msg::Event(Event::LibraryItemsPushedToAPI { ids }),
            Err(error) => Msg::Event(Event::Error {
                error,
                source: Box::new(Event::LibraryItemsPushedToAPI { ids }),
            }),
        })
        .boxed_env(),
    )
    .into()
}

fn pull_items_from_api<E: Env + 'static>(ids: Vec<String>, auth_key: &AuthKey) -> Effect {
    let request = DatastoreRequest {
        auth_key: auth_key.to_owned(),
        collection: LIBRARY_COLLECTION_NAME.to_owned(),
        command: DatastoreCommand::Get { ids, all: false },
    };
    EffectFuture::Concurrent(
        fetch_api::<E, _, _, LibraryItemsResponse>(&request)
            .map_err(CtxError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => future::ok(result.0),
                APIResult::Err(error) => future::err(CtxError::from(error)),
            })
            .map(move |result| Msg::Internal(Internal::LibraryPullResult(request, result)))
            .boxed_env(),
    )
    .into()
}

fn plan_sync_with_api<E: Env + 'static>(
    library: &LibraryBucket,
    sync_watermark: &Option<LibrarySyncWatermark>,
    auth_key: &AuthKey,
) -> Effect {
    // Whole milliseconds, the precision the API compares with
    let since = sync_watermark
        .as_ref()
        .filter(|watermark| {
            watermark.uid == library.uid
                && E::now() - watermark.full_synced_at
                    < Duration::hours(LIBRARY_FULL_SYNC_INTERVAL_HOURS)
        })
        .map(|watermark| watermark.synced_at - Duration::days(LIBRARY_SYNC_SINCE_MARGIN_DAYS))
        .and_then(|since| DateTime::<Utc>::from_timestamp_millis(since.timestamp_millis()));
    let local_mtimes = library
        .items
        .iter()
        .map(|(id, item)| {
            (
                id.to_owned(),
                (
                    item.mtime.to_owned(),
                    // The API lists only the items modified after `since`, so only those local
                    // items can be pushed: the older ones were in sync at the watermark, and
                    // their absence from the list doesn't mean the API lacks them.
                    item.should_sync::<E>() && since.is_none_or(|since| item.mtime > since),
                ),
            )
        })
        .collect::<HashMap<_, _>>();
    let request = DatastoreRequest {
        auth_key: auth_key.to_owned(),
        collection: LIBRARY_COLLECTION_NAME.to_owned(),
        command: DatastoreCommand::Meta { since },
    };
    EffectFuture::Concurrent(
        fetch_api::<E, _, _, Vec<LibraryItemModified>>(&request)
            .map_err(CtxError::from)
            .and_then(|result| match result {
                APIResult::Ok(result) => future::ok(result),
                APIResult::Err(error) => future::err(CtxError::from(error)),
            })
            .map_ok(|remote_mtimes| {
                remote_mtimes
                    .into_iter()
                    .map(|LibraryItemModified(id, mtime)| (id, mtime))
                    .collect::<HashMap<_, _>>()
            })
            .map_ok(move |remote_mtimes| {
                let pull_ids = remote_mtimes
                    .iter()
                    .filter(|(id, remote_mtime)| {
                        local_mtimes.get(*id).is_none_or(|(local_mtime, _)| {
                            local_mtime.timestamp() < remote_mtime.timestamp()
                        })
                    })
                    .map(|(id, _)| id)
                    .cloned()
                    .collect();
                let push_ids = local_mtimes
                    .iter()
                    .filter(|(id, (local_mtime, should_sync))| {
                        *should_sync
                            && remote_mtimes.get(*id).is_none_or(|remote_mtime| {
                                remote_mtime.timestamp() < local_mtime.timestamp()
                            })
                    })
                    .map(|(id, _)| id)
                    .cloned()
                    .collect();
                (pull_ids, push_ids)
            })
            .map(move |result| Msg::Internal(Internal::LibrarySyncPlanResult(request, result)))
            .boxed_env(),
    )
    .into()
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone, Utc};

    use crate::models::ctx::CtxStatus;
    use crate::runtime::msg::{Internal, Msg};
    use crate::types::api::{DatastoreCommand, DatastoreRequest};
    use crate::types::library::{LibraryBucket, LibraryItem};
    use crate::types::profile::{Auth, AuthKey, GDPRConsent, Profile, User};

    use super::{should_update_library_with_items, update_library};

    fn library_item(id: &str) -> LibraryItem {
        LibraryItem {
            id: id.to_owned(),
            r#type: "series".to_owned(),
            name: "name".to_owned(),
            poster: None,
            poster_shape: Default::default(),
            removed: false,
            temp: false,
            ctime: Some(Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap()),
            mtime: Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
            state: Default::default(),
            behavior_hints: Default::default(),
        }
    }

    #[test]
    fn should_update_library_with_items_only_when_merge_changes_library() {
        let item = library_item("id");
        let library = LibraryBucket::new(None, vec![item.to_owned()]);

        assert!(!should_update_library_with_items(
            &library,
            &[item.to_owned()]
        ));

        let mut newer_item = item.to_owned();
        newer_item.name = "updated".to_owned();
        newer_item.mtime = Utc.with_ymd_and_hms(2020, 1, 2, 0, 0, 0).unwrap();
        assert!(should_update_library_with_items(&library, &[newer_item]));

        let mut older_item = item.to_owned();
        older_item.name = "older".to_owned();
        older_item.mtime = Utc.with_ymd_and_hms(2019, 12, 31, 0, 0, 0).unwrap();
        assert!(!should_update_library_with_items(&library, &[older_item]));

        assert!(should_update_library_with_items(
            &library,
            &[library_item("missing")]
        ));
    }

    #[test]
    fn library_pull_result_is_unchanged_when_items_match() {
        let item = library_item("id");
        let auth_key = AuthKey("auth_key".to_owned());
        let profile = Profile {
            auth: Some(Auth {
                key: auth_key.to_owned(),
                user: User {
                    id: "user_id".into(),
                    email: "user_email".to_owned(),
                    last_modified: Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
                    date_registered: Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
                    gdpr_consent: GDPRConsent {
                        tos: true,
                        privacy: true,
                        marketing: true,
                        from: Some("tests".to_owned()),
                    },
                    ..Default::default()
                },
            }),
            ..Default::default()
        };
        let request = DatastoreRequest {
            auth_key,
            collection: "libraryItem".to_owned(),
            command: DatastoreCommand::Get {
                ids: vec!["id".to_owned()],
                all: false,
            },
        };
        let msg = Msg::Internal(Internal::LibraryPullResult(
            request,
            Ok(vec![item.to_owned()]),
        ));
        let mut library = LibraryBucket::new(Some("user_id".into()), vec![item]);

        let effects = update_library::<crate::unit_tests::TestEnv>(
            &mut library,
            &mut None,
            &profile,
            &CtxStatus::Ready,
            &msg,
        );

        assert!(!effects.has_changed);
    }
}
