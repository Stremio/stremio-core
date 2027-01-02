use crate::types::api::DatastoreCommand;
use chrono::{TimeZone, Utc};
use serde_test::{assert_ser_tokens, Token};

#[test]
fn datastore_command() {
    assert_ser_tokens(
        &vec![
            DatastoreCommand::Meta { since: None },
            DatastoreCommand::Meta {
                since: Some(Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap()),
            },
            DatastoreCommand::Get {
                ids: vec!["id".to_owned()],
                all: true,
            },
            DatastoreCommand::Put { changes: vec![] },
        ],
        &[
            Token::Seq { len: Some(4) },
            Token::Struct {
                name: "DatastoreCommand",
                len: 0,
            },
            Token::StructEnd,
            Token::Struct {
                name: "DatastoreCommand",
                len: 1,
            },
            Token::Str("since"),
            Token::Some,
            Token::I64(1577836800000),
            Token::StructEnd,
            Token::Struct {
                name: "DatastoreCommand",
                len: 2,
            },
            Token::Str("ids"),
            Token::Seq { len: Some(1) },
            Token::Str("id"),
            Token::SeqEnd,
            Token::Str("all"),
            Token::Bool(true),
            Token::StructEnd,
            Token::Struct {
                name: "DatastoreCommand",
                len: 1,
            },
            Token::Str("changes"),
            Token::Seq { len: Some(0) },
            Token::SeqEnd,
            Token::StructEnd,
            Token::SeqEnd,
        ],
    );
}
