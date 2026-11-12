use crate::constants::{
    CALENDAR_VIDEOS_IDS_EXTRA_NAME, CATALOG_RESOURCE_NAME, LAST_VIDEOS_IDS_EXTRA_NAME,
    META_RESOURCE_NAME, SEARCH_EXTRA_NAME, SKIP_EXTRA_PROP,
};
use crate::models::common::{
    board_spotlight_requests, eq_update, resource_effect, resource_update_with_vector_content,
    spotlight_hides_row, Loadable, ResourceAction, ResourceLoadable,
};
use crate::models::ctx::Ctx;
use crate::runtime::msg::{Action, ActionCatalogsWithExtra, ActionLoad, Internal, Msg};
use crate::runtime::{EffectFuture, Effects, Env, EnvFutureExt, UpdateWithCtx};
use crate::types::addon::{AggrRequest, ExtraExt, ExtraValue, ResourcePath, ResourceRequest};
use crate::types::content_settings::ContentSettingsGroup;
use crate::types::profile::Profile;
use crate::types::resource::MetaItemPreview;
use futures::FutureExt;
use itertools::Itertools;
use serde::{Deserialize, Serialize};
use std::ops::Range;

pub use crate::models::common::CatalogPage;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub struct Selected {
    pub r#type: Option<String>,
    #[serde(default)]
    pub extra: Vec<ExtraValue>,
}

pub type Catalog<T> = Vec<CatalogPage<T>>;

#[derive(Default, Clone, Serialize, Debug)]
pub struct CatalogsWithExtra {
    pub selected: Option<Selected>,
    pub catalogs: Vec<Catalog<MetaItemPreview>>,
    pub spotlight: Vec<CatalogPage<MetaItemPreview>>,
}

impl<E: Env + 'static> UpdateWithCtx<E> for CatalogsWithExtra {
    fn update(&mut self, msg: &Msg, ctx: &Ctx) -> Effects {
        match msg {
            Msg::Action(Action::Load(ActionLoad::CatalogsWithExtra(selected))) => {
                let selected_effects = selected_update(&mut self.selected, selected);
                let catalogs_effects = catalogs_update::<E>(
                    &mut self.catalogs,
                    &mut self.spotlight,
                    &self.selected,
                    None,
                    ctx,
                );
                let search_effects = match &self.selected {
                    Some(Selected { extra, .. }) => match extra
                        .iter()
                        .find(|ExtraValue { name, .. }| name == "search")
                    {
                        Some(ExtraValue { value, .. }) => {
                            Effects::msg(Msg::Internal(Internal::CatalogsWithExtraSearch {
                                query: value.to_owned(),
                            }))
                            .unchanged()
                        }
                        None => Effects::none().unchanged(),
                    },
                    None => Effects::none().unchanged(),
                };
                selected_effects.join(catalogs_effects).join(search_effects)
            }
            Msg::Action(Action::Unload) => {
                let selected_effects = eq_update(&mut self.selected, None);
                let catalogs_effects = eq_update(&mut self.catalogs, vec![]);
                let spotlight_effects = eq_update(&mut self.spotlight, vec![]);
                selected_effects
                    .join(catalogs_effects)
                    .join(spotlight_effects)
            }
            Msg::Action(Action::CatalogsWithExtra(ActionCatalogsWithExtra::LoadRange(range))) => {
                catalogs_update::<E>(
                    &mut self.catalogs,
                    &mut self.spotlight,
                    &self.selected,
                    Some(range),
                    ctx,
                )
            }
            Msg::Action(Action::CatalogsWithExtra(ActionCatalogsWithExtra::LoadNextPage(
                index,
            ))) => match self.catalogs.get_mut(*index) {
                Some(catalog) => match catalog.last() {
                    Some(ResourceLoadable {
                        content: Some(Loadable::Ready(items)),
                        request,
                    }) if ctx
                        .profile
                        .addons
                        .iter()
                        .find(|addon| addon.transport_url == request.base)
                        .and_then(|addon| {
                            addon.manifest.catalogs.iter().find(|manifest_catalog| {
                                manifest_catalog.id == request.path.id
                                    && manifest_catalog.r#type == request.path.r#type
                            })
                        })
                        .map(|manifest_catalog| {
                            manifest_catalog
                                .extra
                                .iter()
                                .any(|extra_prop| extra_prop.name == SKIP_EXTRA_PROP.name)
                        })
                        .unwrap_or_default() =>
                    {
                        let skip = request
                            .path
                            .extra
                            .iter()
                            .find(|extra_prop| extra_prop.name == SKIP_EXTRA_PROP.name)
                            .and_then(|extra_prop| extra_prop.value.parse::<usize>().ok())
                            .unwrap_or_default();
                        let skip = skip + items.len();
                        let request = ResourceRequest {
                            base: request.base.to_owned(),
                            path: ResourcePath {
                                id: request.path.id.to_owned(),
                                r#type: request.path.r#type.to_owned(),
                                resource: request.path.resource.to_owned(),
                                extra: request
                                    .path
                                    .extra
                                    .to_owned()
                                    .extend_one(&SKIP_EXTRA_PROP, Some(skip.to_string())),
                            },
                        };
                        catalog.push(ResourceLoadable {
                            request: request.to_owned(),
                            content: Some(Loadable::Loading),
                        });
                        Effects::one(
                            EffectFuture::Concurrent(
                                E::addon_transport(&request.base)
                                    .resource(&request.path)
                                    .map(|result| {
                                        Msg::Internal(Internal::ResourceRequestResult(
                                            request,
                                            Box::new(result),
                                        ))
                                    })
                                    .boxed_env(),
                            )
                            .into(),
                        )
                    }
                    _ => Effects::none().unchanged(),
                },
                _ => Effects::none().unchanged(),
            },
            Msg::Internal(Internal::ResourceRequestResult(request, result)) => {
                let catalogs_effects = self
                    .catalogs
                    .iter_mut()
                    .find_map(|catalog| catalog.last_mut().filter(|page| page.request == *request))
                    .map(|page| {
                        resource_update_with_vector_content::<E, _>(
                            page,
                            ResourceAction::ResourceRequestResult { request, result },
                        )
                    })
                    .unwrap_or_else(|| Effects::none().unchanged());
                let spotlight_effects = match self
                    .spotlight
                    .iter_mut()
                    .find(|page| page.request == *request)
                {
                    Some(page) => resource_update_with_vector_content::<E, _>(
                        page,
                        ResourceAction::ResourceRequestResult { request, result },
                    )
                    .join(catalogs_update::<E>(
                        &mut self.catalogs,
                        &mut self.spotlight,
                        &self.selected,
                        None,
                        ctx,
                    )),
                    None => Effects::none().unchanged(),
                };
                catalogs_effects.join(spotlight_effects)
            }
            Msg::Internal(Internal::ProfileChanged)
            | Msg::Internal(Internal::ContentSettingsChanged) => catalogs_update::<E>(
                &mut self.catalogs,
                &mut self.spotlight,
                &self.selected,
                None,
                ctx,
            ),
            Msg::Internal(Internal::LibraryChanged(_)) => Effects::none(),
            _ => Effects::none().unchanged(),
        }
    }
}

fn selected_update(selected: &mut Option<Selected>, next_selected: &Selected) -> Effects {
    let mut next_selected = next_selected.to_owned();
    next_selected.extra = next_selected.extra.remove_all(&SKIP_EXTRA_PROP);
    eq_update(selected, Some(next_selected))
}

fn is_board(selected: &Selected) -> bool {
    selected.r#type.is_none() && selected.extra.is_empty()
}

fn spotlight_requests(selected: &Option<Selected>, profile: &Profile) -> Vec<ResourceRequest> {
    match selected {
        Some(selected) if is_board(selected) && profile.settings.board_spotlight.enabled => {
            board_spotlight_requests(profile)
        }
        _ => vec![],
    }
}

fn catalogs_update<E: Env + 'static>(
    catalogs: &mut Vec<Catalog<MetaItemPreview>>,
    spotlight: &mut Vec<CatalogPage<MetaItemPreview>>,
    selected: &Option<Selected>,
    range: Option<&Range<usize>>,
    ctx: &Ctx,
) -> Effects {
    let profile = &ctx.profile;
    let (next_spotlight, spotlight_effects) = spotlight_requests(selected, profile)
        .into_iter()
        .map(|request| {
            spotlight
                .iter()
                .find(|page| page.request == request && page.content.is_some())
                .or_else(|| {
                    catalogs.iter().find_map(|catalog| {
                        catalog
                            .first()
                            .filter(|page| page.request == request && page.content.is_some())
                    })
                })
                .map(|page| (page.to_owned(), None))
                .unwrap_or_else(|| {
                    (
                        ResourceLoadable {
                            request: request.to_owned(),
                            content: Some(Loadable::Loading),
                        },
                        Some(resource_effect::<E>(request)),
                    )
                })
        })
        .unzip::<_, _, Vec<_>, Vec<_>>();
    let hidden_requests = next_spotlight
        .iter()
        .filter(|_| !profile.settings.board_spotlight.show_catalog_rows)
        .filter(|page| spotlight_hides_row(page, &next_spotlight))
        .map(|page| &page.request)
        .collect::<Vec<_>>();
    let (next_catalogs, effects) = match selected {
        Some(selected) => {
            let group = if selected.extra.iter().any(|e| e.name == SEARCH_EXTRA_NAME) {
                ContentSettingsGroup::Search
            } else {
                ContentSettingsGroup::Board
            };

            let aggr = AggrRequest::AllCatalogs {
                extra: &selected.extra,
                r#type: &selected.r#type,
            };

            aggr.plan(&ctx.profile.addons)
                .into_iter()
                .filter_map(|(addon, req)| {
                    let manifest_catalog = addon.manifest.catalogs.iter().find(|mc| {
                        mc.id == req.path.id && mc.r#type == req.path.r#type
                    })?;
                    Some((addon, manifest_catalog, req))
                })
                .filter(|(addon, mc, _)| {
                    let in_group = match group {
                        ContentSettingsGroup::Board => {
                            let has_catalog_or_meta =
                                addon.manifest.resources.iter().any(|r| {
                                    let name = r.name();
                                    name == CATALOG_RESOURCE_NAME || name == META_RESOURCE_NAME
                                });
                            let supports_last_or_calendar = mc.extra.iter().any(|e| {
                                e.name == LAST_VIDEOS_IDS_EXTRA_NAME
                                    || e.name == CALENDAR_VIDEOS_IDS_EXTRA_NAME
                            });
                            has_catalog_or_meta
                                && !supports_last_or_calendar
                                && !mc.has_required_extra()
                        }
                        ContentSettingsGroup::Search => {
                            mc.extra.iter().any(|e| e.name == SEARCH_EXTRA_NAME)
                        }
                        _ => true,
                    };
                    in_group
                        && !ctx
                            .content_settings
                            .catalog_hidden(&group, addon, mc)
                })
                .sorted_by_key(|(addon, mc, _)| {
                    ctx.content_settings.catalog_position(&group, addon, mc)
                })
                .map(|(_, _, req)| req)
                .filter(|request| !hidden_requests.contains(&request))
                .enumerate()
                .map(|(index, request)| {
                    catalogs
                        .iter()
                        .find(|catalog| {
                            matches!(catalog.first(), Some(resource) if resource.request == request && resource.content.is_some())
                        })
                        .map(|catalog| (catalog.to_owned(), None))
                        .or_else(|| {
                            next_spotlight
                                .iter()
                                .find(|page| page.request == request && page.content.is_some())
                                .map(|page| (vec![page.to_owned()], None))
                        })
                        .unwrap_or_else(|| match range {
                            Some(range) if range.start <= index && index <= range.end => (
                                vec![ResourceLoadable {
                                    request: request.to_owned(),
                                    content: Some(Loadable::Loading),
                                }],
                                Some(resource_effect::<E>(request)),
                            ),
                            _ => (
                                vec![ResourceLoadable {
                                    request,
                                    content: None,
                                }],
                                None,
                            ),
                        })
                })
                .unzip::<_, _, Vec<_>, Vec<_>>()
        }
        _ => Default::default(),
    };
    Effects::many(
        effects
            .into_iter()
            .chain(spotlight_effects)
            .flatten()
            .collect(),
    )
    .unchanged()
    .join(eq_update(catalogs, next_catalogs))
    .join(eq_update(spotlight, next_spotlight))
}
