//! `discord.js`'s `REST`, over `reqwest`: the same requests, the same retries and the same error
//! texts. The rate limits of each route are kept by `twilight-http-ratelimiting`.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use reqwest::header::{AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, RETRY_AFTER, USER_AGENT};
use reqwest::{Method, header::HeaderMap};
use sb_contracts::{AppError, ErrorClass};
use sb_js::json::{Value, parse, stringify};
use sb_rt::sleep;
use tokio::time::Instant;
use twilight_http_ratelimiting::{Endpoint, RateLimitHeaders, RateLimiter};

use super::raw::text;
use crate::channels::slack::bolt::tls::client_config;

/// `retries` of `@discordjs/rest`.
const RETRIES: u32 = 3;
/// `timeout` of `@discordjs/rest`.
const TIMEOUT: Duration = Duration::from_secs(15);
/// `offset` of `@discordjs/rest`: what is waited beyond a `Retry-After`.
const RETRY_OFFSET_MS: f64 = 50.0;
const AGENT: &str = "DiscordBot (https://discord.js.org, 2.6.3)";

/// Whether a request carries the bot's token.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Auth {
    Token,
    /// `auth: false`: an interaction's own token is in the path.
    Open,
}

#[derive(Clone)]
pub(super) struct Rest {
    client: reqwest::Client,
    /// Scheme, host and version.
    base: Rc<str>,
    authorization: Rc<str>,
    limiter: RateLimiter,
    /// `setToken(null)` clears it.
    has_token: Rc<Cell<bool>>,
}

impl Rest {
    /// `host` stands in for `discord.com`, over plain HTTP.
    pub(super) fn new(token: &str, host: Option<&str>) -> Result<Self, AppError> {
        let client = reqwest::Client::builder()
            .tls_backend_preconfigured(client_config().map_err(|e| AppError::new(e.message))?)
            .no_proxy()
            // undici's `request` follows nothing and unpacks nothing.
            .redirect(reqwest::redirect::Policy::none())
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .timeout(TIMEOUT)
            .build()
            .map_err(|e| AppError::new(e.to_string()))?;
        let base = match host {
            Some(host) => format!("http://{host}/api/v10"),
            None => "https://discord.com/api/v10".to_owned(),
        };
        Ok(Self {
            client,
            base: base.into(),
            authorization: format!("Bot {token}").into(),
            limiter: RateLimiter::default(),
            has_token: Rc::new(Cell::new(!token.is_empty())),
        })
    }

    /// `setToken(null)`.
    pub(super) fn clear_token(&self) {
        self.has_token.set(false);
    }

    /// The answer's body, `null` where there is none.
    pub(super) async fn request(
        &self,
        method: Method,
        path: String,
        body: Option<&Value>,
        auth: Auth,
    ) -> Result<Value, AppError> {
        if auth == Auth::Token && !self.has_token.get() {
            return Err(no_token());
        }
        let body = match body {
            Some(value) => Some(
                stringify(value)
                    .map_err(|e| AppError::new(e.to_string()))?
                    .into_bytes(),
            ),
            None => None,
        };
        let url = format!("{}/{path}", self.base);
        let endpoint = limited(&method, &path);
        let mut retries = 0;
        loop {
            let permit = match &endpoint {
                Some(endpoint) => Some(self.limiter.acquire(endpoint.clone()).await),
                None => None,
            };
            let mut request = self
                .client
                .request(method.clone(), &url)
                .header(USER_AGENT, AGENT);
            if auth == Auth::Token {
                request = request.header(AUTHORIZATION, &*self.authorization);
            }
            if let Some(body) = &body {
                request = request
                    .header(CONTENT_TYPE, "application/json")
                    .body(body.clone());
            } else if [Method::POST, Method::PUT, Method::PATCH].contains(&method) {
                request = request.header(CONTENT_LENGTH, 0);
            }
            let failure = match request.send().await {
                Ok(response) => {
                    if let Some(permit) = permit {
                        permit.complete(limits(response.headers()));
                    }
                    let status = response.status().as_u16();
                    if status == 429 {
                        sleep(wait_of(response.headers(), endpoint.is_some())).await;
                        continue;
                    }
                    if (500..600).contains(&status) {
                        server_error(status)
                    } else {
                        if status == 401 && auth == Auth::Token {
                            self.clear_token();
                        }
                        let json = response
                            .headers()
                            .get(CONTENT_TYPE)
                            .is_some_and(|v| v.as_bytes().starts_with(b"application/json"));
                        match response.bytes().await {
                            Ok(bytes) if (400..500).contains(&status) => {
                                return Err(client_error(json.then_some(&bytes), status));
                            }
                            Ok(bytes) => {
                                let text = std::str::from_utf8(&bytes).ok();
                                let value = text.and_then(|t| parse(t).ok());
                                return Ok(value.unwrap_or(Value::Null));
                            }
                            Err(error) => failed(&error, &url)?,
                        }
                    }
                }
                Err(error) => failed(&error, &url)?,
            };
            if retries == RETRIES {
                return Err(failure);
            }
            retries += 1;
        }
    }
}

/// The route the limits are kept by; an interaction's callback has none, as with the library's
/// `BurstHandler`.
fn limited(method: &Method, path: &str) -> Option<Endpoint> {
    let path = path.split('?').next().unwrap_or_default();
    if path.starts_with("interactions/") && path.ends_with("/callback") {
        return None;
    }
    let method = match *method {
        Method::DELETE => twilight_http_ratelimiting::Method::Delete,
        Method::PATCH => twilight_http_ratelimiting::Method::Patch,
        Method::POST => twilight_http_ratelimiting::Method::Post,
        Method::PUT => twilight_http_ratelimiting::Method::Put,
        _ => twilight_http_ratelimiting::Method::Get,
    };
    Some(Endpoint {
        method,
        path: path.to_owned(),
    })
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

/// What the limiter is told of an answer.
fn limits(headers: &HeaderMap) -> Option<RateLimitHeaders> {
    let bucket = || {
        Some(
            header(headers, RateLimitHeaders::BUCKET)?
                .as_bytes()
                .to_vec(),
        )
    };
    match header(headers, RateLimitHeaders::SCOPE)? {
        "shared" => {
            let wait = header(headers, RETRY_AFTER.as_str())?.parse().ok()?;
            Some(RateLimitHeaders::shared(bucket()?, wait))
        }
        "user" => {
            let after: f32 = header(headers, RateLimitHeaders::RESET_AFTER)?
                .parse()
                .ok()?;
            Some(RateLimitHeaders {
                bucket: bucket()?,
                limit: header(headers, RateLimitHeaders::LIMIT)?.parse().ok()?,
                remaining: header(headers, RateLimitHeaders::REMAINING)?.parse().ok()?,
                reset_at: (Instant::now() + Duration::try_from_secs_f32(after).ok()?).into_std(),
            })
        }
        _ => None,
    }
}

/// How long a 429 is waited for, in milliseconds. A queued route (`SequentialHandler`) whose
/// bucket the answer shows as spent waits for the bucket's reset; else `Retry-After` is waited, as
/// by `BurstHandler`.
fn wait_of(headers: &HeaderMap, queued: bool) -> f64 {
    let number = |name: &str| header(headers, name).map(sb_js::number::to_number);
    let spent = queued
        && !headers.contains_key("x-ratelimit-global")
        && number(RateLimitHeaders::REMAINING).is_some_and(|left| left <= 0.0);
    let name = if spent {
        RateLimitHeaders::RESET_AFTER
    } else {
        RETRY_AFTER.as_str()
    };
    let wait = number(name).map_or(0.0, |seconds| seconds * 1000.0 + RETRY_OFFSET_MS);
    if wait.is_finite() { wait } else { 0.0 }
}

/// A request that got no whole answer: the error where it may be sent again, else the end.
fn failed(error: &reqwest::Error, url: &str) -> Result<AppError, AppError> {
    if error.is_timeout() {
        return Ok(AppError::new("This operation was aborted"));
    }
    match lost(error) {
        Some(Lost::Reset) => Ok(AppError::new("read ECONNRESET")),
        Some(Lost::Closed) => Err(closed()),
        // The library's text of the rest names the address, not the path, which may hold a token.
        None => Err(AppError::new(
            crate::channels::slack::bolt::web::node_message(error, url),
        )),
    }
}

/// How a connection ended before its answer.
enum Lost {
    Reset,
    Closed,
}

fn lost(error: &(dyn std::error::Error + 'static)) -> Option<Lost> {
    let mut cause = Some(error);
    while let Some(this) = cause {
        if let Some(io) = this.downcast_ref::<std::io::Error>() {
            return (io.kind() == std::io::ErrorKind::ConnectionReset).then_some(Lost::Reset);
        }
        if let Some(http) = this.downcast_ref::<hyper::Error>()
            && http.is_incomplete_message()
        {
            return Some(Lost::Closed);
        }
        cause = this.source();
    }
    None
}

/// undici's `SocketError`.
fn closed() -> AppError {
    let mut error = AppError::new("other side closed");
    "SocketError".clone_into(&mut error.name);
    error
}

/// What a request with the token says once there is none.
pub(super) fn no_token() -> AppError {
    AppError::new("Expected token to be set for this request, but none was present")
}

fn with_status(message: String, name: &str, status: u16) -> AppError {
    let mut error = AppError::new(message);
    name.clone_into(&mut error.name);
    error.class = Some(ErrorClass::HttpStatus {
        status: f64::from(status),
        retry_after_ms: None,
    });
    error
}

/// `HTTPError`, whose message is the status's text in Node's `STATUS_CODES`.
fn server_error(status: u16) -> AppError {
    let message = match status {
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        505 => "HTTP Version Not Supported",
        506 => "Variant Also Negotiates",
        507 => "Insufficient Storage",
        508 => "Loop Detected",
        509 => "Bandwidth Limit Exceeded",
        510 => "Not Extended",
        511 => "Network Authentication Required",
        _ => "",
    };
    with_status(message.to_owned(), "HTTPError", status)
}

/// What `handleErrors` throws of a 4xx. `json` is the body where its type says it is JSON; any
/// other body is bytes to the library, and has no members.
fn client_error(json: Option<&impl AsRef<[u8]>>, status: u16) -> AppError {
    let Some(bytes) = json else {
        return api_error(&Value::Null, status);
    };
    let body = match parse(&String::from_utf8_lossy(bytes.as_ref())) {
        Ok(body) => body,
        Err(error) => {
            let mut thrown = AppError::new(error.message.to_string());
            "SyntaxError".clone_into(&mut thrown.name);
            return thrown;
        }
    };
    if matches!(body, Value::Object(_) | Value::Array(_)) {
        return api_error(&body, status);
    }
    let shown = match &body {
        Value::Null => "null".to_owned(),
        other => shown(Some(other)),
    };
    let mut thrown = AppError::new(format!(
        "Cannot use 'in' operator to search for 'code' in {shown}"
    ));
    "TypeError".clone_into(&mut thrown.name);
    thrown
}

/// `DiscordAPIError`: the body's `message`, then a line for each error of `errors`.
fn api_error(body: &Value, status: u16) -> AppError {
    let code = body.get("code").or_else(|| body.get("error"));
    let name = format!("DiscordAPIError[{}]", shown(code));
    let message = if body.get("code").is_some() {
        let mut lines = Vec::new();
        if let Some(errors) = body.get("errors") {
            flatten(errors, "", &mut lines, 0);
        }
        let message = text(body, "message").unwrap_or_default();
        lines.insert(0, message);
        lines.retain(|line| !line.is_empty());
        if lines.is_empty() {
            "Unknown Error".to_owned()
        } else {
            lines.join("\n")
        }
    } else {
        text(body, "error_description").unwrap_or_else(|| "No Description".to_owned())
    };
    with_status(message, &name, status)
}

/// `${value}` of a member that may not be there.
fn shown(value: Option<&Value>) -> String {
    match value {
        None => "undefined".to_owned(),
        Some(Value::String(text)) => text.to_string_lossy(),
        Some(value) => stringify(value)
            .map(|json| json.to_string())
            .unwrap_or_default(),
    }
}

/// `flattenDiscordError`.
fn flatten(value: &Value, key: &str, lines: &mut Vec<String>, depth: u32) {
    // Discord's error tree is a few levels deep.
    if depth > 32 {
        return;
    }
    if let Some(message) = text(value, "message") {
        let code = shown(value.get("code"));
        let line = if key.is_empty() {
            format!("{code}: {message}")
        } else {
            format!("{key}[{code}]: {message}")
        };
        lines.push(sb_js::trim(&line).to_owned());
        return;
    }
    let members: Vec<(String, &Value)> = match value {
        Value::Object(object) => object
            .iter()
            .map(|(name, child)| (name.to_string_lossy(), child))
            .collect(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(i, child)| (i.to_string(), child))
            .collect(),
        _ => return,
    };
    for (name, child) in members {
        let next = match () {
            () if name.starts_with('_') => key.to_owned(),
            () if key.is_empty() => name,
            () if sb_js::number::to_number(&name).is_nan() => format!("{key}.{name}"),
            () => format!("{key}[{name}]"),
        };
        if let Value::String(text) = child {
            lines.push(text.to_string_lossy());
        } else if let Some(errors) = child.get("_errors") {
            for one in errors.as_array().unwrap_or(&[]) {
                flatten(one, &next, lines, depth + 1);
            }
        } else {
            flatten(child, &next, lines, depth + 1);
        }
    }
}
