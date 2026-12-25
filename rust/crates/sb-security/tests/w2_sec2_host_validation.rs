//! `security/host-validation.test.ts`.

use sb_security::security::host_validation::{
    HostCheckOptions, is_allowed_host_header, resolve_allowed_hosts,
};

fn allowed(host: &str) -> bool {
    is_allowed_host_header(Some(host), &HostCheckOptions::default())
}

fn strings(all: &[&str]) -> Vec<String> {
    all.iter().map(|s| (*s).to_owned()).collect()
}

fn naming(allowed_hosts: &[&str]) -> HostCheckOptions {
    HostCheckOptions {
        allowed_hosts: strings(allowed_hosts),
        ..HostCheckOptions::default()
    }
}

fn trusting(trusted_origins: &[&str]) -> HostCheckOptions {
    HostCheckOptions {
        trusted_origins: strings(trusted_origins),
        ..HostCheckOptions::default()
    }
}

fn with(host: &str, options: &HostCheckOptions) -> bool {
    is_allowed_host_header(Some(host), options)
}

/// `resolveAllowedHosts(env)` over these variables.
fn resolved(env: &[(&str, &str)]) -> Vec<String> {
    resolve_allowed_hosts(|name| {
        env.iter()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| (*v).to_owned())
    })
}

#[test]
fn serves_without_any_configuration() {
    for host in [
        "localhost:3000",
        "LOCALHOST:3100",
        "localhost",
        "127.0.0.1:3000",
        "127.0.0.1",
        "[::1]:3000",
        "[::1]",
        // An IP literal can never be a rebound DNS name.
        "192.168.1.10:3000",
        "[fe80::1]:3100",
        // Port mappings, the Vite dev proxy and `$host` forwarding change the port.
        "localhost:5173",
    ] {
        assert!(allowed(host), "{host}");
    }
}

#[test]
fn serves_a_request_without_a_host_header() {
    assert!(is_allowed_host_header(None, &HostCheckOptions::default()));
}

#[test]
fn refuses_when_nothing_names_it() {
    for host in [
        "evil.test:3000",
        "evil.test",
        "127.0.0.1.evil.test",
        "localhost.evil.test:3000",
        "strada-brain:9090",
        "",
        "localhost:3000 evil",
        "user@localhost:3000",
        "localhost/x",
        "[not-an-ip]:3000",
    ] {
        assert!(!allowed(host), "{host:?}");
    }
}

#[test]
fn serves_an_operator_configured_bare_hostname_on_any_port() {
    let opts = naming(&["strada.example", "strada-brain"]);
    assert!(with("strada.example", &opts));
    assert!(with("STRADA.example:8443", &opts));
    assert!(with("strada-brain:9090", &opts));
    assert!(!with("other.example", &opts));
}

#[test]
fn serves_a_configured_host_port_on_exactly_that_port() {
    let opts = naming(&["strada.example:8443"]);
    assert!(with("strada.example:8443", &opts));
    assert!(!with("strada.example:9443", &opts));
    assert!(!with("strada.example", &opts));
}

#[test]
fn serves_the_hostname_of_a_configured_trusted_origin() {
    let opts = trusting(&["https://portal.example"]);
    assert!(with("portal.example", &opts));
    assert!(with("portal.example:443", &opts));
    assert!(!with("evil.example", &opts));
}

#[test]
fn accepts_a_complete_origin_in_allowed_hosts_as_its_hostname() {
    // WEBSOCKET_DASHBOARD_ALLOWED_ORIGINS may hold either form.
    assert!(with(
        "dash.example:3100",
        &naming(&["https://dash.example"])
    ));
}

#[test]
fn is_empty_when_http_allowed_hosts_is_unset() {
    assert_eq!(resolved(&[]), Vec::<String>::new());
}

#[test]
fn splits_trims_and_drops_malformed_entries_instead_of_widening() {
    assert_eq!(
        resolved(&[(
            "HTTP_ALLOWED_HOSTS",
            " strada-brain, ,portal.example:8443,bad host,https://x.example "
        )]),
        ["strada-brain", "portal.example:8443", "https://x.example"]
    );
}

#[test]
fn serves_a_bind_host_hostname() {
    let hosts = resolved(&[("BIND_HOST", "workstation.lan")]);
    assert_eq!(hosts, ["workstation.lan"]);
    let options = HostCheckOptions {
        allowed_hosts: hosts,
        ..HostCheckOptions::default()
    };
    assert!(with("workstation.lan:3000", &options));
    // An IP or wildcard bind address adds nothing an IP-literal Host did not already get.
    assert_eq!(resolved(&[("BIND_HOST", "::")]), Vec::<String>::new());
}
