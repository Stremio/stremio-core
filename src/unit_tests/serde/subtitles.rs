use serde_json::json;
use serde_test::{assert_tokens, Token};
use url::Url;

use crate::types::{
    addon::ResourceResponse,
    resource::{Stream, Subtitles},
};

#[test]
fn subtitles() {
    assert_tokens(
        &Subtitles {
            id: "id".into(),
            lang: "lang".to_owned(),
            url: Url::parse("https://url").unwrap(),
            label: None,
            release_label: None,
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
            release_label: None,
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
fn subtitles_with_fonts() {
    assert_tokens(
        &Subtitles {
            id: "id".into(),
            lang: "eng".to_owned(),
            url: Url::parse("https://url").unwrap(),
            label: None,
            release_label: None,
            sub_group: None,
            sub_group_offset: None,
            fonts: vec![
                Url::parse("https://example.com/font.ttf").unwrap(),
                Url::parse("https://example.com/font.otf").unwrap(),
            ],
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
            Token::Str("fonts"),
            Token::Seq { len: Some(2) },
            Token::Str("https://example.com/font.ttf"),
            Token::Str("https://example.com/font.otf"),
            Token::SeqEnd,
            Token::StructEnd,
        ],
    );
}

#[test]
fn subtitles_preserve_labels_and_separate_supplied_release_details() {
    let cases = [
        (
            json!({
                "label": "English SDH",
                "subtitleFileName": "Movie.BluRay.srt",
                "movieReleaseName": "Movie.WEB-DL"
            }),
            Some("English SDH"),
            Some("Movie.BluRay.srt"),
        ),
        (
            json!({
                "subtitleFileName": "Movie.BluRay.srt",
                "movieReleaseName": "Movie.WEB-DL"
            }),
            None,
            Some("Movie.BluRay.srt"),
        ),
        (
            json!({
                "label": null,
                "subtitleFileName": null,
                "movieReleaseName": "Movie.WEB-DL"
            }),
            None,
            Some("Movie.WEB-DL"),
        ),
        (json!({}), None, None),
        (
            json!({
                "label": "",
                "subtitleFileName": "Movie.BluRay.srt"
            }),
            Some(""),
            Some("Movie.BluRay.srt"),
        ),
    ];

    for (fields, expected_label, expected_release_label) in cases {
        let mut input = json!({
            "id": "subtitle-1",
            "lang": "eng",
            "url": "https://example.com/subtitle.srt",
            "subGroup": 0,
            "subGroupOffset": 1200,
            "fonts": ["https://example.com/font.ttf"]
        });
        input
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        let subtitle: Subtitles = serde_json::from_value(input).unwrap();
        assert_eq!(subtitle.label.as_deref(), expected_label);
        assert_eq!(subtitle.release_label.as_deref(), expected_release_label);
        assert_eq!(subtitle.id, "subtitle-1");
        assert_eq!(subtitle.lang, "eng");
        assert_eq!(subtitle.url.as_str(), "https://example.com/subtitle.srt");
        assert_eq!(subtitle.sub_group, Some(0));
        assert_eq!(subtitle.sub_group_offset, Some(1200));
        assert_eq!(subtitle.fonts.len(), 1);
        let output = serde_json::to_value(&subtitle).unwrap();
        assert!(output.get("subtitleFileName").is_none());
        assert!(output.get("movieReleaseName").is_none());
        assert_eq!(
            serde_json::from_value::<Subtitles>(output).unwrap(),
            subtitle
        );
    }
}

#[test]
fn subtitle_release_labels_reach_addon_and_stream_consumers() {
    let subtitles = json!([
        {
            "id": "bluray",
            "lang": "eng",
            "url": "https://example.com/bluray.srt",
            "subtitleFileName": "Movie.BluRay.srt"
        },
        {
            "id": "web",
            "lang": "eng",
            "url": "https://example.com/web.srt",
            "movieReleaseName": "Movie.WEB-DL"
        }
    ]);
    let response: ResourceResponse =
        serde_json::from_value(json!({ "subtitles": subtitles.clone() })).unwrap();
    let ResourceResponse::Subtitles {
        subtitles: addon_subtitles,
    } = response
    else {
        panic!("Expected an addon subtitle response");
    };
    let stream: Stream = serde_json::from_value(json!({
        "url": "https://example.com/video.mkv",
        "subtitles": subtitles
    }))
    .unwrap();
    assert_eq!(addon_subtitles, stream.subtitles);
    assert_eq!(addon_subtitles[0].label, None);
    assert_eq!(addon_subtitles[1].label, None);
    assert_eq!(
        addon_subtitles[0].release_label.as_deref(),
        Some("Movie.BluRay.srt")
    );
    assert_eq!(
        addon_subtitles[1].release_label.as_deref(),
        Some("Movie.WEB-DL")
    );
}
