use serde_json::json;
use url::Url;

use crate::types::api::ProfilesAddonsResponse;

#[test]
fn profile_data_entry_deduplicates_addons_by_transport_url() {
    let response: ProfilesAddonsResponse = serde_json::from_value(json!({
        "profiles": {
            "profile_1": {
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
                ]
            }
        }
    }))
    .expect("Should deserialize ProfilesAddonsResponse");

    let entry = response
        .profiles
        .get("profile_1")
        .expect("Should contain profile_1");
    assert_eq!(entry.addons.len(), 2);
    assert_eq!(
        entry.addons[0].transport_url,
        Url::parse("https://addon-a.example/manifest.json").unwrap()
    );
    assert_eq!(entry.addons[0].manifest.name, "Addon A First");
    assert_eq!(
        entry.addons[1].transport_url,
        Url::parse("https://addon-b.example/manifest.json").unwrap()
    );
    assert_eq!(entry.addons[1].manifest.name, "Addon B");
}
