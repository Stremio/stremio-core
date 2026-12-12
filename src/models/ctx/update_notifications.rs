use std::collections::HashMap;

use chrono::Duration;
use futures::FutureExt;
use lazysort::SortedBy;
use once_cell::sync::Lazy;
use tracing::trace;

use crate::{
    constants::{LAST_VIDEOS_IDS_EXTRA_PROP, NOTIFICATIONS_STORAGE_KEY, NOTIFICATION_ITEMS_COUNT},
    models::{
        common::{
            eq_update, resources_update_with_vector_content, Loadable, ResourceLoadable,
            ResourcesAction,
        },
        ctx::{CtxError, CtxStatus},
    },
    runtime::{
        msg::{Action, ActionCtx, Event, Internal, Msg},
        Effect, EffectFuture, Effects, Env, EnvFutureExt,
    },
    types::{
        addon::{AggrRequest, ExtraType},
        library::LibraryBucket,
        notifications::{NotificationItem, NotificationsBucket},
        profile::{Profile, UserId},
        resource::{MetaItem, MetaItemId, VideoId},
    },
};

static REQUEST_LAST_VIDEOS_EVERY: Lazy<Duration> = Lazy::new(|| Duration::hours(6));

pub fn update_notifications<E: Env + 'static>(
    notifications: &mut NotificationsBucket,
    notification_catalogs: &mut Vec<ResourceLoadable<Vec<MetaItem>>>,
    profile: &Profile,
    library: &LibraryBucket,
    status: &CtxStatus,
    msg: &Msg,
) -> Effects {
    match msg {
        Msg::Action(Action::Ctx(ActionCtx::PullNotifications)) => {
            Effects::msg(Msg::Internal(Internal::PullNotifications)).unchanged()
        }
        Msg::Internal(Internal::PullNotifications) => {
            let (reason, should_make_request) = match notifications.last_updated {
                Some(last_updated) if last_updated + *REQUEST_LAST_VIDEOS_EVERY <= E::now() => (
                    format!(
                        "`true` since {last_updated} + {hours} hours <= {now}",
                        hours = REQUEST_LAST_VIDEOS_EVERY.num_hours(),
                        now = E::now()
                    ),
                    true,
                ),
                None => ("`true` since last updated is `None`".to_string(), true),
                Some(last_updated) => (
                    format!(
                        "`false` since {last_updated} + {hours} hours > {now}",
                        hours = REQUEST_LAST_VIDEOS_EVERY.num_hours(),
                        now = E::now()
                    ),
                    false,
                ),
            };

            tracing::debug!(
                name = "Notifications",
                reason = reason,
                last_updated = notifications.last_updated.as_ref().map(ToString::to_string),
                hours = REQUEST_LAST_VIDEOS_EVERY.num_hours(),
                "Should last-videos addon resource be called? {should_make_request}"
            );

            let sorted_library_items_id_types = library
                .items
                .values()
                .filter(|library_item| library_item.should_pull_notifications())
                .sorted_by(|a, b| b.mtime.cmp(&a.mtime))
                .map(|library_item| (library_item.id.to_owned(), library_item.r#type.to_owned()))
                .collect::<Vec<_>>();

            let notifications_catalog_resource_effects =
                if !sorted_library_items_id_types.is_empty() && should_make_request {
                    trace!(
                        "Sorted by `mtime` LibraryItem id and type: {:?}",
                        sorted_library_items_id_types
                    );
                    let catalog_resource_effects = resources_update_with_vector_content::<E, _>(
                        notification_catalogs,
                        // force the making of a requests every time PullNotifications is called.
                        ResourcesAction::force_request(
                            &AggrRequest::CatalogsFiltered(vec![ExtraType::Ids {
                                extra_name: LAST_VIDEOS_IDS_EXTRA_PROP.name.to_owned(),
                                id_types: sorted_library_items_id_types,
                                limit: Some(NOTIFICATION_ITEMS_COUNT),
                            }]),
                            &profile.addons,
                        ),
                    );

                    notifications.last_updated = Some(E::now());

                    catalog_resource_effects
                } else {
                    Effects::none().unchanged()
                };

            // first update the notification items
            let notification_items_effects = update_notification_items::<E>(
                &mut notifications.items,
                notification_catalogs,
                library,
            );

            // because notifications are getting loaded by forcing new requests
            // we do not trigger a `NotificationsChanged` as the addons should return results first.
            notifications_catalog_resource_effects
                .join(notification_items_effects)
                .unchanged()
        }
        Msg::Action(Action::Ctx(ActionCtx::DismissNotificationItem(id))) => Effects::msg(
            Msg::Internal(Internal::DismissNotificationItem(id.to_owned())),
        )
        .unchanged(),
        Msg::Internal(Internal::Logout(_)) => {
            reset_notifications::<E>(notifications, notification_catalogs, None)
        }
        Msg::Internal(Internal::ProfileSwitched { auth, .. }) => {
            if notifications.uid.as_ref() == Some(&auth.user.id) {
                Effects::none().unchanged()
            } else {
                reset_notifications::<E>(
                    notifications,
                    notification_catalogs,
                    Some(auth.user.id.to_owned()),
                )
            }
        }
        Msg::Internal(Internal::CtxAuthResult(auth_request, result)) => match (status, result) {
            (CtxStatus::Loading(loading_auth_request), Ok(_))
                if loading_auth_request == auth_request =>
            {
                reset_notifications::<E>(notifications, notification_catalogs, profile.uid())
                    .join(Effects::msg(Msg::Internal(Internal::PullNotifications)).unchanged())
            }
            _ => Effects::none().unchanged(),
        },
        Msg::Internal(Internal::ResourceRequestResult(request, result)) => {
            let notification_catalogs_effects = resources_update_with_vector_content::<E, _>(
                notification_catalogs,
                ResourcesAction::ResourceRequestResult { request, result },
            );
            let notification_items_effects = if notification_catalogs_effects.has_changed {
                update_notification_items::<E>(
                    &mut notifications.items,
                    notification_catalogs,
                    library,
                )
            } else {
                Effects::none().unchanged()
            };

            notification_catalogs_effects.join(notifications_changed(notification_items_effects))
        }
        // Playback and watched-state changes can change the count immediately.
        // Removal and disabling notifications have their own dismissal effect.
        Msg::Internal(Internal::UpdateLibraryItem(item)) if item.should_pull_notifications() => {
            notifications_changed(update_notification_items::<E>(
                &mut notifications.items,
                notification_catalogs,
                library,
            ))
        }
        Msg::Internal(Internal::DismissNotificationItem(id)) => {
            dismiss_notification_item::<E>(library, notifications, id)
        }
        Msg::Internal(Internal::NotificationsChanged) => {
            Effects::one(push_notifications_to_storage::<E>(notifications)).unchanged()
        }
        _ => Effects::none().unchanged(),
    }
}

fn notifications_changed(effects: Effects) -> Effects {
    if effects.has_changed {
        effects.join(Effects::msg(Msg::Internal(Internal::NotificationsChanged)))
    } else {
        effects
    }
}

fn update_notification_items<E: Env + 'static>(
    notification_items: &mut HashMap<MetaItemId, HashMap<VideoId, NotificationItem>>,
    notification_catalogs: &[ResourceLoadable<Vec<MetaItem>>],
    library: &LibraryBucket,
) -> Effects {
    let now = E::now();
    let mut catalog_items = HashMap::new();
    for meta in notification_catalogs
        .iter()
        .filter_map(|catalog| catalog.content.as_ref().and_then(Loadable::ready))
        .flatten()
        .filter(|meta| !meta.videos.is_empty())
    {
        catalog_items
            .entry(meta.preview.id.as_str())
            .or_insert(meta);
    }

    let mut next_notification_items = HashMap::new();
    for (meta_id, item) in &library.items {
        if !item.should_pull_notifications() {
            continue;
        }
        let state = &item.state;
        let watched_anchor = state
            .watched
            .as_ref()
            .and_then(|field| field.watched_anchor());
        let eligible = |released| {
            released <= now
                && state
                    .notifications_dismissed_at
                    .map_or(true, |date| date < released)
        };
        let mut videos = HashMap::new();
        if let Some(meta) = catalog_items.get(meta_id.as_str()) {
            let anchor = watched_anchor.and_then(|id| meta.videos.iter().find(|v| v.id == id));
            // Use the library entry's creation date once we can read per-episode
            // watch history. Series playback time does not tell us which episodes were watched.
            let cutoff = match anchor {
                Some(anchor) => item.ctime.or(anchor.released).or(state.last_watched),
                None => state.last_watched,
            };
            let watched = anchor.map(|_| state.watched_bitfield(&meta.videos));
            // Some addons return only their latest episodes. If the watch anchor
            // is absent, keep alerts already established for episodes still listed.
            let cached = watched_anchor
                .filter(|_| anchor.is_none())
                .and_then(|_| notification_items.get(meta_id));
            for video in meta.videos_iter() {
                if let Some(released) = video.released.filter(|&released| {
                    eligible(released)
                        && (cutoff.is_some_and(|cutoff| cutoff < released)
                            || (item.ctime.map_or(true, |created| created < released)
                                && cached.is_some_and(|items| items.contains_key(&video.id))))
                        && !watched
                            .as_ref()
                            .is_some_and(|field| field.get_video(&video.id))
                }) {
                    videos
                        .entry(video.id.clone())
                        .or_insert_with(|| NotificationItem {
                            meta_id: meta_id.clone(),
                            video_id: video.id.clone(),
                            video_released: released,
                        });
                }
            }
        } else if let Some(cached) = notification_items.get(meta_id) {
            // The cached alerts already passed the catalog rule. Playback time is
            // not a reliable cutoff for them while the catalog is unavailable.
            let cutoff = if watched_anchor.is_some() {
                item.ctime
            } else {
                state.last_watched
            };
            videos.extend(cached.iter().filter_map(|(id, video)| {
                let released = video.video_released;
                (eligible(released)
                    && cutoff.map_or(true, |cutoff| cutoff < released)
                    && watched_anchor != Some(id.as_str()))
                .then(|| (id.clone(), video.clone()))
            }));
        }
        if !videos.is_empty() {
            next_notification_items.insert(meta_id.clone(), videos);
        }
    }

    eq_update(notification_items, next_notification_items)
}

fn reset_notifications<E: Env + 'static>(
    notifications: &mut NotificationsBucket,
    notification_catalogs: &mut Vec<ResourceLoadable<Vec<MetaItem>>>,
    uid: Option<UserId>,
) -> Effects {
    let notification_catalogs_effects = eq_update(notification_catalogs, vec![]);
    let next_notifications = NotificationsBucket::new::<E>(uid, vec![]);
    let notifications_effects = if *notifications != next_notifications {
        *notifications = next_notifications;
        Effects::msg(Msg::Internal(Internal::NotificationsChanged))
    } else {
        Effects::none().unchanged()
    };
    notification_catalogs_effects
        .join(notifications_effects)
        .unchanged()
}

fn push_notifications_to_storage<E: Env + 'static>(notifications: &NotificationsBucket) -> Effect {
    let ids = notifications.items.keys().cloned().collect();
    EffectFuture::Sequential(
        E::set_storage(NOTIFICATIONS_STORAGE_KEY, Some(notifications))
            .map(move |result| match result {
                Ok(_) => Msg::Event(Event::NotificationsPushedToStorage { ids }),
                Err(error) => Msg::Event(Event::Error {
                    error: CtxError::from(error),
                    source: Box::new(Event::NotificationsPushedToStorage { ids }),
                }),
            })
            .boxed_env(),
    )
    .into()
}

fn dismiss_notification_item<E: Env + 'static>(
    library: &LibraryBucket,
    notifications: &mut NotificationsBucket,
    id: &str,
) -> Effects {
    match notifications.items.remove(id) {
        Some(_) => {
            let library_item_effects = match library.items.get(id) {
                Some(library_item) => {
                    let mut library_item = library_item.to_owned();
                    library_item.state.notifications_dismissed_at = Some(E::now());

                    Effects::msg(Msg::Internal(Internal::UpdateLibraryItem(library_item)))
                        .unchanged()
                }
                _ => Effects::none().unchanged(),
            };

            Effects::msg(Msg::Internal(Internal::NotificationsChanged))
                .join(library_item_effects)
                .join(Effects::msg(Msg::Event(Event::NotificationsDismissed {
                    id: id.to_owned(),
                })))
        }
        _ => Effects::none().unchanged(),
    }
}
