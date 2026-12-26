//! `src/core/bind-host.test.ts`: the one case about the web channel.

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;

use common::web::Setup;
use sb_contracts::channels::channel_core_interface::IChannelCore;

#[test]
fn the_web_channel_binds_the_configured_host() {
    sb_rt::run(async {
        let (channel, _dir) = Setup {
            port: 0.0,
            dashboard_port: 0.0,
            env: vec![("BIND_HOST".to_owned(), "0.0.0.0".to_owned())],
            ..Default::default()
        }
        .build();
        channel.connect().await.unwrap();
        assert_eq!(
            channel.test_bound_address(),
            Some(std::net::IpAddr::from([0, 0, 0, 0]))
        );
        channel.disconnect().await.unwrap();
    })
    .unwrap();
}
