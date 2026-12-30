//! Who may call what: the operator token, the bearer token, the same-origin gate and the
//! shared-instance model.

use sb_instance::core::operator_credential::OPERATOR_TOKEN_HEADER;
use sb_js::json::Value;
use sb_log::{Meta, get_logger_safe};
use sb_security::channels::web::instance_access::owner_only_proxy_surface;
use sb_security::channels::web::instance_authorization::{
    InstanceAuthorization, authorize_instance_request,
};
use sb_security::security::origin_validation::{OriginCheckOptions, is_allowed_origin};

use super::super::server_daemon_control_routes::is_local_operator_route;
use super::super::server_types::{incoming_headers, object, send_json, send_json_error};
use super::DashboardServer;
use crate::channels::web::transport::http::{Exchange, Request};

/// Compares in a time that does not depend on where the texts differ, or on their lengths'
/// difference.
pub(super) fn timing_safe_token_compare(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let (a, b) = (a.as_bytes(), b.as_bytes());
    // A same-length dummy stands in for a text of another length.
    let same_length = a.len() == b.len();
    let dummy = vec![0_u8; a.len()];
    let other = if same_length { b } else { &dummy[..] };
    let differs = a.iter().zip(other).fold(0_u8, |d, (x, y)| d | (x ^ y));
    std::hint::black_box(differs) == 0 && same_length
}

fn meta(entries: &[(&str, &str)]) -> Option<Meta> {
    Some(
        entries
            .iter()
            .map(|(key, value)| (*key, Value::from(*value)))
            .collect(),
    )
}

impl DashboardServer {
    /// True for a request carrying this run's operator token in its header, on an
    /// allowlisted route. A request with a foreign Origin is not, whatever it carries.
    pub(super) fn is_local_operator_request(&self, req: &Request, method: &str, url: &str) -> bool {
        let token = self.0.operator_token.borrow().clone();
        let Some(token) = token.filter(|_| is_local_operator_route(method, url)) else {
            return false;
        };
        let Some(presented) = req.header(OPERATOR_TOKEN_HEADER) else {
            return false;
        };
        if let Some(origin) = req.header("origin")
            && !self.is_trusted_browser_origin(&origin)
        {
            return false;
        }
        timing_safe_token_compare(&presented, &token)
    }

    /// True when the request holds the bearer token; otherwise it has been answered.
    pub(super) fn require_dashboard_auth(&self, ex: &Exchange) -> bool {
        let Some(expected) = &self.0.dashboard_token else {
            send_json_error(&ex.res, 403, "Dashboard authentication not configured");
            return false;
        };
        let header = ex.req.header("authorization");
        let token = header
            .as_deref()
            .map(|h| h.strip_prefix("Bearer ").unwrap_or(h));
        if token.is_some_and(|t| timing_safe_token_compare(t, expected)) {
            return true;
        }
        send_json_error(&ex.res, 401, "Authentication required");
        false
    }

    /// The port this server is reachable on: the bound one once listening, else the
    /// configured one.
    pub(super) fn bound_port(&self) -> u16 {
        self.0.slot.server().map_or(self.0.port, |s| s.port())
    }

    /// True when `value` names a page this deployment serves.
    fn is_trusted_browser_origin(&self, value: &str) -> bool {
        is_allowed_origin(
            Some(value),
            &OriginCheckOptions {
                self_port: f64::from(self.bound_port()),
                extra_ports: self.0.trusted_browser_ports.clone(),
                ..OriginCheckOptions::default()
            },
        )
    }

    /// True for a request from a page this deployment serves; otherwise it has been
    /// answered.
    pub(super) fn require_trusted_dashboard_mutation(&self, ex: &Exchange) -> bool {
        let page = ex.req.header("origin").or_else(|| ex.req.header("referer"));
        let error = match page {
            Some(page) if self.is_trusted_browser_origin(&page) => return true,
            Some(_) => "Forbidden",
            None => "Trusted same-origin request required",
        };
        send_json_error(&ex.res, 403, error);
        false
    }

    /// The owner-only powers of the portal proxy hold on this port too: the surface comes
    /// from the same table, the identity is the verified profile pair, and an identity
    /// store that cannot be read is a 503.
    pub(super) fn require_instance_ownership(
        &self,
        ex: &Exchange,
        url: &str,
        method: &str,
    ) -> bool {
        let path = url.split('?').next().unwrap_or(url);
        let Some(surface) = owner_only_proxy_surface(path) else {
            return true;
        };
        let headers = incoming_headers(&ex.req);
        let what = format!("{method} {path}");
        let verdict = authorize_instance_request(Some(&headers), surface, &what, None);
        let decision = match verdict {
            InstanceAuthorization::Unavailable { why } => {
                let _ = get_logger_safe().error(
                    "Dashboard mutation refused: the instance's identities cannot be read",
                    meta(&[("url", path), ("method", method), ("why", &why)]),
                );
                let reason = format!(
                    "who may do this cannot be established right now: {why}. Refusing rather than guessing."
                );
                let body = object([
                    ("error", "Identity state unavailable".into()),
                    ("reason", reason.into()),
                    ("surface", surface.as_str().into()),
                    ("code", "unavailable:identity-store".into()),
                ]);
                send_json(&ex.res, &body, 503);
                return false;
            }
            InstanceAuthorization::Decision(decision) => decision,
        };
        if decision.allowed {
            return true;
        }
        let _ = get_logger_safe().warn(
            "Dashboard mutation refused by the shared-instance model",
            meta(&[
                ("url", path),
                ("method", method),
                ("surface", surface.as_str()),
                ("code", decision.code.as_str()),
                ("reason", &decision.reason),
            ]),
        );
        let body = object([
            ("error", "Forbidden".into()),
            ("reason", decision.reason.into()),
            ("surface", decision.surface.as_str().into()),
            ("code", decision.code.as_str().into()),
        ]);
        send_json(&ex.res, &body, 403);
        false
    }

    /// The same-origin gate alone, for a server that never listened.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn test_require_trusted_dashboard_mutation(&self, ex: &Exchange) -> bool {
        self.require_trusted_dashboard_mutation(ex)
    }
}
