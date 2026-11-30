use stremio_core::types::streaming_server::DownloadInfo;

fn download(total: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "total": total,
        "fileName": null,
        "downloaded": 0,
        "progress": 0,
        "speed": 0,
        "id": "download-id",
        "url": "magnet:?xt=urn:btih:download-id",
        "status": "running",
        "error": null,
        "subtitles": []
    })
}

#[test]
fn deserialize_null_download_total_as_zero() {
    let download = serde_json::from_value::<DownloadInfo>(download(serde_json::Value::Null))
        .expect("download with unknown total should deserialize");

    assert_eq!(download.total, 0);
    assert_eq!(
        serde_json::to_value(download).expect("download should serialize")["total"],
        serde_json::json!(0)
    );
}

#[test]
fn deserialize_download_with_known_total() {
    let download = serde_json::from_value::<DownloadInfo>(download(serde_json::json!(1024)))
        .expect("download with known total should deserialize");

    assert_eq!(download.total, 1024);
    assert_eq!(download.player_url, None);
}

#[test]
fn deserialize_download_player_url() {
    let mut value = download(serde_json::json!(1024));
    value["url"] = serde_json::json!("magnet:?xt=urn:btih:download-id");
    value["playerUrl"] = serde_json::json!(
        "stremio:///player/encoded-stream/stream-transport/meta-transport/movie/id/video"
    );
    let download = serde_json::from_value::<DownloadInfo>(value)
        .expect("download metadata should deserialize");

    assert_eq!(
        download.player_url.as_deref(),
        Some("stremio:///player/encoded-stream/stream-transport/meta-transport/movie/id/video")
    );
    assert_eq!(download.url, "magnet:?xt=urn:btih:download-id");
}
