use serde_test::{assert_de_tokens, assert_ser_tokens, Configure, Token};
use url::Url;

use crate::{
    types::addon::{DescriptorPreview, ManifestPreview},
    unit_tests::serde::default_tokens_ext::DefaultTokens,
};

#[test]
fn descriptor_preview() {
    assert_ser_tokens(
        &DescriptorPreview {
            manifest: ManifestPreview::default(),
            transport_url: Url::parse("https://transport_url").unwrap(),
        }
        .compact(),
        &[
            vec![
                Token::Struct {
                    name: "DescriptorPreview",
                    len: 2,
                },
                Token::Str("manifest"),
            ],
            ManifestPreview::default_tokens(),
            vec![
                Token::Str("transportUrl"),
                Token::Str("https://transport_url/"),
                Token::StructEnd,
            ],
        ]
        .concat(),
    );
    assert_de_tokens(
        &DescriptorPreview {
            manifest: ManifestPreview::default(),
            transport_url: Url::parse("https://transport_url").unwrap(),
        }
        .compact(),
        &[
            Token::Struct {
                name: "DescriptorPreview",
                len: 2,
            },
            Token::Str("manifest"),
            Token::Struct {
                name: "ManifestPreview",
                len: 5,
            },
            Token::Str("id"),
            Token::Str(""),
            Token::Str("version"),
            Token::Str("0.0.1"),
            Token::Str("name"),
            Token::Str(""),
            Token::Str("types"),
            Token::Seq { len: Some(0) },
            Token::SeqEnd,
            Token::Str("behaviorHints"),
            Token::None,
            Token::StructEnd,
            Token::Str("transportUrl"),
            Token::Str("https://transport_url/"),
            Token::StructEnd,
        ],
    );
}
