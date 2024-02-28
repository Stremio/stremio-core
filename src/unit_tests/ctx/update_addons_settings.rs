use stremio_derive::Model;

use crate::{
    models::ctx::Ctx,
    runtime::Runtime,
    types::{
        addons_settings::AddonsSettingsBucket,
        profile::{Auth, AuthKey, Profile},
    },
    unit_tests::TestEnv,
};

#[test]
fn test_update_catalog_settings_position() {
    #[derive(Model, Clone, Debug)]
    #[model(TestEnv)]
    struct TestModel {
        ctx: Ctx,
    }

    let _env_mutex = TestEnv::reset().expect("Should have exclusive lock to TestEnv");

    let addons_settings = AddonsSettingsBucket::default();

    let (runtime, _rx) = Runtime::<TestEnv, _>::new(
        TestModel {
            ctx: Ctx {
                profile: Profile {
                    auth: Some(Auth {
                        key: AuthKey("auth_key".to_owned()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                addons_settings,
                ..Ctx::default()
            },
        },
        vec![],
        1000,
    );

    println!("{:?}", runtime.model().unwrap().ctx.profile.addons);
    println!("{:?}", runtime.model().unwrap().ctx.addons_settings.items);
}
