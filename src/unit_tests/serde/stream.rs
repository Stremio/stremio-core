use serde_test::{assert_de_tokens, assert_tokens, Configure, Token};

use crate::{
    types::{
        resource::{Stream, StreamBehaviorHints, StreamSource, Subtitles},
        streams::ConvertedStreamSource,
    },
    unit_tests::serde::default_tokens_ext::{DefaultFlattenTokens, DefaultTokens},
};

#[test]
fn stream() {
    assert_tokens(
        &vec![
            Stream {
                source: StreamSource::default(),
                name: None,
                description: None,
                thumbnail: None,
                badges: vec![],
                subtitles: vec![],
                behavior_hints: StreamBehaviorHints::default(),
            },
            Stream {
                source: StreamSource::default(),
                name: Some("name".to_owned()),
                description: Some("description".to_owned()),
                thumbnail: Some("thumbnail".to_owned()),
                badges: vec![],
                subtitles: vec![Subtitles::default()],
                behavior_hints: StreamBehaviorHints {
                    not_web_ready: true,
                    ..StreamBehaviorHints::default()
                },
            },
        ]
        .readable(),
        &[
            vec![Token::Seq { len: Some(2) }],
            vec![Token::Map { len: None }],
            StreamSource::default_flatten_tokens(),
            vec![Token::MapEnd],
            vec![Token::Map { len: None }],
            StreamSource::default_flatten_tokens(),
            vec![
                Token::Str("name"),
                Token::Some,
                Token::Str("name"),
                Token::Str("description"),
                Token::Some,
                Token::Str("description"),
                Token::Str("thumbnail"),
                Token::Some,
                Token::Str("thumbnail"),
                Token::Str("subtitles"),
                Token::Some,
                Token::Seq { len: Some(1) },
            ],
            Subtitles::default_tokens(),
            vec![
                Token::SeqEnd,
                Token::Str("behaviorHints"),
                Token::Some,
                Token::Map { len: None },
                Token::Str("notWebReady"),
                Token::Bool(true),
                Token::MapEnd,
                Token::MapEnd,
                Token::SeqEnd,
            ],
        ]
        .concat(),
    );
    assert_de_tokens(
        &Stream {
            source: StreamSource::default(),
            name: None,
            description: None,
            thumbnail: None,
            badges: vec![],
            subtitles: vec![],
            behavior_hints: StreamBehaviorHints::default(),
        }
        .readable(),
        &[
            vec![Token::Map { len: None }],
            StreamSource::default_flatten_tokens(),
            vec![
                Token::Str("name"),
                Token::None,
                Token::Str("description"),
                Token::None,
                Token::Str("thumbnail"),
                Token::None,
                Token::Str("subtitles"),
                Token::None,
                Token::Str("behaviorHints"),
                Token::None,
            ],
            // StreamBehaviorHints::default_tokens(),
            vec![Token::MapEnd],
        ]
        .concat(),
    );
}

#[test]
fn stream_badges() {
    let badges = serde_json::json!([
        { "image": "https://example.com/hd.png" },
        { "icon": "https://example.com/sound.png" },
        { "label": "4K" },
        { "icon": "https://example.com/audio.png", "label": "5.1" },
        { "image": "https://example.com/hdr.png", "label": "HDR" }
    ]);
    let stream: Stream = serde_json::from_value(serde_json::json!({
        "url": "https://example.com/stream.mp4",
        "badges": badges
    }))
    .unwrap();

    assert_eq!(serde_json::to_value(&stream).unwrap()["badges"], badges);

    let converted = stream.to_converted(ConvertedStreamSource::Url {
        url: "https://example.com/converted.mp4".parse().unwrap(),
    });
    assert_eq!(converted.badges, stream.badges);

    let plain = Stream {
        badges: vec![],
        ..stream.clone()
    };
    assert_ne!(stream, plain);
    assert!(stream.is_playback_match(&plain));
    assert_eq!(stream.encode().unwrap(), plain.encode().unwrap());
    assert!(!stream.is_playback_match(&Stream {
        name: Some("Other stream".to_owned()),
        ..plain
    }));
}

#[test]
fn invalid_stream_badges_are_skipped() {
    let stream: Stream = serde_json::from_value(serde_json::json!({
        "url": "https://example.com/stream.mp4",
        "badges": [
            {"label": "4K"},
            {},
            {"image": "https://example.com/hd.png", "icon": "https://example.com/sound.png"},
            {"icon": "invalid"},
            {"label": 42},
            ["not a badge"],
            null,
            {"label": "HDR"}
        ]
    }))
    .unwrap();
    assert_eq!(
        serde_json::to_value(stream).unwrap()["badges"],
        serde_json::json!([{"label": "4K"}, {"label": "HDR"}])
    );

    for badges in serde_json::json!([null, {}, "4K", []]).as_array().unwrap() {
        let stream: Stream = serde_json::from_value(serde_json::json!({
            "url": "https://example.com/stream.mp4",
            "badges": badges
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_value(stream).unwrap(),
            serde_json::json!({"url": "https://example.com/stream.mp4"})
        );
    }
}
