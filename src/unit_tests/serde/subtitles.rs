use crate::types::resource::Subtitles;
use serde_test::{assert_tokens, Token};
use url::Url;

#[test]
fn subtitles() {
    assert_tokens(
        &Subtitles {
            id: "id".into(),
            lang: "lang".to_owned(),
            url: Url::parse("https://url").unwrap(),
            label: None,
            sub_group: None,
            sub_group_offset: None,
            fonts: vec![],
        },
        &[
            Token::Struct {
                name: "Subtitles",
                len: 3,
            },
            Token::Str("id"),
            Token::Str("id"),
            Token::Str("lang"),
            Token::Str("lang"),
            Token::Str("url"),
            Token::Str("https://url/"),
            Token::StructEnd,
        ],
    );
}

#[test]
fn subtitles_with_label() {
    assert_tokens(
        &Subtitles {
            id: "id".into(),
            lang: "eng".to_owned(),
            url: Url::parse("https://url").unwrap(),
            label: Some("eng #1 [opensubtitles] 1080p.BluRay".to_owned()),
            sub_group: None,
            sub_group_offset: None,
            fonts: vec![],
        },
        &[
            Token::Struct {
                name: "Subtitles",
                len: 4,
            },
            Token::Str("id"),
            Token::Str("id"),
            Token::Str("lang"),
            Token::Str("eng"),
            Token::Str("url"),
            Token::Str("https://url/"),
            Token::Str("label"),
            Token::Some,
            Token::Str("eng #1 [opensubtitles] 1080p.BluRay"),
            Token::StructEnd,
        ],
    );
}

#[test]
fn subtitles_with_auto_sync_evidence() {
    assert_tokens(
        &Subtitles {
            id: "id".into(),
            lang: "eng".to_owned(),
            url: Url::parse("https://url").unwrap(),
            label: None,
            sub_group: Some(0),
            sub_group_offset: Some(-250),
            fonts: vec![],
        },
        &[
            Token::Struct {
                name: "Subtitles",
                len: 5,
            },
            Token::Str("id"),
            Token::Str("id"),
            Token::Str("lang"),
            Token::Str("eng"),
            Token::Str("url"),
            Token::Str("https://url/"),
            Token::Str("subGroup"),
            Token::Some,
            Token::U32(0),
            Token::Str("subGroupOffset"),
            Token::Some,
            Token::I64(-250),
            Token::StructEnd,
        ],
    );
}
