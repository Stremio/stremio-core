use crate::{
    constants::{CINEMETA_URL, META_RESOURCE_NAME, OFFICIAL_ADDONS, STREAM_RESOURCE_NAME},
    models::{
        ctx::Ctx,
        meta_details::{MetaDetails, Selected},
    },
    runtime::{
        msg::{Action, ActionLoad, ActionMetaDetails},
        EnvFutureExt, Runtime, RuntimeAction, TryEnvFuture,
    },
    types::{
        addon::{Descriptor, Manifest, ResourcePath, ResourceResponse},
        profile::Profile,
        resource::{MetaItem, MetaItemPreview, Stream, StreamBadge, StreamSource, Video},
        streams::{StreamsBucket, StreamsItem, StreamsItemKey},
    },
    unit_tests::{default_fetch_handler, Request, TestEnv, FETCH_HANDLER},
};
use chrono::{DateTime, Utc};
use futures::future;
use std::any::Any;
use stremio_derive::Model;
use url::Url;

#[derive(Model, Default, Clone, Debug)]
#[model(TestEnv)]
struct TestModel {
    ctx: Ctx,
    meta_details: MetaDetails,
}

fn create_stream(url: &str) -> Stream {
    Stream {
        source: StreamSource::Url {
            url: Url::parse(url).unwrap(),
        },
        name: None,
        description: None,
        thumbnail: None,
        badges: vec![],
        subtitles: vec![],
        behavior_hints: Default::default(),
    }
}

fn badged_stream(label: &str) -> Stream {
    Stream {
        badges: vec![StreamBadge::Label {
            label: label.to_owned(),
        }],
        ..create_stream("https://example.com/new.mkv")
    }
}

fn fetch_handler(request: Request) -> TryEnvFuture<Box<dyn Any + Send>> {
    match request {
        Request { url, .. } if url == "https://v3-cinemeta.strem.io/meta/series/tt123456.json" => {
            future::ok(Box::new(ResourceResponse::Meta {
                meta: MetaItem {
                    preview: MetaItemPreview {
                        id: "tt123456".to_owned(),
                        r#type: "series".to_owned(),
                        ..Default::default()
                    },
                    videos: vec![Video {
                        id: "tt123456:1:1".to_owned(),
                        streams: vec![
                            create_stream("https://example.com/old.mkv"),
                            badged_stream("HD"),
                        ],
                        ..Default::default()
                    }],
                },
            }) as Box<dyn Any + Send>)
            .boxed_env()
        }
        Request { url, .. }
            if url == "https://addon.example/stream/series/tt123456%3A1%3A1.json" =>
        {
            future::ok(Box::new(ResourceResponse::Streams {
                streams: vec![badged_stream("4K")],
            }) as Box<dyn Any + Send>)
            .boxed_env()
        }
        _ => default_fetch_handler(request),
    }
}

#[test]
fn external_player_stream_opened_replaces_last_used_stream() {
    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");
    *FETCH_HANDLER.write().unwrap() = Box::new(fetch_handler);

    let key = StreamsItemKey {
        meta_id: "tt123456".to_owned(),
        video_id: "tt123456:1:1".to_owned(),
    };
    let old_streams_item = StreamsItem {
        stream: create_stream("https://example.com/old.mkv"),
        r#type: "series".to_owned(),
        meta_id: key.meta_id.to_owned(),
        video_id: key.video_id.to_owned(),
        meta_transport_url: CINEMETA_URL.to_owned(),
        stream_transport_url: CINEMETA_URL.to_owned(),
        state: None,
        mtime: DateTime::<Utc>::default(),
    };
    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile: Profile {
                    addons: OFFICIAL_ADDONS
                        .iter()
                        .filter(|addon| addon.transport_url == *CINEMETA_URL)
                        .cloned()
                        .chain([Descriptor {
                            transport_url: "https://addon.example/manifest.json".parse().unwrap(),
                            manifest: Manifest {
                                id: "addon".to_owned(),
                                types: vec!["series".to_owned()],
                                resources: vec!["stream".into()],
                                ..Default::default()
                            },
                            flags: Default::default(),
                        }])
                        .collect(),
                    ..Default::default()
                },
                streams: StreamsBucket {
                    uid: None,
                    items: vec![(key.to_owned(), old_streams_item)]
                        .into_iter()
                        .collect(),
                },
                ..Default::default()
            },
            meta_details: Default::default(),
        },
        vec![],
        1000,
    );

    TestEnv::run(|| {
        runtime.dispatch(RuntimeAction {
            field: None,
            action: Action::Load(ActionLoad::MetaDetails(Selected {
                meta_path: ResourcePath {
                    resource: META_RESOURCE_NAME.to_owned(),
                    r#type: "series".to_owned(),
                    id: "tt123456".to_owned(),
                    extra: vec![],
                },
                stream_path: Some(ResourcePath {
                    resource: STREAM_RESOURCE_NAME.to_owned(),
                    r#type: "series".to_owned(),
                    id: "tt123456:1:1".to_owned(),
                    extra: vec![],
                }),
                guess_stream: false,
            })),
        });
    });
    for (stream, expected_addon) in [
        (
            create_stream("https://example.com/new.mkv"),
            CINEMETA_URL.as_str(),
        ),
        (badged_stream("4K"), "https://addon.example/manifest.json"),
    ] {
        TestEnv::run(|| {
            runtime.dispatch(RuntimeAction {
                field: None,
                action: Action::MetaDetails(ActionMetaDetails::ExternalPlayerStreamOpened(
                    stream.clone(),
                )),
            });
        });

        let model = runtime.model().unwrap();
        let item = &model.ctx.streams.items[&key];
        assert_eq!(item.stream, stream);
        assert_eq!(item.stream_transport_url.as_str(), expected_addon);
    }
}
