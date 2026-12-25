//! The `resolveBindHost` cases of `src/core/bind-host.test.ts`. Its listener cases need the
//! channel and dashboard servers.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use sb_config::config::bind_host::{DEFAULT_BIND_HOST, resolve_bind_host};
use support::Project;

fn resolve(value: &str) -> Result<String, String> {
    resolve_bind_host(&Project::only(&[("BIND_HOST", value)])).map_err(|e| e.to_string())
}

#[test]
fn defaults_to_loopback_so_a_local_run_is_unchanged() {
    assert_eq!(DEFAULT_BIND_HOST, "127.0.0.1");
    assert_eq!(resolve_bind_host(&Project::only(&[])).unwrap(), "127.0.0.1");
}

#[test]
fn returns_a_configured_wildcard_address() {
    assert_eq!(resolve("0.0.0.0").as_deref(), Ok("0.0.0.0"));
    assert_eq!(resolve("::").as_deref(), Ok("::"));
    assert_eq!(resolve(" 10.1.2.3 ").as_deref(), Ok("10.1.2.3"));
}

#[test]
fn rejects_a_value_that_is_not_a_host() {
    for value in ["http://0.0.0.0:3100", "0.0.0.0 && rm -rf /", ""] {
        assert!(resolve(value).unwrap_err().contains("BIND_HOST"), "{value}");
    }
}

#[test]
fn is_what_the_config_exposes() {
    let config = Project::new().load(&[("BIND_HOST", "0.0.0.0")]);
    assert_eq!(config.bind_host, "0.0.0.0");
}
