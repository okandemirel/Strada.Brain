//! `/api/*` forwarded to the dashboard server, so that the portal has one origin.

use super::super::super::node_bytes::byte_len;
use std::cell::RefCell;
use std::rc::Rc;

use sb_js::json::Value;
use sb_js::uri::decode_uri_component;
use sb_js::whatwg_url::parse_url;
use sb_js::{JsString, len16};
use sb_net::net::{Client as NetClient, Fetch, RequestInit};
use sb_rt::{AbortController, AbortReason, Task, set_timeout, start};
use sb_security::channels::web::instance_access::{InstanceSurface, owner_only_proxy_surface};
use sb_security::security::browser_security::FetchBody;
use sb_sqlite::DbError;

use super::super::super::transport::http::{Body, BodyEvent, Exchange, Request, Response};
use super::super::session::safe_token_equals;
use super::super::{WebChannel, log_debug, log_warn, object, stringify};
use super::{
    Handled, NO_CACHE_HEADERS, SECURITY_HEADERS, Unhandled, error_body, headers, respond,
    respond_json,
};

const PROXY_BODY_LIMIT: usize = 64 * 1024;
/// A canvas save sends the whole board, which the dashboard accepts up to 1 MB.
const PROXY_CANVAS_BODY_LIMIT: usize = 1_048_576;
/// How much of an over-limit upload is read and discarded so that the 413 can arrive.
const PROXY_DRAIN_LIMIT: usize = 16 * 1024 * 1024;
const PROXY_DRAIN_TIMEOUT_MS: f64 = 10_000.0;

const ALLOWED_PROXY_PATHS: [&str; 38] = [
    "/api/metrics",
    "/api/daemon",
    "/api/maintenance",
    "/api/chain-resilience",
    "/api/agents",
    "/api/delegations",
    "/api/consolidation",
    "/api/deployment",
    "/api/config",
    "/api/tools",
    "/api/channels",
    "/api/sessions",
    "/api/logs",
    "/api/identity",
    "/api/personality",
    "/api/personality/profiles",
    "/api/personality/switch",
    "/api/memory",
    "/api/providers/intelligence",
    "/api/providers/capabilities",
    "/api/providers/switch",
    "/api/models/refresh",
    "/api/daemon/start",
    "/api/daemon/stop",
    "/api/agent-activity",
    "/api/routing/preset",
    "/api/budget",
    "/api/budget/history",
    "/api/budget/config",
    "/api/learning/health",
    "/api/learning/decisions",
    "/api/user/autonomous",
    "/api/rag/status",
    "/api/system/boot",
    "/api/providers/available",
    "/api/providers/models",
    "/api/providers/active",
    "/api/deployment/check",
];

/// A prefix ending in `/` covers what is below it; another covers itself too.
const ALLOWED_PROXY_PREFIXES: [&str; 13] = [
    "/api/goals",
    "/api/agent-metrics",
    "/api/triggers",
    "/api/personality/profiles/",
    "/api/canvas",
    "/api/workspace",
    "/api/skills",
    "/api/providers/intelligence/",
    "/api/chat/",
    "/api/monitor/",
    "/api/settings/",
    "/api/daemon/approvals/",
    "/api/vaults",
];

/// Paths that also take POST, DELETE and PUT.
const MUTABLE_PROXY_PATHS: [&str; 11] = [
    "/api/personality/profiles",
    "/api/personality/switch",
    "/api/user/autonomous",
    "/api/providers/switch",
    "/api/daemon/start",
    "/api/daemon/stop",
    "/api/routing/preset",
    "/api/budget/config",
    "/api/deployment/check",
    "/api/models/refresh",
    "/api/vaults",
];

const MUTABLE_PROXY_PREFIXES: [&str; 6] = [
    "/api/personality/profiles/",
    "/api/canvas",
    "/api/skills/",
    "/api/settings/",
    "/api/monitor/",
    "/api/vaults/",
];

fn under(path: &str, prefixes: &[&str]) -> bool {
    prefixes.iter().any(|prefix| {
        if prefix.ends_with('/') {
            path.starts_with(prefix)
        } else {
            path.strip_prefix(prefix)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        }
    })
}

/// The one write authorized by method and exact route:
/// `POST /api/workspace/change-review/<id>/decisions`.
fn is_mutable_route(method: &str, path: &str) -> bool {
    method == "POST"
        && path
            .strip_prefix("/api/workspace/change-review/")
            .and_then(|rest| rest.strip_suffix("/decisions"))
            .is_some_and(|id| {
                (1..=128).contains(&byte_len(id))
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
            })
}

/// The path as it is checked and acted on, or `None` when it is not already canonical.
fn canonical_proxy_path(path: &str) -> Option<&str> {
    if !path.starts_with('/') || len16(path) > 2048 || path.contains('\\') || path.contains("//") {
        return None;
    }
    if path.chars().any(|c| c < '\u{20}' || c == '\u{7f}') {
        return None;
    }
    let lowered = path.to_ascii_lowercase();
    if ["%2e%2e", "%2f", "%5c", "%00"]
        .iter()
        .any(|escape| lowered.contains(escape))
    {
        return None;
    }
    let decoded = decode_uri_component(&JsString::from(path))
        .ok()?
        .to_string_lossy();
    if decoded.contains('\\') || decoded.contains('\0') {
        return None;
    }
    if decoded.split('/').skip(1).any(|s| s == "." || s == "..") {
        return None;
    }
    // A trailing slash is another route downstream.
    if decoded.ends_with('/') && decoded != "/" {
        return None;
    }
    Some(path)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Upload {
    Complete,
    TooLarge,
    Error,
}

/// Reads the upload into the returned bytes; past `limit` the rest is drained, bounded in bytes
/// and time, so that the 413 reaches a browser that is still sending.
async fn read_proxy_body(body: Body, limit: usize) -> (Upload, Vec<u8>) {
    let outcome: Task<Upload> = Task::pending();
    let chunks = Rc::new(RefCell::new(Vec::new()));
    let reading = {
        let (outcome, chunks) = (outcome.clone(), chunks.clone());
        async move {
            let mut size = 0;
            let mut drain_timer = None;
            let end = loop {
                match body.next().await {
                    BodyEvent::Data(chunk) => {
                        size += chunk.len();
                        if size <= limit {
                            chunks.borrow_mut().extend_from_slice(&chunk);
                            continue;
                        }
                        if drain_timer.is_none() {
                            chunks.borrow_mut().clear();
                            let late = outcome.clone();
                            drain_timer = Some(set_timeout(PROXY_DRAIN_TIMEOUT_MS, move || {
                                late.settle(Upload::TooLarge);
                            }));
                        }
                        if size > limit + PROXY_DRAIN_LIMIT {
                            break Upload::TooLarge;
                        }
                    }
                    BodyEvent::End if size > limit => break Upload::TooLarge,
                    BodyEvent::End => break Upload::Complete,
                    BodyEvent::Error if size > limit => break Upload::TooLarge,
                    BodyEvent::Error => break Upload::Error,
                }
            };
            if let Some(timer) = drain_timer {
                timer.clear();
            }
            outcome.settle(end);
        }
    };
    drop(start(reading));
    let outcome = outcome.await;
    let chunks = std::mem::take(&mut *chunks.borrow_mut());
    (outcome, chunks)
}

impl WebChannel {
    /// The profile of the `x-strada-profile-*` headers, when this channel's store verifies it.
    pub(super) fn verified_header_profile(&self, req: &Request) -> Result<Option<String>, DbError> {
        let header = |name| req.header(name).filter(|value| !value.is_empty());
        let (Some(id), Some(token)) = (
            header("x-strada-profile-id"),
            header("x-strada-profile-token"),
        ) else {
            return Ok(None);
        };
        Ok(self.0.identity_store.verify(&id, &token)?.then_some(id))
    }

    /// `Origin`, else `Referer`; `None` when the request carries neither.
    fn presented_origin_allowed(&self, req: &Request) -> Option<bool> {
        req.header("origin")
            .or_else(|| req.header("referer"))
            .map(|value| self.is_self_origin(&value))
    }

    fn is_trusted_mutable_proxy_request(&self, req: &Request) -> Result<bool, DbError> {
        if let Some(allowed) = self.presented_origin_allowed(req) {
            return Ok(allowed);
        }
        // A caller that is no browser: the dashboard token and an identity of this server.
        let expected = self.0.options.dashboard_auth_token.as_deref();
        let Some(expected) = expected.filter(|token| !token.is_empty()) else {
            return Ok(false);
        };
        let Some(header) = req.header("authorization").filter(|h| !h.is_empty()) else {
            return Ok(false);
        };
        let token = header.strip_prefix("Bearer ").unwrap_or(&header);
        Ok(safe_token_equals(token, expected) && self.verified_header_profile(req)?.is_some())
    }

    /// Reads are refused only for a page of another origin.
    pub(super) fn is_allowed_get_proxy_request(&self, req: &Request) -> bool {
        self.presented_origin_allowed(req).unwrap_or(true)
    }

    pub(super) async fn proxy_to_dashboard(&self, exchange: Exchange, url: String) -> Handled {
        let channel = self.clone();
        start(async move {
            channel
                .forward(exchange, url)
                .await
                .map_err(|unhandled| unhandled.0)
        })
        .await
        .map_err(Unhandled)
    }

    async fn forward(self, exchange: Exchange, url: String) -> Handled {
        let Exchange { req, res, body } = exchange;
        let method = req.method.clone();
        let dashboard_port = sb_js::number::number_to_string(self.0.dashboard_port);
        log_debug(
            "[WebChannel] proxyToDashboard",
            &[
                ("url", url.as_str().into()),
                ("method", method.as_str().into()),
                ("dashboardPort", self.0.dashboard_port.into()),
            ],
        );

        // What is authorized here is what the dashboard acts on.
        let raw_path = url.split('?').next().unwrap_or_default();
        let Some(path) = canonical_proxy_path(raw_path) else {
            return respond_json(&res, 400, &error_body("Bad Request"));
        };
        if !(ALLOWED_PROXY_PATHS.contains(&path) || under(path, &ALLOWED_PROXY_PREFIXES)) {
            return respond_json(&res, 403, &error_body("Forbidden"));
        }
        let is_mutable = MUTABLE_PROXY_PATHS.contains(&path)
            || under(path, &MUTABLE_PROXY_PREFIXES)
            || is_mutable_route(&method, path);
        let writes = matches!(method.as_str(), "POST" | "DELETE" | "PUT");
        if method != "GET" && !(is_mutable && writes) {
            return respond_json(&res, 405, &error_body("Method Not Allowed"));
        }
        if method != "GET" && !self.is_trusted_mutable_proxy_request(&req)? {
            return respond_json(&res, 403, &error_body("Forbidden"));
        }
        // The origin says the portal sent it, not which identity: these writes are the owner's.
        if method != "GET"
            && let Some(owner_only) = owner_only_proxy_surface(path)
            && let Some(refusal) = self.refuse_guest_write(&req, owner_only, &method, path)?
        {
            return respond_json(&res, 403, &refusal);
        }
        // A cross-origin page could drive a read too.
        if method == "GET" && !self.is_allowed_get_proxy_request(&req) {
            return respond_json(&res, 403, &error_body("Forbidden"));
        }

        if let Err(error) = self
            .relay(&req, &res, body, &url, path, &dashboard_port)
            .await
        {
            log_warn(
                "[WebChannel] proxyToDashboard failed",
                &[
                    ("url", url.as_str().into()),
                    ("dashboardPort", self.0.dashboard_port.into()),
                    ("error", error.into()),
                ],
            );
            let head = headers(&[
                &SECURITY_HEADERS,
                &NO_CACHE_HEADERS,
                &[("Content-Type", "application/json")],
            ]);
            let body = object([
                ("error", "Dashboard API unavailable".into()),
                ("hint", "Set DASHBOARD_ENABLED=true".into()),
            ]);
            respond(&res, 503, &head, stringify(&body).as_bytes())?;
        }
        Ok(())
    }

    /// The 403 body for a write only the owner may make, when this caller may not.
    fn refuse_guest_write(
        &self,
        req: &Request,
        surface: InstanceSurface,
        method: &str,
        path: &str,
    ) -> Result<Option<Value>, DbError> {
        let facts = self.instance_facts();
        let verified = self.verified_header_profile(req)?;
        let actor = self.actor_for(verified.as_deref(), None, &facts);
        let what = format!("{method} {path}");
        let decision = self.decide(surface, &actor, None, Some(&what.as_str().into()), &facts);
        Ok((!decision.allowed).then(|| {
            object([
                ("error", "Forbidden".into()),
                ("reason", decision.reason.into()),
                ("surface", decision.surface.as_str().into()),
                ("code", decision.code.as_str().into()),
            ])
        }))
    }

    /// The headers the dashboard is sent.
    fn proxy_headers(&self, req: &Request) -> Result<Vec<(String, String)>, DbError> {
        let mut sent = headers(&[&[
            ("Accept", "application/json"),
            ("Cache-Control", "no-cache"),
            ("Pragma", "no-cache"),
        ]]);
        let mut push = |name: &str, value: String| sent.push((name.to_owned(), value));
        let token = self.0.options.dashboard_auth_token.as_deref();
        if let Some(authorization) = req.header("authorization").filter(|h| !h.is_empty()) {
            push("Authorization", authorization);
        } else if let Some(token) = token.filter(|t| !t.is_empty())
            && self.accepts_host(req)
        {
            // This server's own credential: only for a verified Host.
            push("Authorization", format!("Bearer {token}"));
        }
        if let Some(origin) = self.dashboard_facing_origin(req.header("origin")) {
            push("Origin", origin);
        }
        // Who is asking, when the pair verifies.
        if let Some(id) = self.verified_header_profile(req)? {
            push("x-strada-profile-id", id);
            push(
                "x-strada-profile-token",
                req.header("x-strada-profile-token").unwrap_or_default(),
            );
        }
        if let Some(referer) = self.dashboard_facing_origin(req.header("referer")) {
            push("Referer", referer);
        }
        Ok(sent)
    }

    /// Sends the request on; the error is what the 503 is logged with.
    async fn relay(
        &self,
        req: &Request,
        res: &Response,
        body: Body,
        url: &str,
        path: &str,
        dashboard_port: &str,
    ) -> Result<(), String> {
        let base = format!("http://127.0.0.1:{dashboard_port}");
        let target = parse_url(url, Some(&base)).ok_or_else(|| "Invalid URL".to_owned())?;
        if target.hostname != "127.0.0.1" || target.port != dashboard_port {
            return respond_json(res, 400, &error_body("Bad Request")).map_err(|u| u.0);
        }
        let method = req.method.as_str();
        let controller = AbortController::new();
        let signal = controller.signal().clone();
        let timeout_ms = if method == "GET" { 15_000.0 } else { 20_000.0 };
        let timeout = set_timeout(timeout_ms, move || controller.abort(AbortReason::Aborted));

        let mut sent = self
            .proxy_headers(req)
            .map_err(|e| e.message().to_owned())?;
        let mut upload = None;
        if matches!(method, "POST" | "DELETE" | "PUT") {
            sent.push(("Content-Type".to_owned(), "application/json".to_owned()));
            let limit = if path.starts_with("/api/canvas/") {
                PROXY_CANVAS_BODY_LIMIT
            } else {
                PROXY_BODY_LIMIT
            };
            let (outcome, chunks) = start(read_proxy_body(body, limit)).await;
            if outcome != Upload::Complete {
                timeout.clear();
                let head = headers(&[
                    &SECURITY_HEADERS,
                    &[
                        ("Content-Type", "application/json"),
                        ("Connection", "close"),
                    ],
                ]);
                let (status, refusal) = if outcome == Upload::TooLarge {
                    (
                        413,
                        object([
                            ("error", "Request body too large".into()),
                            ("limitBytes", (limit as f64).into()),
                        ]),
                    )
                } else {
                    (400, error_body("Request body could not be read"))
                };
                return respond(res, status, &head, stringify(&refusal).as_bytes())
                    .map_err(|u| u.0);
            }
            if !chunks.is_empty() {
                upload = Some(FetchBody::Text(
                    String::from_utf8_lossy(&chunks).into_owned(),
                ));
            }
        }

        let init = RequestInit {
            method: Some(method.to_owned()),
            headers: sent,
            body: upload,
            signal: Some(signal),
            manual_redirect: false,
        };
        let response = NetClient::global()
            .fetch(&target.href, init)
            .await
            .map_err(|e| e.to_string())?;
        timeout.clear();

        let text = response.text().await.map_err(|e| e.to_string())?;
        let content_type = response
            .headers
            .get("content-type")
            .unwrap_or_else(|| "application/json".to_owned());
        let head = headers(&[
            &SECURITY_HEADERS,
            &NO_CACHE_HEADERS,
            &[("Content-Type", &content_type)],
        ]);
        respond(res, response.status as u16, &head, text.as_bytes()).map_err(|u| u.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_paths_only() {
        assert_eq!(canonical_proxy_path("/api/tools"), Some("/api/tools"));
        for refused in [
            "api",
            "/api//tools",
            "/api/../update",
            "/api/%2E%2e/update",
            "/api/%2e/tools",
            "/api/a%2Fb",
            "/api/tools/",
            "/api/%zz",
        ] {
            assert_eq!(canonical_proxy_path(refused), None, "{refused}");
        }
    }
}
