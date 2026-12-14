use serde_json::json;

use crate::types::api::LibraryItemsResponse;

#[test]
fn library_items_response_skips_invalid_items() {
    let response = serde_json::from_value::<LibraryItemsResponse>(json!([
        {
            "_id": "",
            "removed": false,
            "temp": false,
            "_ctime": "",
            "_mtime": "",
            "state": {},
            "name": "",
            "type": ""
        },
        {
            "_id": "tt1",
            "removed": false,
            "temp": false,
            "_ctime": "2020-01-01T00:00:00Z",
            "_mtime": "2020-01-01T00:00:00Z",
            "state": {
                "timeWatched": 0,
                "timeOffset": 0,
                "overallTimeWatched": 0,
                "timesWatched": 0,
                "flaggedWatched": 0,
                "duration": 0
            },
            "name": "name",
            "type": "movie"
        }
    ]))
    .expect("Should skip the invalid item");

    assert_eq!(
        response
            .0
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>(),
        vec!["tt1"]
    );
}
