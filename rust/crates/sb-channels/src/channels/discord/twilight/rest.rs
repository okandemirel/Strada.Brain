//! `discord.js`'s `REST`, over `twilight-http`: the same requests, the same retries of a server
//! error and the same error texts. `twilight-http` keeps the rate limits of each route and sends a
//! request again after a 429, as `discord.js` does.

use std::sync::Arc;
use std::time::Duration;

use sb_contracts::{AppError, ErrorClass};
use sb_js::json::{Value, parse, stringify};
use twilight_http::error::ErrorType;
use twilight_http::request::{Method, Request};
use twilight_http::response::marker::EmptyBody;

use super::raw::{number, text};

/// `retries` of `@discordjs/rest`.
const RETRIES: u32 = 3;
/// `timeout` of `@discordjs/rest`.
const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone)]
pub(super) struct Rest(Arc<twilight_http::Client>);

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
        Self(Arc::new(builder.build()))
    }

    /// The answer's body, `null` where there is none.
    pub(super) async fn request(
        &self,
        method: Method,
        path: String,
        body: Option<&Value>,
    ) -> Result<Value, AppError> {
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
            let mut request = twilight_http::request::RequestBuilder::raw(method, path.clone());
            if let Some(body) = &body {
                request = request.body(body.clone());
            }
            let request: Request = request.build().map_err(|e| AppError::new(e.to_string()))?;
            let error = match self.0.request::<EmptyBody>(request).await {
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
                    if status < 500 {
                        return Err(api_error(body, f64::from(status)));
                    }
                    server_error(f64::from(status))
                }
                // A body that is no API error, which is what a gateway's own error page is. Its
                // status is not told.
                ErrorType::Parsing { .. } => server_error(500.0),
                ErrorType::RequestTimedOut => AppError::new("This operation was aborted"),
                _ => return Err(AppError::new(error.to_string())),
            };
            if retries == RETRIES {
                return Err(failure);
            }
            retries += 1;
        }
    }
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
    let mut lines = Vec::new();
    if let Some(errors) = body.get("errors") {
        flatten(errors, "", &mut lines, 0);
    }
    let message = text(&body, "message").unwrap_or_default();
    let message = if lines.is_empty() {
        message
    } else {
        format!("{message}\n{}", lines.join("\n"))
    };
    let name = match number(&body, "code") {
        Some(code) => format!("DiscordAPIError[{code}]"),
        None => "DiscordAPIError".to_owned(),
    };
    with_status(message, &name, status)
}

/// `flattenDiscordError`.
fn flatten(value: &Value, key: &str, lines: &mut Vec<String>, depth: u32) {
    let Value::Object(object) = value else {
        return;
    };
    // Discord's error tree is a few levels deep.
    if depth > 32 {
        return;
    }
    if let Some(message) = text(value, "message") {
        let code = text(value, "code").or_else(|| number(value, "code").map(|c| c.to_string()));
        match code {
            Some(code) => lines.push(format!("{key}[{code}]: {message}")),
            None => lines.push(format!("{key}: {message}")),
        }
        return;
    }
    for (name, child) in object.iter() {
        let name = name.to_string_lossy();
        if name == "_errors" {
            for one in child.as_array().unwrap_or(&[]) {
                flatten(one, key, lines, depth + 1);
            }
            continue;
        }
        let next = match () {
            () if key.is_empty() => name,
            () if name.parse::<u64>().is_ok() => format!("{key}[{name}]"),
            () => format!("{key}.{name}"),
        };
        flatten(child, &next, lines, depth + 1);
    }
}
