//! Whose pages may talk to this server: the `Host` it answers for and the origins it trusts.

use std::rc::Rc;

use sb_js::trim;
use sb_security::security::host_validation::{HostCheckOptions, is_allowed_host_header};
use sb_security::security::origin_validation::{
    OriginCheckOptions, is_allowed_origin, normalize_origin,
};

use super::super::super::transport::http::Request;
use super::super::WebChannel;

impl WebChannel {
    /// The configured origins the portal is reached through; an entry that is no complete origin
    /// is dropped.
    fn trusted_origins(&self) -> Rc<Vec<String>> {
        let cached = self.0.trusted_origins.borrow().clone();
        if let Some(cached) = cached {
            return cached;
        }
        let configured = self.0.options.trusted_origins.clone().unwrap_or_else(|| {
            self.0
                .env
                .get("WEB_TRUSTED_ORIGINS")
                .map_or("", String::as_str)
                .split(',')
                .map(str::to_owned)
                .collect()
        });
        let origins = Rc::new(
            configured
                .iter()
                .map(|entry| trim(entry).to_owned())
                .filter(|entry| !entry.is_empty() && normalize_origin(entry).is_some())
                .collect::<Vec<_>>(),
        );
        *self.0.trusted_origins.borrow_mut() = Some(origins.clone());
        origins
    }

    fn allows_origin(&self, value: &str, trusted_origins: Vec<String>) -> bool {
        is_allowed_origin(
            Some(value),
            &OriginCheckOptions {
                self_port: f64::from(self.bound_port()),
                extra_ports: Vec::new(),
                allowed_hosts: Vec::new(),
                trusted_origins,
            },
        )
    }

    /// This server's bound origin, or a configured one.
    pub(super) fn is_self_origin(&self, value: &str) -> bool {
        self.allows_origin(value, self.trusted_origins().to_vec())
    }

    /// The origin or referer the dashboard is handed for the browser's: its gate trusts loopback
    /// ports only, so this portal vouches for a configured one with its own.
    pub(super) fn dashboard_facing_origin(&self, value: Option<String>) -> Option<String> {
        let value = value?;
        if self.allows_origin(&value, Vec::new()) {
            return Some(value);
        }
        self.is_self_origin(&value)
            .then(|| format!("http://127.0.0.1:{}", self.bound_port()))
    }

    pub(in super::super) fn accepts_host(&self, req: &Request) -> bool {
        is_allowed_host_header(
            req.header("host").as_deref(),
            &HostCheckOptions {
                allowed_hosts: self.0.allowed_hosts.clone(),
                trusted_origins: self.trusted_origins().to_vec(),
            },
        )
    }

    /// The WebSocket handshake gate: no `Origin` is no browser.
    pub(in super::super) fn accepts_ws_origin(&self, req: &Request) -> bool {
        req.header("origin")
            .is_none_or(|origin| self.is_self_origin(&origin))
    }
}
