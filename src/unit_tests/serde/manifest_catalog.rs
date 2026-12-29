use crate::types::addon::{ManifestCatalog, ManifestExtra};
use serde_test::{assert_de_tokens, assert_tokens, Token};

#[test]
fn manifest_catalog() {
    assert_tokens(
        &vec![
            ManifestCatalog {
                id: "id".into(),
                r#type: "type".to_owned(),
                name: Some("name".to_owned()),
                extra: ManifestExtra::default(),
            },
            ManifestCatalog {
                id: "id".into(),
                r#type: "type".to_owned(),
                name: None,
                extra: ManifestExtra::default(),
            },
        ],
        &[
            Token::Seq { len: Some(2) },
            Token::Map { len: None },
            Token::Str("id"),
            Token::Str("id"),
            Token::Str("type"),
            Token::Str("type"),
            Token::Str("name"),
            Token::Some,
            Token::Str("name"),
            Token::Str("extra"),
            Token::Seq { len: Some(0) },
            Token::SeqEnd,
            Token::MapEnd,
            Token::Map { len: None },
            Token::Str("id"),
            Token::Str("id"),
            Token::Str("type"),
            Token::Str("type"),
            Token::Str("name"),
            Token::None,
            Token::Str("extra"),
            Token::Seq { len: Some(0) },
            Token::SeqEnd,
            Token::MapEnd,
            Token::SeqEnd,
        ],
    );
    assert_de_tokens(
        &ManifestCatalog {
            id: "id".into(),
            r#type: "type".to_owned(),
            name: None,
            extra: ManifestExtra::default(),
        },
        &[
            Token::Map { len: None },
            Token::Str("id"),
            Token::Str("id"),
            Token::Str("type"),
            Token::Str("type"),
            Token::Str("extra"),
            Token::Seq { len: Some(0) },
            Token::SeqEnd,
            Token::MapEnd,
        ],
    );
}

#[test]
fn manifest_catalog_accepts_quoted_extra_values() {
    use serde_json::json;

    use crate::types::addon::{ExtraProp, OptionsLimit};

    let catalog = |extra: serde_json::Value| {
        serde_json::from_value::<ManifestCatalog>(json!({
            "id": "top",
            "type": "movie",
            "extra": extra,
        }))
        .expect("ManifestCatalog should deserialize")
    };
    let full = |props: Vec<ExtraProp>| ManifestExtra::Full { props };
    let prop = |name: &str, is_required, options: &[&str], options_limit| ExtraProp {
        name: name.to_owned(),
        is_required,
        options: options.iter().map(|option| (*option).to_owned()).collect(),
        options_limit: OptionsLimit(options_limit),
    };

    let quoted = catalog(json!([
        { "name": "search", "isRequired": "true" },
        { "name": "genre", "isRequired": "false", "options": ["Action", "Drama"], "optionsLimit": "2" },
        { "name": "year", "optionsLimit": 3 },
    ]));
    assert_eq!(
        quoted.extra,
        full(vec![
            prop("search", true, &[], 1),
            prop("genre", false, &["Action", "Drama"], 2),
            prop("year", false, &[], 3),
        ]),
        "quoted isRequired and optionsLimit keep the catalog extras"
    );
    assert!(quoted.extra_name_required("search"));
    assert_eq!(
        serde_json::to_value(&quoted).unwrap()["extra"],
        json!([
            { "name": "search", "isRequired": true, "options": [], "optionsLimit": 1 },
            { "name": "genre", "isRequired": false, "options": ["Action", "Drama"], "optionsLimit": 2 },
            { "name": "year", "isRequired": false, "options": [], "optionsLimit": 3 },
        ]),
        "quoted values serialize as a boolean and a number"
    );

    for invalid in [
        json!({ "name": "search", "isRequired": "yes" }),
        json!({ "name": "search", "isRequired": "TRUE" }),
        json!({ "name": "search", "isRequired": 1 }),
        json!({ "name": "genre", "optionsLimit": "two" }),
        json!({ "name": "genre", "optionsLimit": "-1" }),
        json!({ "name": "genre", "optionsLimit": -1 }),
        json!({ "name": "genre", "optionsLimit": 1.5 }),
    ] {
        assert!(
            serde_json::from_value::<ExtraProp>(invalid.clone()).is_err(),
            "expected {invalid} to fail deserialization"
        );
    }
}
