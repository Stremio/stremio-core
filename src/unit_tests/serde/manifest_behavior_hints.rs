use serde_json::json;
use serde_test::{assert_de_tokens, assert_tokens, Token};

use crate::types::addon::ManifestBehaviorHints;

#[test]
fn manifest_behavior_hints() {
    assert_tokens(
        &ManifestBehaviorHints {
            adult: true,
            p2p: true,
            configurable: true,
            configuration_required: true,
            epg_provider: true,
        },
        &[
            Token::Struct {
                name: "ManifestBehaviorHints",
                len: 5,
            },
            Token::Str("adult"),
            Token::Bool(true),
            Token::Str("p2p"),
            Token::Bool(true),
            Token::Str("configurable"),
            Token::Bool(true),
            Token::Str("configurationRequired"),
            Token::Bool(true),
            Token::Str("epgProvider"),
            Token::Bool(true),
            Token::StructEnd,
        ],
    );
    assert_de_tokens(
        &ManifestBehaviorHints {
            adult: false,
            p2p: false,
            configurable: false,
            configuration_required: false,
            epg_provider: false,
        },
        &[
            Token::Struct {
                name: "ManifestBehaviorHints",
                len: 0,
            },
            Token::StructEnd,
        ],
    );
}

#[test]
fn manifest_behavior_hints_quoted_booleans() {
    let all_true: ManifestBehaviorHints = serde_json::from_str(
        r#"{
            "adult": "true",
            "p2p": "true",
            "configurable": "true",
            "configurationRequired": "true",
            "epgProvider": "true"
        }"#,
    )
    .unwrap();
    assert_eq!(
        all_true,
        ManifestBehaviorHints {
            adult: true,
            p2p: true,
            configurable: true,
            configuration_required: true,
            epg_provider: true,
        }
    );
    assert_eq!(
        serde_json::to_value(&all_true).unwrap(),
        json!({
            "adult": true,
            "p2p": true,
            "configurable": true,
            "configurationRequired": true,
            "epgProvider": true,
        })
    );

    let all_false: ManifestBehaviorHints = serde_json::from_value(json!({
        "adult": "false",
        "p2p": "false",
        "configurable": "false",
        "configurationRequired": "false",
        "epgProvider": "false",
    }))
    .unwrap();
    assert_eq!(all_false, ManifestBehaviorHints::default());
    assert_eq!(
        serde_json::to_value(&all_false).unwrap(),
        json!({
            "adult": false,
            "p2p": false,
            "configurable": false,
            "configurationRequired": false,
            "epgProvider": false,
        })
    );

    let mixed: ManifestBehaviorHints = serde_json::from_value(json!({
        "adult": "true",
        "p2p": false,
        "configurable": "false",
        "configurationRequired": true,
        "epgProvider": "true",
    }))
    .unwrap();
    assert_eq!(
        mixed,
        ManifestBehaviorHints {
            adult: true,
            p2p: false,
            configurable: false,
            configuration_required: true,
            epg_provider: true,
        }
    );
    assert_eq!(
        serde_json::to_value(&mixed).unwrap(),
        json!({
            "adult": true,
            "p2p": false,
            "configurable": false,
            "configurationRequired": true,
            "epgProvider": true,
        })
    );

    let omitted: ManifestBehaviorHints = serde_json::from_str("{}").unwrap();
    assert_eq!(omitted, ManifestBehaviorHints::default());
    assert_eq!(
        serde_json::to_value(&omitted).unwrap(),
        json!({
            "adult": false,
            "p2p": false,
            "configurable": false,
            "configurationRequired": false,
            "epgProvider": false,
        })
    );
}

#[test]
fn manifest_behavior_hints_rejects_invalid_values() {
    let fields = [
        "adult",
        "p2p",
        "configurable",
        "configurationRequired",
        "epgProvider",
    ];
    let invalid_values = [
        json!("TRUE"),
        json!(" true "),
        json!("yes"),
        json!("1"),
        json!(""),
        json!(1),
        json!(0),
        json!(null),
    ];

    for field in fields {
        for value in &invalid_values {
            let payload = json!({ field: value });
            assert!(
                serde_json::from_value::<ManifestBehaviorHints>(payload).is_err(),
                "expected {field} = {value} to fail deserialization",
            );
        }
    }
}
