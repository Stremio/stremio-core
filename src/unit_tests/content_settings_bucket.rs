use semver::Version;
use url::Url;

use crate::types::{
    addon::{
        Descriptor, Manifest, ManifestBehaviorHints, ManifestCatalog, ManifestExtra,
        ManifestResource,
    },
    content_settings::{
        ContentSettings, ContentSettingsBucket, ContentSettingsGroup, ContentSettingsKey,
    },
};

fn descriptor_with_catalogs(transport_url: &str, catalog_ids: &[&str]) -> Descriptor {
    Descriptor {
        manifest: Manifest {
            id: "addon".to_owned(),
            version: Version::new(1, 0, 0),
            name: "Addon".to_owned(),
            contact_email: None,
            description: None,
            logo: None,
            background: None,
            types: vec!["movie".to_owned()],
            resources: vec![ManifestResource::Short("catalog".to_owned())],
            id_prefixes: None,
            catalogs: catalog_ids
                .iter()
                .map(|id| ManifestCatalog {
                    id: (*id).to_owned(),
                    r#type: "movie".to_owned(),
                    name: None,
                    extra: ManifestExtra::Short {
                        required: vec![],
                        supported: vec![],
                    },
                })
                .collect(),
            addon_catalogs: vec![],
            behavior_hints: ManifestBehaviorHints::default(),
        },
        transport_url: Url::parse(transport_url).unwrap(),
        flags: Default::default(),
    }
}

fn settings(group: ContentSettingsGroup, position: usize, hidden: bool) -> ContentSettings {
    ContentSettings {
        group,
        position,
        hidden,
        title: None,
    }
}

#[test]
fn remove_orphaned_catalog_entries_drops_dropped_catalogs() {
    // Addon originally has two catalogs; user hides "trending".
    let original = descriptor_with_catalogs(
        "https://addon.example/manifest.json",
        &["movies", "trending"],
    );
    let movies_key = ContentSettingsKey::from((
        &ContentSettingsGroup::Board,
        &original,
        &original.manifest.catalogs[0],
    ));
    let trending_key = ContentSettingsKey::from((
        &ContentSettingsGroup::Board,
        &original,
        &original.manifest.catalogs[1],
    ));

    let mut bucket = ContentSettingsBucket::new(None);
    bucket.add(
        movies_key.clone(),
        settings(ContentSettingsGroup::Board, 0, false),
    );
    bucket.add(
        trending_key.clone(),
        settings(ContentSettingsGroup::Board, 1, true),
    );

    // Addon manifest upgrade drops "trending".
    let upgraded = descriptor_with_catalogs("https://addon.example/manifest.json", &["movies"]);
    bucket.remove_orphaned_catalog_entries(&[upgraded]);

    assert!(
        bucket.items.contains_key(&movies_key),
        "still-present catalog must be retained"
    );
    assert!(
        !bucket.items.contains_key(&trending_key),
        "dropped catalog must be pruned"
    );
    assert_eq!(
        bucket.items.get(&movies_key).unwrap().position,
        0,
        "remaining catalog should be reindexed to position 0"
    );
}

#[test]
fn remove_orphaned_catalog_entries_preserves_uninstalled_addons() {
    // Entries for an addon NOT in the supplied addons slice must be left
    // alone — that's the job of remove_catalogs_by_transport_url.
    let installed =
        descriptor_with_catalogs("https://installed.example/manifest.json", &["movies"]);
    let mut uninstalled =
        descriptor_with_catalogs("https://uninstalled.example/manifest.json", &["news"]);
    uninstalled.manifest.id = "uninstalled_addon".to_owned();

    let installed_key = ContentSettingsKey::from((
        &ContentSettingsGroup::Board,
        &installed,
        &installed.manifest.catalogs[0],
    ));
    let uninstalled_key = ContentSettingsKey::from((
        &ContentSettingsGroup::Board,
        &uninstalled,
        &uninstalled.manifest.catalogs[0],
    ));

    let mut bucket = ContentSettingsBucket::new(None);
    bucket.add(
        installed_key.clone(),
        settings(ContentSettingsGroup::Board, 0, false),
    );
    bucket.add(
        uninstalled_key.clone(),
        settings(ContentSettingsGroup::Board, 1, true),
    );

    // Only `installed` is in the addons slice.
    bucket.remove_orphaned_catalog_entries(&[installed]);

    assert!(bucket.items.contains_key(&installed_key));
    assert!(
        bucket.items.contains_key(&uninstalled_key),
        "entries for addons not in the slice are not orphans here — \
         remove_catalogs_by_transport_url handles those separately"
    );
}

#[test]
fn remove_orphaned_catalog_entries_leaves_streams_group_alone() {
    // Streams group entries are addon-level (no catalog id) — they
    // should never be considered orphans by this method.
    let addon = descriptor_with_catalogs("https://addon.example/manifest.json", &["movies"]);
    let streams_key = ContentSettingsKey::from((&ContentSettingsGroup::Streams, &addon));

    let mut bucket = ContentSettingsBucket::new(None);
    bucket.add(
        streams_key.clone(),
        settings(ContentSettingsGroup::Streams, 0, false),
    );

    bucket.remove_orphaned_catalog_entries(&[addon]);

    assert!(
        bucket.items.contains_key(&streams_key),
        "Streams (addon-level) entry must be retained"
    );
}

#[test]
fn remove_orphaned_catalog_entries_noop_when_nothing_orphaned() {
    let addon = descriptor_with_catalogs(
        "https://addon.example/manifest.json",
        &["movies", "trending"],
    );
    let movies_key = ContentSettingsKey::from((
        &ContentSettingsGroup::Board,
        &addon,
        &addon.manifest.catalogs[0],
    ));
    let trending_key = ContentSettingsKey::from((
        &ContentSettingsGroup::Board,
        &addon,
        &addon.manifest.catalogs[1],
    ));

    let mut bucket = ContentSettingsBucket::new(None);
    bucket.add(
        movies_key.clone(),
        settings(ContentSettingsGroup::Board, 0, false),
    );
    bucket.add(
        trending_key.clone(),
        settings(ContentSettingsGroup::Board, 1, false),
    );

    let snapshot = bucket.items.clone();
    bucket.remove_orphaned_catalog_entries(&[addon]);
    assert_eq!(
        bucket.items, snapshot,
        "no entries should change when every catalog is still present"
    );
}
