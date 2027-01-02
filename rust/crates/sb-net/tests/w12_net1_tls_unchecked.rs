//! `NODE_TLS_REJECT_UNAUTHORIZED`: `"0"` and nothing else turns the check off, whoever connects.
//! The values and answers of `fixtures/sb-net/W12-NET1/tls.json`. In a file of its own: the
//! environment is the process's.

#![allow(clippy::unwrap_used, clippy::panic)]

mod w12_net1;

use sb_js::json::Value;
use sb_net::net::{Client, Fetch as _, RequestInit, Thrown, TlsTrust};
use sb_rt::run;
use w12_net1::{Certificates, Kind, fixture, listen, server_config, text};

fn set(value: &str) {
    let mut env = sb_log::runtime_paths::process_env();
    env.insert("NODE_TLS_REJECT_UNAUTHORIZED".to_owned(), value.to_owned());
    sb_log::runtime_paths::lay_env(&env, &[]);
}

#[test]
fn the_switch_is_read_at_each_connection() {
    let fixture = fixture();
    let certificates = Certificates::new();
    // One client for all of them, as Node keeps its one `fetch`.
    let client_trust = TlsTrust {
        extra_roots: certificates.trusted.clone(),
    };
    run(async move {
        let cases = fixture.get("unchecked").and_then(Value::as_array).unwrap();
        let client = Client::global_with(client_trust, None);
        for case in cases {
            let (value, name) = (
                text(case, "value").unwrap(),
                text(case, "certificate").unwrap(),
            );
            let config = server_config(&certificates, &name, &["http/1.1"], false);
            let url = format!("https://localhost:{}/", listen(Kind::Tls(config)));
            set(&value);
            let said = match client.fetch(&url, RequestInit::default()).await {
                Ok(response) => response.status.to_string(),
                Err(Thrown::Error(failed)) => failed.cause.unwrap().code().unwrap_or_default(),
                Err(other) => panic!("{other}"),
            };
            let recorded = case.get("fetch").unwrap();
            let want = match recorded.get("error") {
                Some(error) => text(error.get("cause").unwrap(), "code").unwrap(),
                None => "200".to_owned(),
            };
            assert_eq!(said, want, "{value:?} {name}");
        }
    })
    .unwrap();
}
