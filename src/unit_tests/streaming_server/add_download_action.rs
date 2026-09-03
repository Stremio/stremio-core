use crate::runtime::msg::{ActionStreamingServer, AddDownloadArgs};

#[test]
fn add_download_accepts_legacy_string_args() {
    let action = serde_json::from_value::<ActionStreamingServer>(serde_json::json!({
        "action": "AddDownload",
        "args": "https://example.com/video.mp4"
    }))
    .expect("legacy add download action should deserialize");

    let ActionStreamingServer::AddDownload(args) = action else {
        panic!("expected add download action");
    };
    assert_eq!(args.url(), "https://example.com/video.mp4");
    assert_eq!(args.player_url(), None);
}

#[test]
fn add_download_accepts_player_url() {
    let action = serde_json::from_value::<ActionStreamingServer>(serde_json::json!({
        "action": "AddDownload",
        "args": {
            "url": "magnet:?xt=urn:btih:hash",
            "playerUrl": "stremio:///player/encoded-stream/stream-transport/meta-transport/movie/id/video"
        }
    }))
    .expect("detailed add download action should deserialize");

    let ActionStreamingServer::AddDownload(AddDownloadArgs::Detailed { url, player_url }) = action
    else {
        panic!("expected detailed add download action");
    };
    assert_eq!(url, "magnet:?xt=urn:btih:hash");
    assert_eq!(
        player_url.as_deref(),
        Some("stremio:///player/encoded-stream/stream-transport/meta-transport/movie/id/video")
    );
}
