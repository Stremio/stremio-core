use chrono::{TimeZone, Utc};
use stremio_derive::Model;

use crate::constants::PROFILE_STORAGE_KEY;
use crate::models::ctx::Ctx;
use crate::models::library_with_filters::{
    LibraryRequest, LibraryWithFilters, NotRemovedFilter, Selected,
};
use crate::runtime::msg::{Action, ActionCtx, ActionLoad};
use crate::runtime::{Runtime, RuntimeAction, RuntimeEvent};
use crate::types::content_settings::ContentSettingsBucket;
use crate::types::events::DismissedEventsBucket;
use crate::types::library::{LibraryBucket, LibraryItem};
use crate::types::library_folders::LibraryFoldersBucket;
use crate::types::notifications::NotificationsBucket;
use crate::types::profile::Profile;
use crate::types::search_history::SearchHistoryBucket;
use crate::types::server_urls::ServerUrlsBucket;
use crate::types::stream_presets::StreamPresetsBucket;
use crate::types::streams::StreamsBucket;
use crate::unit_tests::{TestEnv, NOW, STORAGE};
use futures::channel::mpsc::Receiver;

#[derive(Model, Clone, Default)]
#[model(TestEnv)]
struct TestModel {
    ctx: Ctx,
}

fn library_item(id: &str, folders: Vec<String>) -> LibraryItem {
    LibraryItem {
        id: id.to_owned(),
        name: "name".to_owned(),
        r#type: "movie".to_owned(),
        poster: None,
        poster_shape: Default::default(),
        removed: false,
        temp: false,
        ctime: Some(Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap()),
        mtime: Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap(),
        state: Default::default(),
        behavior_hints: Default::default(),
        folders,
    }
}

fn runtime_with(
    library: LibraryBucket,
    folders: LibraryFoldersBucket,
) -> (
    Runtime<TestEnv, TestModel>,
    Receiver<RuntimeEvent<TestEnv, TestModel>>,
) {
    let profile = Profile::default();
    STORAGE.write().unwrap().insert(
        PROFILE_STORAGE_KEY.to_owned(),
        serde_json::to_string(&profile).unwrap(),
    );
    Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx::new(
                profile,
                library,
                StreamsBucket::default(),
                ContentSettingsBucket::default(),
                StreamPresetsBucket::default(),
                folders,
                ServerUrlsBucket::default(),
                NotificationsBucket::new::<TestEnv>(None, vec![]),
                SearchHistoryBucket::default(),
                DismissedEventsBucket::default(),
            ),
        },
        vec![],
        1000,
    )
}

#[test]
fn test_create_library_folder() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let (runtime, _rx) = runtime_with(LibraryBucket::default(), LibraryFoldersBucket::default());

    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::CreateLibraryFolder {
                name: "My Movies".to_owned(),
                color: Some("#7B5BF5".to_owned()),
                icon: None,
            }),
        })
    });

    let model = runtime.model().unwrap();
    assert_eq!(model.ctx.library_folders.folders.len(), 1);
    let folder = model.ctx.library_folders.folders.get("my_movies").unwrap();
    assert_eq!(folder.name, "My Movies");
    assert_eq!(folder.color.as_deref(), Some("#7B5BF5"));
    assert_eq!(folder.icon, None);
}

#[test]
fn test_update_library_folder() {
    let mut folders = LibraryFoldersBucket::default();
    folders.create_folder("Old".to_owned(), None, None);

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let (runtime, _rx) = runtime_with(LibraryBucket::default(), folders);

    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::UpdateLibraryFolder {
                id: "old".to_owned(),
                name: Some("New".to_owned()),
                color: None,
                icon: Some("star".to_owned()),
            }),
        })
    });

    let model = runtime.model().unwrap();
    let folder = model.ctx.library_folders.folders.get("old").unwrap();
    assert_eq!(folder.name, "New");
    assert_eq!(folder.icon.as_deref(), Some("star"));
    assert_eq!(
        folder.color, None,
        "color left unchanged when None is passed"
    );
}

#[test]
fn test_set_library_item_folders_bumps_mtime() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *NOW.write().unwrap() = Utc.with_ymd_and_hms(2021, 6, 1, 0, 0, 0).unwrap();
    let library = LibraryBucket::new(None, vec![library_item("tt1", vec![])]);
    let (runtime, _rx) = runtime_with(library, LibraryFoldersBucket::default());

    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::SetLibraryItemFolders {
                id: "tt1".to_owned(),
                folders: vec!["fav".to_owned()],
            }),
        })
    });

    let model = runtime.model().unwrap();
    let item = model.ctx.library.items.get("tt1").unwrap();
    assert_eq!(item.folders, vec!["fav".to_owned()]);
    assert_eq!(
        item.mtime,
        Utc.with_ymd_and_hms(2021, 6, 1, 0, 0, 0).unwrap(),
        "folders-only change must bump mtime so it syncs"
    );
}

#[test]
fn test_delete_library_folder_cascades() {
    let mut folders = LibraryFoldersBucket::default();
    folders.create_folder("Fav".to_owned(), None, None);
    let library = LibraryBucket::new(
        None,
        vec![
            library_item("tt1", vec!["fav".to_owned()]),
            library_item("tt2", vec!["fav".to_owned(), "other".to_owned()]),
            library_item("tt3", vec![]),
        ],
    );

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let (runtime, _rx) = runtime_with(library, folders);

    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Ctx(ActionCtx::DeleteLibraryFolder("fav".to_owned())),
        })
    });

    let model = runtime.model().unwrap();
    assert!(
        model.ctx.library_folders.folders.is_empty(),
        "definition removed"
    );
    assert_eq!(
        model.ctx.library.items.get("tt1").unwrap().folders,
        Vec::<String>::new()
    );
    assert_eq!(
        model.ctx.library.items.get("tt2").unwrap().folders,
        vec!["other".to_owned()],
        "only the deleted id is stripped"
    );
    assert_eq!(
        model.ctx.library.items.get("tt3").unwrap().folders,
        Vec::<String>::new()
    );
}

#[test]
fn test_eq_no_mtime_detects_folders_change() {
    let a = library_item("tt1", vec![]);
    let b = library_item("tt1", vec!["fav".to_owned()]);
    assert!(
        !a.eq_no_mtime(&b),
        "a folders-only difference must not be eq_no_mtime-equal"
    );
}

#[test]
fn test_library_with_filters_folder_dimension() {
    #[derive(Model, Clone, Default)]
    #[model(TestEnv)]
    struct FilterModel {
        ctx: Ctx,
        library: LibraryWithFilters<NotRemovedFilter>,
    }

    let mut folders = LibraryFoldersBucket::default();
    folders.create_folder("Fav".to_owned(), None, None);
    folders.create_folder("Empty".to_owned(), None, None); // empty folder must still appear
    let library = LibraryBucket::new(
        None,
        vec![
            library_item("tt1", vec!["fav".to_owned()]),
            library_item("tt2", vec!["fav".to_owned()]),
            library_item("tt3", vec![]),
            library_item("tt4", vec!["orphan".to_owned()]), // no definition -> ignored
        ],
    );

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    let profile = Profile::default();
    STORAGE.write().unwrap().insert(
        PROFILE_STORAGE_KEY.to_owned(),
        serde_json::to_string(&profile).unwrap(),
    );
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        FilterModel {
            ctx: Ctx::new(
                profile,
                library,
                StreamsBucket::default(),
                ContentSettingsBucket::default(),
                StreamPresetsBucket::default(),
                folders,
                ServerUrlsBucket::default(),
                NotificationsBucket::new::<TestEnv>(None, vec![]),
                SearchHistoryBucket::default(),
                DismissedEventsBucket::default(),
            ),
            library: Default::default(),
        },
        vec![],
        1000,
    );

    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Load(ActionLoad::LibraryWithFilters(Selected {
                request: LibraryRequest {
                    r#type: None,
                    folder: Some("fav".to_owned()),
                    sort: Default::default(),
                    page: Default::default(),
                },
            })),
        })
    });

    let model = runtime.model().unwrap();
    let mut catalog_ids: Vec<&str> = model
        .library
        .catalog
        .iter()
        .map(|item| item.id.as_str())
        .collect();
    catalog_ids.sort();
    assert_eq!(
        catalog_ids,
        vec!["tt1", "tt2"],
        "catalog filtered to folder members"
    );

    let folders = &model.library.selectable.folders;
    // "All" + Empty + Fav (orphan id is ignored)
    assert_eq!(folders.len(), 3);
    assert!(folders[0].folder.is_none(), "first entry is All");
    let fav = folders
        .iter()
        .find(|f| f.folder.as_deref() == Some("fav"))
        .unwrap();
    assert_eq!(fav.count, 2);
    assert!(fav.selected);
    let empty = folders
        .iter()
        .find(|f| f.folder.as_deref() == Some("empty"))
        .unwrap();
    assert_eq!(
        empty.count, 0,
        "empty defined folder still appears with count 0"
    );
    assert!(
        folders
            .iter()
            .all(|f| f.folder.as_deref() != Some("orphan")),
        "orphan folder id (no definition) is ignored"
    );
}
