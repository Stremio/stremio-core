#[cfg(test)]
mod cft_test {

    use chrono::{TimeZone, Utc};
    use serde_json::json;
    use serde_test::{assert_ser_tokens, Token};
    use url::Url;

    use crate::types::api::CollectionResponse;

    #[test]
    fn collection_response() {
        let last_modified = Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap();

        assert_ser_tokens(
            &CollectionResponse {
                addons: vec![],
                last_modified,
            },
            &[
                Token::Struct {
                    name: "CollectionResponse",
                    len: 2,
                },
                Token::Str("addons"),
                Token::Seq { len: Some(0) },
                Token::SeqEnd,
                Token::Str("lastModified"),
                Token::Str("2020-01-01T00:00:00Z"),
                Token::StructEnd,
            ],
        );
    }

    #[test]
    fn collection_response_deduplicates_addons_by_transport_url() {
        let response: CollectionResponse = serde_json::from_value(json!({
            "addons": [
                {
                    "transportUrl": "https://addon-a.example/manifest.json",
                    "manifest": {
                        "id": "addon.a",
                        "version": "1.0.0",
                        "name": "Addon A First",
                        "resources": [],
                        "types": [],
                        "catalogs": []
                    }
                },
                {
                    "transportUrl": "https://addon-b.example/manifest.json",
                    "manifest": {
                        "id": "addon.b",
                        "version": "1.0.0",
                        "name": "Addon B",
                        "resources": [],
                        "types": [],
                        "catalogs": []
                    }
                },
                {
                    "transportUrl": "https://addon-a.example/manifest.json",
                    "manifest": {
                        "id": "addon.a",
                        "version": "2.0.0",
                        "name": "Addon A Duplicate",
                        "resources": [],
                        "types": [],
                        "catalogs": []
                    }
                }
            ],
            "lastModified": "2020-01-01T00:00:00Z"
        }))
        .expect("Should deserialize CollectionResponse");

        assert_eq!(response.addons.len(), 2);
        assert_eq!(
            response.addons[0].transport_url,
            Url::parse("https://addon-a.example/manifest.json").unwrap()
        );
        assert_eq!(response.addons[0].manifest.name, "Addon A First");
        assert_eq!(
            response.addons[1].transport_url,
            Url::parse("https://addon-b.example/manifest.json").unwrap()
        );
        assert_eq!(response.addons[1].manifest.name, "Addon B");
    }
}
