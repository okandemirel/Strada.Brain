//! The HTTP front: the Host gate, then the routes in the order the original tries them.

pub(super) mod attachments;
pub(super) mod proxy;
pub(super) mod static_files;
pub(super) mod status;

use sb_js::json::{Object, Value};
use sb_log::get_logger_safe;
use sb_rt::{date_now, process_uptime, start};
use sb_security::security::host_validation::{HostRefusalResponse, reject_disallowed_host};

use super::super::transport::http::{Exchange, InvalidHeader, Response};
use super::{WebChannel, log_debug, meta, object, stringify};

/// Sent with every response.
pub(super) const SECURITY_HEADERS: [(&str, &str); 4] = [
    ("X-Content-Type-Options", "nosniff"),
    ("X-Frame-Options", "DENY"),
    ("Referrer-Policy", "no-referrer"),
    (
        "Content-Security-Policy",
        "default-src 'self'; \
         script-src 'self' blob: 'sha256-j7tZRAs1sYPSt7kkaOUXN3/joaG0F8R/arqlxeLc/50='; \
         style-src 'self' 'unsafe-inline'; \
         connect-src 'self' ws://localhost:* ws://127.0.0.1:* wss://localhost:* wss://127.0.0.1:*; \
         img-src 'self' data: blob:; \
         font-src 'self' data:; \
         worker-src 'self' blob:; \
         object-src 'none'; \
         base-uri 'none'; \
         frame-ancestors 'none';",
    ),
];

pub(super) const NO_CACHE_HEADERS: [(&str, &str); 3] = [
    ("Cache-Control", "no-store, no-cache, must-revalidate"),
    ("Pragma", "no-cache"),
    ("Expires", "0"),
];

/// `{ ...a, ...b, ... }` of header objects.
pub(super) fn headers(parts: &[&[(&str, &str)]]) -> Vec<(String, String)> {
    parts
        .iter()
        .flat_map(|part| part.iter())
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect()
}

/// Why a request could not be answered: the 500 of the server's listener.
pub(super) struct Unhandled(pub String);

impl From<InvalidHeader> for Unhandled {
    fn from(error: InvalidHeader) -> Self {
        Unhandled(format!(
            "TypeError [ERR_INVALID_CHAR]: Invalid character in header content [\"{}\"]",
            error.0
        ))
    }
}

impl From<sb_sqlite::DbError> for Unhandled {
    fn from(error: sb_sqlite::DbError) -> Self {
        Unhandled(format!("Error: {error}"))
    }
}

pub(super) type Handled = Result<(), Unhandled>;

/// `res.writeHead(status, headers); res.end(body)`.
pub(super) fn respond(
    res: &Response,
    status: u16,
    head: &[(String, String)],
    body: &[u8],
) -> Handled {
    res.write_head(status, head)?;
    res.end(body);
    Ok(())
}

/// A JSON body with the security headers and `Content-Type: application/json`.
pub(super) fn respond_json(res: &Response, status: u16, body: &Value) -> Handled {
    respond(
        res,
        status,
        &headers(&[&SECURITY_HEADERS, &[("Content-Type", "application/json")]]),
        stringify(body).as_bytes(),
    )
}

pub(super) fn error_body(error: &str) -> Value {
    object([("error", error.into())])
}

struct Refusal<'a> {
    res: &'a Response,
    handled: Handled,
}

impl HostRefusalResponse for Refusal<'_> {
    fn write_head(&mut self, status: u16, head: Object) {
        let head: Vec<(String, String)> = head
            .iter()
            .map(|(name, value)| {
                let value = value
                    .as_str()
                    .map(sb_js::JsString::to_string_lossy)
                    .unwrap_or_default();
                (name.to_string(), value)
            })
            .collect();
        self.handled = self.res.write_head(status, &head).map_err(Unhandled::from);
    }

    fn end(&mut self, body: String) {
        self.res.end(body.as_bytes());
    }
}

impl WebChannel {
    /// The original's test calls the private `proxyToDashboard` itself.
    #[cfg(any(test, feature = "test-hooks"))]
    pub(super) fn serve_proxy_only(self, exchange: Exchange) {
        let url = exchange.req.url.clone();
        drop(start(async move {
            let _ = self.proxy_to_dashboard(exchange, url).await;
        }));
    }

    /// The `request` listener of the server.
    pub(super) fn serve(self, exchange: Exchange) {
        let res = exchange.res.clone();
        let handled = start(async move {
            self.handle_http(exchange)
                .await
                .map_err(|unhandled| unhandled.0)
        });
        handled.react(move |handled| {
            let Err(error) = handled else { return };
            if !res.headers_sent() {
                let head = headers(&[&[("Content-Type", "text/plain")]]);
                let _ = respond(&res, 500, &head, b"Internal Server Error");
            }
            let _ = get_logger_safe().error(
                "Unhandled HTTP error",
                meta(&[("error", error.as_str().into())]),
            );
        });
    }

    async fn handle_http(self, exchange: Exchange) -> Handled {
        let req = exchange.req.clone();
        let res = exchange.res.clone();
        let url = req.url.clone();
        log_debug(
            "[WebChannel] handleHttp",
            &[
                ("url", url.as_str().into()),
                ("method", req.method.as_str().into()),
            ],
        );

        // Before any route: the proxy adds the dashboard token to what it forwards.
        if !self.accepts_host(&req) {
            let mut head = Object::new();
            for (name, value) in SECURITY_HEADERS {
                head.insert(name, Value::from(value));
            }
            let mut refusal = Refusal {
                res: &res,
                handled: Ok(()),
            };
            reject_disallowed_host(&mut refusal, head);
            return refusal.handled;
        }
        if req.method == "GET"
            && let Some(target) = static_files::get_canonical_web_redirect_target(&url)
        {
            let head = headers(&[
                &SECURITY_HEADERS,
                &[("Location", &target)],
                &NO_CACHE_HEADERS,
            ]);
            return respond(&res, 302, &head, b"");
        }

        // Answered here: the dashboard process has no campaign or guardian.
        if url == "/api/campaign" || url.starts_with("/api/campaign?") {
            return start(async move {
                self.serve_build_status(&req, &res, &url)
                    .await
                    .map_err(|unhandled| unhandled.0)
            })
            .await
            .map_err(Unhandled);
        }

        if req.method == "GET"
            && let Some(rest) = url.strip_prefix("/attachments/")
        {
            let (token, query) = rest.split_once('?').unwrap_or((rest, ""));
            return self.serve_attachment(&res, token, query, &req).await;
        }

        if url == "/health" || url == "/api/health" {
            let status = if self.0.healthy.get() {
                "ok"
            } else {
                "degraded"
            };
            let body = object([
                ("status", status.into()),
                (
                    "timestamp",
                    sb_js::date::to_iso_string(date_now())
                        .unwrap_or_default()
                        .into(),
                ),
                ("channel", "web".into()),
                ("uptime", process_uptime().into()),
                ("clients", (self.0.clients.borrow().len() as f64).into()),
            ]);
            return respond_json(&res, 200, &body);
        }

        if url.starts_with("/api/") {
            return self.proxy_to_dashboard(exchange, url).await;
        }

        if req.method != "GET" {
            return respond(
                &res,
                405,
                &headers(&[&SECURITY_HEADERS]),
                b"Method Not Allowed",
            );
        }
        self.serve_static(&res, &url).await
    }
}
