//! `discord.js`'s `REST`, over sb-net's copy of the undici it asks through: the same requests, the
//! same retries, the same error texts and the same waits.

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::{AppError, ErrorClass};
use sb_js::json::{Value, parse, stringify};
use sb_net::net::{Client, RequestInit, Response, Thrown};
use sb_rt::{AbortController, AbortReason, set_timeout, start};
use sb_security::security::browser_security::{FetchBody, TargetResolver};

use super::limits::{Limits, Route, Told};
use super::raw::text;

/// `retries` of `@discordjs/rest`.
const RETRIES: u32 = 3;
/// `timeout` of `@discordjs/rest`: how long the head of an answer may take.
const TIMEOUT_MS: f64 = 15_000.0;
/// What a `REST` names itself, and what the one of a discord.js client does.
const AGENT: &str = "DiscordBot (https://discord.js.org, 2.6.3)";
const CLIENT_AGENT: &str = "DiscordBot (https://discord.js.org, 2.6.3) discord.js/14.27.0";

/// Whether a request carries the bot's token.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Auth {
    Token,
    /// `auth: false`: an interaction's own token is in the path.
    Open,
}

#[derive(Clone)]
pub(super) struct Rest {
    client: Client,
    /// Scheme, host and version.
    base: Rc<str>,
    authorization: Rc<str>,
    agent: &'static str,
    limits: Rc<Limits>,
    /// `setToken(null)` clears it.
    has_token: Rc<Cell<bool>>,
}

/// Shared, as a task hands it out.
type Answer = Rc<Response>;

/// One request, as it goes out each time.
struct Asked {
    method: &'static str,
    url: String,
    headers: Vec<(String, String)>,
    body: Option<String>,
    with_token: bool,
}

impl Rest {
    /// `host` stands in for `discord.com`, over plain HTTP.
    pub(super) fn new(token: &str, host: Option<&str>) -> Self {
        let base = match host {
            Some(host) => format!("http://{host}/api/v10"),
            None => "https://discord.com/api/v10".to_owned(),
        };
        Self::at(token, &base, None)
    }

    pub(super) fn at(token: &str, base: &str, resolver: Option<TargetResolver>) -> Self {
        Self {
            client: Client::global_with(Default::default(), resolver),
            base: base.into(),
            authorization: format!("Bot {token}").into(),
            agent: CLIENT_AGENT,
            limits: Rc::default(),
            has_token: Rc::new(Cell::new(!token.is_empty())),
        }
    }

    /// A `REST` of its own, outside a client.
    pub(super) fn alone(token: &str, host: Option<&str>) -> Self {
        Self {
            agent: AGENT,
            ..Self::new(token, host)
        }
    }

    /// `setToken(null)`.
    pub(super) fn clear_token(&self) {
        self.has_token.set(false);
    }

    /// The answer's body, `null` where it is no JSON.
    pub(super) async fn request(
        &self,
        method: &'static str,
        path: String,
        body: Option<&Value>,
        auth: Auth,
    ) -> Result<Value, AppError> {
        let route = Route::of(method, &format!("/{path}"));
        let handler = route.queued().then(|| self.limits.handler(&route));
        let mut headers = Vec::new();
        let mut header =
            |name: &str, value: &str| headers.push((name.to_owned(), value.to_owned()));
        let body = match body {
            Some(value) => {
                header("Content-Type", "application/json");
                let json = stringify(value).map_err(|e| AppError::new(e.to_string()))?;
                Some(json.to_string())
            }
            None => None,
        };
        header("User-Agent", self.agent);
        if auth == Auth::Token {
            if !self.has_token.get() {
                return Err(no_token());
            }
            header("Authorization", &self.authorization);
        }
        let asked = Asked {
            method,
            url: format!("{}/{path}", self.base),
            headers,
            body,
            with_token: auth == Auth::Token,
        };
        let rest = self.clone();
        // A request under way goes on when nobody waits for it any more.
        let answered = start(async move {
            let limits = &rest.limits;
            match handler {
                Some(handler) => {
                    let turn = handler.turn(&route).await;
                    let answer = rest.run(&asked, Some((&handler, &route))).await;
                    handler.done(turn);
                    limits.sweep();
                    answer
                }
                None => rest.run(&asked, None).await,
            }
        });
        let answer: Answer = answered.await?;
        json(&answer).await
    }

    /// `runRequest` of the handler of a route, or of the one that keeps no limits.
    async fn run(
        &self,
        asked: &Asked,
        queued: Option<(&super::limits::Handler, &Route)>,
    ) -> Result<Answer, AppError> {
        let mut retries = 0;
        loop {
            if let Some((handler, _)) = queued {
                self.limits.pass(handler).await;
            }
            let response = match self.send(asked).await {
                Ok(response) => response,
                Err(error) => {
                    let again = error.name() == "AbortError"
                        || error.code().as_deref() == Some("ECONNRESET")
                        || error.message_js().to_string().contains("ECONNRESET");
                    if again && retries != RETRIES {
                        retries += 1;
                        continue;
                    }
                    return Err(error.into());
                }
            };
            let told = Told::of(&response.headers);
            if let Some((handler, route)) = queued {
                self.limits.learn(handler, route, &told);
            }
            let status = response.status as u16;
            match status {
                200..=299 => return Ok(Rc::new(response)),
                429 => match queued {
                    Some((handler, _)) => self.limits.told_to_wait(handler, &told).await,
                    None => told.wait().await,
                },
                500..=599 if retries != RETRIES => retries += 1,
                500..=599 => return Err(server_error(status)),
                400..=499 => {
                    if status == 401 && asked.with_token {
                        self.clear_token();
                    }
                    return Err(client_error(&response, status).await);
                }
                _ => return Ok(Rc::new(response)),
            }
        }
    }

    async fn send(&self, asked: &Asked) -> Result<Response, Thrown> {
        let controller = AbortController::new();
        let init = RequestInit {
            method: Some(asked.method.to_owned()),
            headers: asked.headers.clone(),
            body: asked.body.clone().map(FetchBody::Text),
            signal: Some(controller.signal().clone()),
            ..RequestInit::default()
        };
        let timeout = set_timeout(TIMEOUT_MS, move || controller.abort(AbortReason::Aborted));
        let answered = self.client.request(&asked.url, init).await;
        timeout.clear();
        answered
    }
}

/// Whether the library reads the body as JSON; any other is bytes to it, which have no members.
fn is_json(response: &Response) -> bool {
    let kind = response.headers.get("content-type");
    kind.is_some_and(|kind| kind.starts_with("application/json"))
}

/// `parseResponse`.
async fn json(response: &Response) -> Result<Value, AppError> {
    if !is_json(response) {
        response.array_buffer().await?;
        return Ok(Value::Null);
    }
    let text = response.text().await?;
    parse(&text).map_err(|error| {
        let mut thrown = AppError::new(error.message.to_string());
        "SyntaxError".clone_into(&mut thrown.name);
        thrown
    })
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

/// What `handleErrors` throws of a 4xx.
async fn client_error(response: &Response, status: u16) -> AppError {
    let body = match json(response).await {
        Ok(body) => body,
        Err(error) => return error,
    };
    if !is_json(response) || matches!(body, Value::Object(_) | Value::Array(_)) {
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
