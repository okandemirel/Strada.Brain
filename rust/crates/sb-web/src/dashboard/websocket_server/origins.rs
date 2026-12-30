//! `splitAllowedOrigins`: how `WEBSOCKET_DASHBOARD_ALLOWED_ORIGINS` is read.

use sb_js::{to_lower_case, trim};

const LOOPBACK_NAMES: [&str; 4] = ["localhost", "127.0.0.1", "::1", "[::1]"];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SplitOrigins {
    pub trusted_origins: Vec<String>,
    pub allowed_hosts: Vec<String>,
    pub ignored_loopback: Vec<String>,
}

/// A complete origin is trusted on scheme, host and port. A bare host or `host:port` is still
/// honoured, except a bare loopback name, which is ignored.
pub fn split_allowed_origins<S: AsRef<str>>(entries: &[S]) -> SplitOrigins {
    let mut split = SplitOrigins::default();
    for raw in entries {
        let entry = trim(raw.as_ref());
        if entry.is_empty() {
            continue;
        }
        let list = if entry.contains("://") {
            &mut split.trusted_origins
        } else if LOOPBACK_NAMES.contains(&to_lower_case(entry).as_str()) {
            &mut split.ignored_loopback
        } else {
            &mut split.allowed_hosts
        };
        list.push(entry.to_owned());
    }
    split
}
