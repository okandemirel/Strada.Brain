//! `security/origin-validation.test.ts`.

use sb_js::whatwg_url::parse_url;
use sb_security::security::origin_validation::{
    OriginCheckOptions, effective_origin_port, is_allowed_origin, normalize_origin,
};

fn strings(all: &[&str]) -> Vec<String> {
    all.iter().map(|s| (*s).to_owned()).collect()
}

fn on(self_port: u16) -> OriginCheckOptions {
    OriginCheckOptions {
        self_port: f64::from(self_port),
        extra_ports: Vec::new(),
        allowed_hosts: Vec::new(),
        trusted_origins: Vec::new(),
    }
}

/// The protected server in these tests listens on 3000.
fn own() -> OriginCheckOptions {
    on(3000)
}

fn hosts(allowed: &[&str]) -> OriginCheckOptions {
    OriginCheckOptions {
        allowed_hosts: strings(allowed),
        ..own()
    }
}

fn extra(ports: &[u16]) -> OriginCheckOptions {
    OriginCheckOptions {
        extra_ports: ports.iter().map(|&p| f64::from(p)).collect(),
        ..on(3100)
    }
}

fn trusted(origins: &[&str]) -> OriginCheckOptions {
    OriginCheckOptions {
        trusted_origins: strings(origins),
        ..own()
    }
}

fn dev() -> OriginCheckOptions {
    trusted(&["http://localhost:5173"])
}

fn yes(origin: &str, options: &OriginCheckOptions) {
    assert!(is_allowed_origin(Some(origin), options), "{origin:?}");
}

fn no(origin: &str, options: &OriginCheckOptions) {
    assert!(!is_allowed_origin(Some(origin), options), "{origin:?}");
}

#[test]
fn should_accept_undefined_origin() {
    assert!(is_allowed_origin(None, &own()));
}

#[test]
fn should_accept_undefined_origin_with_custom_allowed_list() {
    assert!(is_allowed_origin(None, &hosts(&["example.com"])));
}

#[test]
fn should_reject_empty_string_origin() {
    no("", &own());
}

#[test]
fn should_reject_null_string_origin() {
    no("null", &own());
}

#[test]
fn should_accept_every_loopback_spelling_on_its_own_port() {
    yes("http://localhost:3000", &own());
    yes("http://127.0.0.1:3000", &own());
    yes("http://[::1]:3000", &own());
    yes("https://localhost:3000", &own());
}

#[test]
fn should_accept_a_port_less_origin_when_the_default_port_is_the_servers() {
    yes("http://localhost", &on(80));
    yes("https://localhost", &on(443));
    yes("ws://127.0.0.1", &on(80));
    yes("wss://127.0.0.1", &on(443));
}

#[test]
fn should_accept_ws_and_wss_on_the_servers_own_port() {
    yes("ws://localhost:3000", &own());
    yes("wss://127.0.0.1:3000", &own());
}

#[test]
fn effective_origin_port_fills_in_the_schemes_default_port() {
    for (url, port) in [
        ("http://localhost", "80"),
        ("https://localhost", "443"),
        ("ws://localhost", "80"),
        ("wss://localhost", "443"),
        ("http://localhost:8080", "8080"),
    ] {
        let parsed = parse_url(url, None).expect("a URL");
        assert_eq!(effective_origin_port(&parsed), port, "{url}");
    }
}

#[test]
fn should_reject_a_loopback_origin_on_a_different_port() {
    no("http://localhost:9999", &own());
    no("http://127.0.0.1:5173", &own());
    no("http://[::1]:8080", &own());
}

#[test]
fn should_reject_a_port_less_loopback_origin_when_the_default_port_is_not_the_servers() {
    no("http://localhost", &own());
    no("https://127.0.0.1", &own());
}

#[test]
fn should_reject_a_loopback_websocket_origin_on_a_different_port() {
    no("ws://localhost:8080", &own());
}

#[test]
fn should_reject_a_schemes_default_port_that_merely_looks_adjacent() {
    no("http://localhost:443", &own());
    no("http://127.0.0.1:80", &own());
}

#[test]
fn should_accept_a_loopback_origin_on_an_explicitly_trusted_extra_port() {
    yes("http://localhost:3000", &extra(&[3000]));
    yes("http://127.0.0.1:3100", &extra(&[3000]));
}

#[test]
fn should_still_reject_a_loopback_origin_on_a_port_nobody_named() {
    no("http://localhost:9999", &extra(&[3000]));
}

#[test]
fn should_not_treat_an_empty_extra_ports_list_as_a_wildcard() {
    no("http://localhost:9999", &extra(&[]));
}

#[test]
fn should_reject_external_https_origin() {
    no("https://example.com", &own());
}

#[test]
fn should_reject_external_http_origin() {
    no("http://evil.com", &own());
}

#[test]
fn should_reject_an_external_origin_even_on_the_servers_own_port() {
    no("http://evil.com:3000", &own());
}

#[test]
fn should_reject_external_origin_with_path() {
    no("https://example.com/callback", &own());
}

#[test]
fn should_reject_ip_address_that_is_not_loopback() {
    no("http://192.168.1.1:3000", &own());
}

#[test]
fn should_reject_0_0_0_0() {
    no("http://0.0.0.0:3000", &own());
}

#[test]
fn should_reject_private_network_ips() {
    no("http://10.0.0.1:3000", &own());
    no("http://172.16.0.1:3000", &own());
}

#[test]
fn should_reject_non_url_strings() {
    no("not-a-url", &own());
}

#[test]
fn should_reject_origin_with_only_protocol() {
    no("http://", &own());
}

#[test]
fn should_reject_origin_with_spaces() {
    no("http://local host", &own());
}

#[test]
fn should_reject_random_garbage() {
    no("!!!@@@###", &own());
}

#[test]
fn should_accept_hostname_in_allowed_list() {
    yes("https://myapp.local", &hosts(&["myapp.local"]));
}

#[test]
fn should_accept_host_port_in_allowed_list() {
    yes("https://myapp.local:3100", &hosts(&["myapp.local:3100"]));
}

#[test]
fn a_bare_hostname_in_the_list_trusts_that_host_on_any_port() {
    yes("https://myapp.local:3100", &hosts(&["myapp.local"]));
}

#[test]
fn a_host_port_entry_does_not_trust_the_same_host_on_another_port() {
    no("https://myapp.local:9999", &hosts(&["myapp.local:3100"]));
}

#[test]
fn should_reject_origin_not_in_custom_allowed_list() {
    no("https://evil.com", &hosts(&["myapp.local"]));
}

#[test]
fn a_custom_list_does_not_open_other_loopback_ports() {
    no("http://localhost:9999", &hosts(&["myapp.local"]));
}

#[test]
fn the_servers_own_origin_stays_trusted_alongside_a_custom_list() {
    yes("http://localhost:3000", &hosts(&["myapp.local"]));
}

#[test]
fn should_handle_multiple_allowed_hostnames() {
    let allowed = hosts(&["app1.local", "app2.local", "staging.example.com"]);
    yes("https://app1.local", &allowed);
    yes("https://app2.local", &allowed);
    yes("https://staging.example.com", &allowed);
    no("https://prod.example.com", &allowed);
}

#[test]
fn should_handle_empty_allowed_list() {
    yes("http://localhost:3000", &hosts(&[]));
    no("http://localhost:9999", &hosts(&[]));
    no("https://example.com", &hosts(&[]));
}

#[test]
fn accepts_the_configured_dev_proxy_origin_and_the_bound_port() {
    yes("http://localhost:5173", &dev());
    yes("http://localhost:3000", &dev());
}

#[test]
fn treats_an_implicit_default_port_as_the_port_the_browser_sends() {
    let options = trusted(&["https://portal.example"]);
    yes("https://portal.example", &options);
    yes("https://portal.example:443", &options);
    no("https://portal.example:8443", &options);
}

#[test]
fn matches_the_complete_origin() {
    no("https://localhost:5173", &dev());
    no("http://localhost:5174", &dev());
    no("http://127.0.0.1:5173", &dev());
    no("http://evil.example:5173", &dev());
}

#[test]
fn does_not_turn_an_unrelated_loopback_port_into_a_trusted_one() {
    no("http://localhost:9999", &dev());
    no("http://localhost", &dev());
}

#[test]
fn ignores_a_malformed_entry_instead_of_widening_the_rule() {
    let options = trusted(&["localhost:5173", "", "not a url"]);
    no("http://localhost:5173", &options);
    yes("http://localhost:3000", &options);
}

#[test]
fn normalize_origin_states_the_one_comparable_form_or_nothing() {
    for (value, form) in [
        ("http://LocalHost:5173", Some("http://localhost:5173")),
        (
            "https://portal.example/monitor?x=1",
            Some("https://portal.example:443"),
        ),
        ("ws://127.0.0.1", Some("ws://127.0.0.1:80")),
        ("localhost:5173", None),
        ("not a url", None),
        ("file:///etc/passwd", None),
    ] {
        assert_eq!(normalize_origin(value).as_deref(), form, "{value}");
    }
}
