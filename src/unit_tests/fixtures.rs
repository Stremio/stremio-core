use semver::Version;
use url::Url;

use crate::{
    models::ctx::Ctx,
    runtime::Env,
    types::{
        addon::{Descriptor, Manifest},
        content_settings::ContentSettingsBucket,
        events::DismissedEventsBucket,
        library::LibraryBucket,
        notifications::NotificationsBucket,
        profile::{Auth, AuthKey, GDPRConsent, Profile, User},
        search_history::SearchHistoryBucket,
        server_urls::ServerUrlsBucket,
        stream_presets::StreamPresetsBucket,
        streams::StreamsBucket,
    },
    unit_tests::TestEnv,
};

pub fn auth_fixture() -> Auth {
    Auth {
        key: AuthKey("auth_key".to_owned()),
        user: User {
            id: "user_id".into(),
            email: "user_email".to_owned(),
            fb_id: None,
            apple_id: None,
            avatar: None,
            last_modified: TestEnv::now(),
            date_registered: TestEnv::now(),
            trakt: None,
            premium_expire: None,
            gdpr_consent: GDPRConsent {
                tos: true,
                privacy: true,
                marketing: true,
                from: Some("tests".to_owned()),
            },
            ..Default::default()
        },
    }
}

pub fn addon_fixture(transport_url: &str) -> Descriptor {
    Descriptor {
        manifest: Manifest {
            id: "id".into(),
            version: Version::new(0, 0, 1),
            name: "name".to_owned(),
            contact_email: None,
            description: None,
            logo: None,
            background: None,
            types: vec![],
            resources: vec![],
            id_prefixes: None,
            catalogs: vec![],
            addon_catalogs: vec![],
            behavior_hints: Default::default(),
        },
        transport_url: Url::parse(transport_url).unwrap(),
        flags: Default::default(),
    }
}

pub fn ctx_fixture(profile: Profile, library: LibraryBucket) -> Ctx {
    Ctx::new(
        profile,
        library,
        StreamsBucket::default(),
        ContentSettingsBucket::default(),
        StreamPresetsBucket::default(),
        ServerUrlsBucket::new::<TestEnv>(None),
        NotificationsBucket::new::<TestEnv>(None, vec![]),
        SearchHistoryBucket::default(),
        DismissedEventsBucket::default(),
    )
}
