use std::future::{pending, Future};

use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use stremio_core::{
    models::{
        catalogs_with_extra::CatalogsWithExtra as CoreCatalogs,
        common::{CatalogPage, Loadable, ResourceError},
        ctx::Ctx,
        streaming_server::StreamingServer,
    },
    runtime::{Env, EnvFuture, EnvFutureExt, TryEnvFuture},
    types::{
        addon::{ExtraValue, ResourcePath, ResourceRequest},
        notifications::NotificationsBucket,
        profile::Profile,
        remote_config::ClientInfo,
        resource::MetaItemPreview,
    },
};

use super::CatalogsWithExtra;

const BASE: &str = "https://addon.example/manifest.json";

enum TestEnv {}

impl stremio_core::runtime::PlatformDownloaders for TestEnv {}

impl Env for TestEnv {
    fn fetch<In, Out: 'static>(_: http::Request<In>) -> TryEnvFuture<Out> {
        pending().boxed_env()
    }

    fn get_storage<T>(_: &str) -> TryEnvFuture<Option<T>> {
        unreachable!()
    }

    fn set_storage<T>(_: &str, _: Option<&T>) -> TryEnvFuture<()> {
        unreachable!()
    }

    fn exec_concurrent<F: Future<Output = ()>>(_: F) {
        unreachable!()
    }

    fn exec_sequential<F: Future<Output = ()>>(_: F) {
        unreachable!()
    }

    fn now() -> DateTime<Utc> {
        Default::default()
    }

    fn flush_analytics() -> EnvFuture<'static, ()> {
        unreachable!()
    }

    fn client_info() -> ClientInfo {
        unreachable!()
    }

    fn analytics_context(_: &Ctx, _: &StreamingServer, _: &str) -> Value {
        unreachable!()
    }

    #[cfg(debug_assertions)]
    fn log(_: String) {}
}

fn row(pages: &[CatalogPage<MetaItemPreview>], extras: &[&str], paginate: bool) -> Value {
    let addon = serde_json::from_value(json!({
        "transportUrl": BASE,
        "manifest": {
            "id": "test", "version": "1.0.0", "name": "Test",
            "types": ["movie"], "resources": ["catalog"],
            "catalogs": [{"id": "top", "type": "movie", "extraSupported": extras}]
        }
    }))
    .unwrap();
    let ctx = Ctx::new(
        Profile {
            addons: vec![addon],
            ..Default::default()
        },
        Default::default(),
        Default::default(),
        Default::default(),
        Default::default(),
        Default::default(),
        NotificationsBucket::new::<TestEnv>(None, vec![]),
        Default::default(),
        Default::default(),
    );
    let (server, _) = StreamingServer::new::<TestEnv>(&ctx.profile);
    let model = CoreCatalogs {
        catalogs: vec![pages.to_owned()],
        ..Default::default()
    };
    let state = CatalogsWithExtra::new(&model, &ctx, &server, paginate);
    serde_json::to_value(&state.catalogs[0]).unwrap()
}

fn page(skip: usize, ids: impl IntoIterator<Item = usize>) -> CatalogPage<MetaItemPreview> {
    let mut path = ResourcePath::without_extra("catalog", "movie", "top");
    if skip > 0 {
        path.extra.push(ExtraValue {
            name: "skip".to_owned(),
            value: skip.to_string(),
        });
    }
    let items = ids
        .into_iter()
        .map(|id| {
            serde_json::from_value(json!({
                "id": id.to_string(), "type": "movie", "name": format!("Page at {skip}"),
                "posterShape": if skip == 0 { "landscape" } else { "poster" },
                "behaviorHints": {"defaultVideoId": format!("yt_id:channel:{id}")}
            }))
            .unwrap()
        })
        .collect();
    CatalogPage {
        request: ResourceRequest::new(BASE.parse().unwrap(), path),
        content: Some(Loadable::Ready(items)),
    }
}

fn ids(row: &Value) -> Vec<&str> {
    assert_eq!(row["content"]["type"], "Ready");
    row["content"]["content"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect()
}

#[test]
fn board_keeps_the_entire_first_page() {
    let board = row(&[page(0, 0..12)], &["skip"], true);
    assert_eq!(ids(&board).len(), 12);
    assert_eq!(board["nextPage"], true);
    assert_eq!(board["loadingNextPage"], false);
}

#[test]
fn board_appends_unique_items_with_the_first_page_shape_and_links() {
    let mut second = page(2, [1, 2, 2, 3]);
    second.request.base = "https://other.example/manifest.json".parse().unwrap();
    let board = row(&[page(0, [0, 1]), second], &["skip"], true);
    assert_eq!(ids(&board), ["0", "1", "2", "3"]);
    let items = &board["content"]["content"];
    assert_eq!(items[1]["name"], "Page at 0");
    assert_eq!(items[2]["posterShape"], "landscape");
    let player = items[2]["deepLinks"]["player"].as_str().unwrap();
    assert!(player.contains("addon.example"));
    assert!(!player.contains("other.example"));
    assert!(!board["deepLinks"]["discover"]
        .as_str()
        .unwrap()
        .contains("skip"));
    assert_eq!(board["nextPage"], true);
    assert_eq!(board["loadingNextPage"], false);
}

#[test]
fn board_keeps_items_while_loading_the_next_page() {
    let mut second = page(2, []);
    second.content = Some(Loadable::Loading);
    let board = row(&[page(0, [0, 1]), second], &["skip"], true);
    assert_eq!(ids(&board), ["0", "1"]);
    assert_eq!(board["nextPage"], false);
    assert_eq!(board["loadingNextPage"], true);
}

#[test]
fn board_keeps_items_after_an_empty_or_failed_page() {
    for content in [
        Loadable::Ready(vec![]),
        Loadable::Err(ResourceError::EmptyContent),
        Loadable::Err(ResourceError::UnexpectedResponse("error".to_owned())),
    ] {
        let mut second = page(2, []);
        second.content = Some(content);
        let board = row(&[page(0, [0, 1]), second], &["skip"], true);
        assert_eq!(ids(&board), ["0", "1"]);
        assert_eq!(board["nextPage"], false);
        assert_eq!(board["loadingNextPage"], false);
    }
}

#[test]
fn board_requires_skip_support() {
    let board = row(&[page(0, [0])], &["search"], true);
    assert_eq!(board["nextPage"], false);
    assert_eq!(board["loadingNextPage"], false);
}

#[test]
fn board_stops_when_the_last_page_only_repeats_earlier_ids() {
    let board = row(&[page(0, [0, 1]), page(2, [1, 0])], &["skip"], true);
    assert_eq!(ids(&board), ["0", "1"]);
    assert_eq!(board["nextPage"], false);
    assert_eq!(board["loadingNextPage"], false);
}

#[test]
fn board_uses_the_initial_page_state_until_ready() {
    for (content, expected) in [
        (None, Value::Null),
        (Some(Loadable::Loading), json!({"type": "Loading"})),
        (
            Some(Loadable::Err(ResourceError::EmptyContent)),
            json!({"type": "Err", "content": "EmptyContent"}),
        ),
    ] {
        let mut first = page(0, []);
        first.content = content;
        let board = row(&[first, page(2, [2])], &["skip"], true);
        assert_eq!(board["content"], expected);
        assert_eq!(board["nextPage"], false);
        assert_eq!(board["loadingNextPage"], false);
    }
}

#[test]
fn search_only_shows_the_first_ten_distinct_items_from_page_one() {
    let pages = [page(0, [0].into_iter().chain(0..12)), page(13, [13])];
    let search = row(&pages, &["search", "skip"], false);
    assert_eq!(
        ids(&search),
        ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"]
    );
    assert!(search.get("nextPage").is_none());
    assert!(search.get("loadingNextPage").is_none());

    let short = row(&[page(0, [0, 0]), page(2, [1])], &["search", "skip"], false);
    assert_eq!(ids(&short), ["0"]);
}
