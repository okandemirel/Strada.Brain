//! `discord.js`'s `REST`, over `twilight-http`: the same requests, the same retries of a server
//! error and the same error texts. `twilight-http` keeps the rate limits of each route and sends a
//! request again after a 429, as `discord.js` does.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use sb_contracts::{AppError, ErrorClass};
use sb_js::json::{Value, parse, stringify};
use twilight_http::error::ErrorType;
use twilight_http::request::{Method, Request};
use twilight_http::response::marker::EmptyBody;

use super::raw::text;

/// `retries` of `@discordjs/rest`.
const RETRIES: u32 = 3;
/// `timeout` of `@discordjs/rest`.
const TIMEOUT: Duration = Duration::from_secs(15);

/// Whether a request carries the bot's token.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Auth {
    Token,
    /// `auth: false`: an interaction's own token is in the path.
    Open,
}

#[derive(Clone)]
pub(super) struct Rest {
    client: Arc<twilight_http::Client>,
    /// `setToken(null)` clears it.
    has_token: Rc<Cell<bool>>,
}

impl Rest {
    /// `host` stands in for `discord.com`, over plain HTTP.
    pub(super) fn new(token: &str, host: Option<&str>) -> Self {
        let mut builder = twilight_http::Client::builder()
            .token(token.to_owned())
            .timeout(TIMEOUT)
            .remember_invalid_token(false);
        if let Some(host) = host {
            builder = builder.proxy(host.to_owned(), true);
        }
        Self {
            client: Arc::new(builder.build()),
            has_token: Rc::new(Cell::new(!token.is_empty())),
        }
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
        let mut retries = 0;
        loop {
            let mut request = twilight_http::request::RequestBuilder::raw(method, path.clone())
                .use_authorization_token(auth == Auth::Token);
            if let Some(body) = &body {
                request = request.body(body.clone());
            }
            let request: Request = request.build().map_err(|e| AppError::new(e.to_string()))?;
            let error = match self.client.request::<EmptyBody>(request).await {
                Ok(response) => {
                    let bytes = response.bytes().await;
                    let bytes = bytes.map_err(|e| AppError::new(e.to_string()))?;
                    let json = std::str::from_utf8(&bytes).ok();
                    return Ok(json.and_then(|t| parse(t).ok()).unwrap_or(Value::Null));
                }
                Err(error) => error,
            };
            let failure = match error.kind() {
                ErrorType::Response { body, status, .. } => {
                    let status = status.get();
                    if status == 401 && auth == Auth::Token {
                        self.clear_token();
                    }
                    if status < 500 {
                        return Err(api_error(body, f64::from(status)));
                    }
                    server_error(f64::from(status))
                }
                // A body that is no JSON object, which is what a gateway's own error page is.
                // Its status is not told.
                ErrorType::Parsing { .. } => server_error(500.0),
                ErrorType::RequestTimedOut => AppError::new("This operation was aborted"),
                _ => match lost(&error) {
                    Some(Lost::Reset) => AppError::new("read ECONNRESET"),
                    Some(Lost::Closed) => return Err(closed()),
                    None => return Err(AppError::new(error.to_string())),
                },
            };
            if retries == RETRIES {
                return Err(failure);
            }
            retries += 1;
        }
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

fn with_status(message: String, name: &str, status: f64) -> AppError {
    let mut error = AppError::new(message);
    name.clone_into(&mut error.name);
    error.class = Some(ErrorClass::HttpStatus {
        status,
        retry_after_ms: None,
    });
    error
}

/// `HTTPError`, whose message is the status's text.
fn server_error(status: f64) -> AppError {
    let message = match status as u16 {
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Internal Server Error",
    };
    with_status(message.to_owned(), "HTTPError", status)
}

/// `DiscordAPIError`: the body's `message`, then a line for each error of `errors`.
fn api_error(body: &[u8], status: f64) -> AppError {
    let body = std::str::from_utf8(body).ok().and_then(|t| parse(t).ok());
    let body = body.unwrap_or(Value::Null);
    let code = body.get("code").or_else(|| body.get("error"));
    let name = format!("DiscordAPIError[{}]", shown(code));
    let message = if body.get("code").is_some() {
        let mut lines = Vec::new();
        if let Some(errors) = body.get("errors") {
            flatten(errors, "", &mut lines, 0);
        }
        let message = text(&body, "message").unwrap_or_default();
        lines.insert(0, message);
        lines.retain(|line| !line.is_empty());
        if lines.is_empty() {
            "Unknown Error".to_owned()
        } else {
            lines.join("\n")
        }
    } else {
        text(&body, "error_description").unwrap_or_else(|| "No Description".to_owned())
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
