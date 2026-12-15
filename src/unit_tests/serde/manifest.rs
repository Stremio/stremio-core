use semver::Version;
use serde_json::{from_value, json};
use serde_test::{assert_de_tokens, assert_ser_tokens, Configure, Token};
use url::Url;

use crate::{
    types::{
        addon::{Manifest, ManifestBehaviorHints, ManifestPreview},
        api::{APIResult, CollectionResponse},
    },
    unit_tests::serde::default_tokens_ext::DefaultTokens,
};

#[test]
fn addon_collection_accepts_null_manifest_behavior_hints() {
    let manifest = json!({
        "id": "example.subtitles",
        "version": "1.0.0",
        "name": "Example Subtitles",
        "types": ["movie"],
        "resources": ["subtitles"],
        "behaviorHints": null,
    });
    let mut configured_manifest = manifest.clone();
    configured_manifest["id"] = json!("example.configured");
    configured_manifest["behaviorHints"] = json!({ "configurationRequired": true });

    let collection: APIResult<CollectionResponse> = from_value(json!({
        "result": {
            "lastModified": "2024-01-01T00:00:00Z",
            "addons": [
                { "transportUrl": "https://subtitles.example/manifest.json", "manifest": manifest },
                { "transportUrl": "https://configured.example/manifest.json", "manifest": configured_manifest },
            ],
        },
    }))
    .unwrap();
    let collection = collection.into_result().unwrap();
    assert_eq!(collection.addons.len(), 2);
    assert_eq!(
        collection.addons[0].manifest.behavior_hints,
        ManifestBehaviorHints::default()
    );
    assert!(
        collection.addons[1]
            .manifest
            .behavior_hints
            .configuration_required
    );

    let preview: ManifestPreview = from_value(manifest).unwrap();
    assert_eq!(preview.behavior_hints, ManifestBehaviorHints::default());
}

#[test]
fn manifest() {
    assert_ser_tokens(
        &vec![
            Manifest {
                id: "id".into(),
                version: Version::new(0, 0, 1),
                name: "name".to_owned(),
                contact_email: Some("contact_email".to_owned()),
                description: Some("description".to_owned()),
                logo: Some(Url::parse("https://logo").unwrap()),
                background: Some(Url::parse("https://background").unwrap()),
                types: vec!["type".to_owned()],
                resources: vec![],
                id_prefixes: Some(vec!["id_prefix".to_owned()]),
                catalogs: vec![],
                addon_catalogs: vec![],
                behavior_hints: ManifestBehaviorHints::default(),
            },
            Manifest {
                id: "id".into(),
                version: Version::new(0, 0, 1),
                name: "name".to_owned(),
                contact_email: None,
                description: None,
                logo: None,
                background: None,
                types: vec![],
                resources: vec![],
                id_prefixes: None,
                catalogs: vec![],
                addon_catalogs: vec![],
                behavior_hints: ManifestBehaviorHints::default(),
            },
        ]
        .readable(),
        &[
            vec![
                Token::Seq { len: Some(2) },
                Token::Struct {
                    name: "Manifest",
                    len: 13,
                },
                Token::Str("id"),
                Token::Str("id"),
                Token::Str("version"),
                Token::Str("0.0.1"),
                Token::Str("name"),
                Token::Str("name"),
                Token::Str("contactEmail"),
                Token::Some,
                Token::Str("contact_email"),
                Token::Str("description"),
                Token::Some,
                Token::Str("description"),
                Token::Str("logo"),
                Token::Some,
                Token::Str("https://logo/"),
                Token::Str("background"),
                Token::Some,
                Token::Str("https://background/"),
                Token::Str("types"),
                Token::Seq { len: Some(1) },
                Token::Str("type"),
                Token::SeqEnd,
                Token::Str("resources"),
                Token::Seq { len: Some(0) },
                Token::SeqEnd,
                Token::Str("idPrefixes"),
                Token::Some,
                Token::Seq { len: Some(1) },
                Token::Str("id_prefix"),
                Token::SeqEnd,
                Token::Str("catalogs"),
                Token::Seq { len: Some(0) },
                Token::SeqEnd,
                Token::Str("addonCatalogs"),
                Token::Seq { len: Some(0) },
                Token::SeqEnd,
                Token::Str("behaviorHints"),
            ],
            ManifestBehaviorHints::default_tokens(),
            vec![
                Token::StructEnd,
                Token::Struct {
                    name: "Manifest",
                    len: 13,
                },
                Token::Str("id"),
                Token::Str("id"),
                Token::Str("version"),
                Token::Str("0.0.1"),
                Token::Str("name"),
                Token::Str("name"),
                Token::Str("contactEmail"),
                Token::None,
                Token::Str("description"),
                Token::None,
                Token::Str("logo"),
                Token::None,
                Token::Str("background"),
                Token::None,
                Token::Str("types"),
                Token::Seq { len: Some(0) },
                Token::SeqEnd,
                Token::Str("resources"),
                Token::Seq { len: Some(0) },
                Token::SeqEnd,
                Token::Str("idPrefixes"),
                Token::None,
                Token::Str("catalogs"),
                Token::Seq { len: Some(0) },
                Token::SeqEnd,
                Token::Str("addonCatalogs"),
                Token::Seq { len: Some(0) },
                Token::SeqEnd,
                Token::Str("behaviorHints"),
            ],
            ManifestBehaviorHints::default_tokens(),
            vec![Token::StructEnd, Token::SeqEnd],
        ]
        .concat(),
    );
    assert_de_tokens(
        &vec![
            Manifest {
                id: "id".into(),
                version: Version::new(0, 0, 1),
                name: "name".to_owned(),
                contact_email: Some("contact_email".to_owned()),
                description: Some("description".to_owned()),
                logo: Some(Url::parse("https://logo").unwrap()),
                background: Some(Url::parse("https://background").unwrap()),
                types: vec!["type".to_owned()],
                resources: vec![],
                id_prefixes: Some(vec!["id_prefix".to_owned()]),
                catalogs: vec![],
                addon_catalogs: vec![],
                behavior_hints: ManifestBehaviorHints::default(),
            },
            Manifest {
                id: "id".into(),
                version: Version::new(0, 0, 1),
                name: "name".to_owned(),
                contact_email: None,
                description: None,
                logo: None,
                background: None,
                types: vec![],
                resources: vec![],
                id_prefixes: None,
                catalogs: vec![],
                addon_catalogs: vec![],
                behavior_hints: ManifestBehaviorHints::default(),
            },
        ]
        .readable(),
        &[
            vec![
                Token::Seq { len: Some(2) },
                Token::Struct {
                    name: "Manifest",
                    len: 13,
                },
                Token::Str("id"),
                Token::Str("id"),
                Token::Str("version"),
                Token::Str("0.0.1"),
                Token::Str("name"),
                Token::Str("name"),
                Token::Str("contactEmail"),
                Token::Some,
                Token::Str("contact_email"),
                Token::Str("description"),
                Token::Some,
                Token::Str("description"),
                Token::Str("logo"),
                Token::Str("https://logo/"),
                Token::Str("background"),
                Token::Str("https://background/"),
                Token::Str("types"),
                Token::Seq { len: Some(1) },
                Token::Str("type"),
                Token::SeqEnd,
                Token::Str("resources"),
                Token::Seq { len: Some(0) },
                Token::SeqEnd,
                Token::Str("idPrefixes"),
                Token::Some,
                Token::Seq { len: Some(1) },
                Token::Str("id_prefix"),
                Token::SeqEnd,
                Token::Str("catalogs"),
                Token::Seq { len: Some(0) },
                Token::SeqEnd,
                Token::Str("addonCatalogs"),
                Token::Seq { len: Some(0) },
                Token::SeqEnd,
                Token::Str("behaviorHints"),
                Token::Some,
            ],
            ManifestBehaviorHints::default_tokens(),
            vec![
                Token::StructEnd,
                Token::Struct {
                    name: "Manifest",
                    len: 5,
                },
                Token::Str("id"),
                Token::Str("id"),
                Token::Str("version"),
                Token::Str("0.0.1"),
                Token::Str("name"),
                Token::Str("name"),
                Token::Str("types"),
                Token::Seq { len: Some(0) },
                Token::SeqEnd,
                Token::Str("resources"),
                Token::Seq { len: Some(0) },
                Token::SeqEnd,
                Token::StructEnd,
                Token::SeqEnd,
            ],
        ]
        .concat(),
    );
}

#[test]
fn addon_collection_accepts_quoted_configurable_flags() {
    let addon = |id: &str, configurable| {
        json!({
            "transportUrl": format!("https://{id}.example/manifest.json"),
            "manifest": {
                "id": id,
                "version": "1.0.0",
                "name": "Example addon",
                "types": ["movie"],
                "resources": ["subtitles"],
                "behaviorHints": { "configurable": configurable }
            }
        })
    };
    let response: APIResult<CollectionResponse> = serde_json::from_value(json!({
        "result": {
            "addons": [
                addon("standard", json!(true)),
                addon("legacy-on", json!("true")),
                addon("legacy-off", json!("false"))
            ],
            "lastModified": "2020-01-01T00:00:00Z"
        }
    }))
    .unwrap();
    let collection = response.into_result().unwrap();
    let flags: Vec<_> = collection
        .addons
        .iter()
        .map(|addon| addon.manifest.behavior_hints.configurable)
        .collect();
    assert_eq!(flags, [true, true, false]);

    for (addon, expected) in collection.addons.iter().zip(flags) {
        let serialized = serde_json::to_value(addon).unwrap();
        assert_eq!(
            serialized["manifest"]["behaviorHints"]["configurable"],
            json!(expected)
        );
    }
}

#[test]
fn manifest_preview_accepts_quoted_behavior_hints() {
    let preview: ManifestPreview = serde_json::from_value(json!({
        "id": "example.addon",
        "version": "1.0.0",
        "name": "Example addon",
        "types": ["movie"],
        "behaviorHints": {
            "adult": "true",
            "p2p": "false",
            "configurable": "true",
            "configurationRequired": "true",
            "epgProvider": "false"
        }
    }))
    .unwrap();
    assert_eq!(
        preview.behavior_hints,
        ManifestBehaviorHints {
            adult: true,
            p2p: false,
            configurable: true,
            configuration_required: true,
            epg_provider: false,
        }
    );

    let serialized = serde_json::to_value(&preview).unwrap();
    assert_eq!(
        serialized["behaviorHints"],
        json!({
            "adult": true,
            "p2p": false,
            "configurable": true,
            "configurationRequired": true,
            "epgProvider": false,
        })
    );
}
