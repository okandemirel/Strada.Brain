//! `core/daemon-dashboard-client.ts`: the command line's client for a running runtime's
//! dashboard HTTP API.
//!
//! Every outcome names what was actually observed: a refused connection means "the dashboard
//! did not answer", never "the daemon is not running".
//!
//! The transport is passed in ([`FetchLike`]). The original's default is a `fetch` with a
//! direct agent of its own, which never follows the environment's proxy; whoever wires this
//! crate supplies that.

use std::rc::Rc;

use sb_js::json::{self, Object, Value};
use sb_js::{JsString, trim};
use sb_rt::{AbortSignal, Task, start};

use super::operator_credential::{
    OPERATOR_TOKEN_HEADER, OperatorCredentialRead, read_operator_credential,
};

#[derive(Clone, Debug, PartialEq)]
pub enum DashboardReadResult {
    Ok {
        body: Value,
    },
    /// No HTTP answer at all: connection refused, reset, timed out.
    Unreachable {
        message: String,
    },
    /// An HTTP answer that is not a usable JSON success. `body` is its JSON, when it had one.
    Refused {
        status: f64,
        message: JsString,
        body: Option<Value>,
    },
}

/// What `fetch` or `text()` threw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FetchError {
    Error {
        name: String,
        message: String,
        /// `String(error.cause.code)`, when the cause is an object that has a `code`.
        cause_code: Option<String>,
    },
    /// What is no `Error`, as `String(error)` gives it.
    Other(String),
}

/// The second argument of the fetch call.
#[derive(Clone)]
pub struct FetchInit {
    pub method: &'static str,
    /// In the order the original writes them.
    pub headers: Vec<(&'static str, JsString)>,
    pub body: Option<String>,
    pub signal: AbortSignal,
}

#[derive(Clone)]
pub struct FetchResponse {
    pub ok: bool,
    pub status: f64,
    /// `response.text()`; calling it starts the read.
    pub text: Rc<dyn Fn() -> Task<Result<String, FetchError>>>,
}

/// `fetch`; calling it sends the request.
pub type FetchLike = Rc<dyn Fn(String, FetchInit) -> Task<Result<FetchResponse, FetchError>>>;

const DEFAULT_TIMEOUT_MS: f64 = 5_000.0;
/// A state change can wait on the runtime (a digest send, an agent stop).
const DEFAULT_POST_TIMEOUT_MS: f64 = 30_000.0;

/// The URL a local client reaches the dashboard at. A wildcard bind address accepts
/// connections on loopback, but is not an address to connect to.
pub fn dashboard_base_url(bind_host: &str, port: f64) -> String {
    let mut host = trim(bind_host).to_owned();
    if host.is_empty() || host == "0.0.0.0" {
        host = "127.0.0.1".to_owned();
    } else if host == "::" || host == "[::]" {
        host = "::1".to_owned();
    }
    if host.contains(':') && !host.starts_with('[') {
        host = format!("[{host}]");
    }
    format!("http://{host}:{}", sb_js::number::number_to_string(port))
}

const NO_ANSWER_IN_TIME: &str = "no answer in time";

fn describe_network_error(error: &FetchError) -> String {
    let FetchError::Error {
        name,
        message,
        cause_code,
    } = error
    else {
        let FetchError::Other(text) = error else {
            return String::new();
        };
        return text.clone();
    };
    if name == "TimeoutError" || name == "AbortError" {
        return NO_ANSWER_IN_TIME.to_owned();
    }
    match cause_code.as_deref() {
        // Node's fetch gives up on its own after 300 s without response headers.
        Some("UND_ERR_HEADERS_TIMEOUT" | "UND_ERR_BODY_TIMEOUT") => NO_ANSWER_IN_TIME.to_owned(),
        Some(code) if !code.is_empty() => code.to_owned(),
        _ => message.clone(),
    }
}

/// `error` of a JSON error body, when it is a string.
fn error_from_body(parsed: Option<&Value>) -> Option<&JsString> {
    parsed?.get("error")?.as_str()
}

struct SendOptions {
    base_url: String,
    method: &'static str,
    path: String,
    headers: Vec<(&'static str, JsString)>,
    body: Option<String>,
    timeout_ms: f64,
    fetch: FetchLike,
    /// The message for no answer at all, given what the network reported.
    unreachable: Box<dyn Fn(&str) -> String>,
    /// Appended to a 401/403 refusal: which credential to fix.
    auth_hint: String,
}

async fn send(options: SendOptions) -> DashboardReadResult {
    let SendOptions {
        base_url,
        method,
        path,
        ..
    } = &options;
    let what = if *method == "GET" {
        path.clone()
    } else {
        format!("{method} {path}")
    };
    let signal = match AbortSignal::timeout(options.timeout_ms) {
        Ok(signal) => signal,
        Err(error) => {
            return DashboardReadResult::Unreachable {
                message: (options.unreachable)(&error.message),
            };
        }
    };
    let init = FetchInit {
        method,
        headers: options.headers.clone(),
        body: options.body.clone(),
        signal,
    };
    let response = match (options.fetch)(format!("{base_url}{path}"), init).await {
        Ok(response) => response,
        Err(error) => {
            return DashboardReadResult::Unreachable {
                message: (options.unreachable)(&describe_network_error(&error)),
            };
        }
    };

    let text = match (response.text)().await {
        Ok(text) => text,
        Err(error) => {
            return DashboardReadResult::Unreachable {
                message: format!(
                    "the dashboard at {base_url} dropped the response ({})",
                    describe_network_error(&error)
                ),
            };
        }
    };

    if !response.ok {
        let body = json::parse(&text).ok();
        let hint = if response.status == 401.0 || response.status == 403.0 {
            options.auth_hint.as_str()
        } else {
            ""
        };
        let mut message =
            JsString::from(format!("the dashboard at {base_url} refused {what}: ").as_str());
        match error_from_body(body.as_ref()) {
            Some(detail) => message.push(detail),
            None => message.push_str(&format!(
                "HTTP {}",
                sb_js::number::number_to_string(response.status)
            )),
        }
        message.push_str(hint);
        return DashboardReadResult::Refused {
            status: response.status,
            message,
            body,
        };
    }

    match json::parse(&text) {
        Ok(body) => DashboardReadResult::Ok { body },
        Err(_) => DashboardReadResult::Refused {
            status: response.status,
            message: JsString::from(
                format!(
                    "the dashboard at {base_url} answered {what} with something that is not JSON"
                )
                .as_str(),
            ),
            body: None,
        },
    }
}

/// `baseUrl.replace(/\/+$/, "")`.
fn without_trailing_slashes(base_url: &str) -> String {
    base_url.trim_end_matches('/').to_owned()
}

/// `Bearer <token>`, when the install has a token that is not empty.
fn bearer(token: Option<&str>) -> Option<(&'static str, JsString)> {
    let token = token.filter(|token| !token.is_empty())?;
    Some((
        "Authorization",
        JsString::from(format!("Bearer {token}").as_str()),
    ))
}

/// GET `path` as any dashboard reader: with the bearer when the install has one.
fn get_as_reader(
    base_url: &str,
    path: &str,
    token: Option<&str>,
    timeout_ms: Option<f64>,
    fetch: &FetchLike,
) -> Task<DashboardReadResult> {
    let mut headers = vec![("Accept", JsString::from("application/json"))];
    // The dashboard gates every /api/ route on this bearer when a token is set.
    headers.extend(bearer(token));
    let url = base_url.to_owned();
    start(send(SendOptions {
        base_url: base_url.to_owned(),
        method: "GET",
        path: path.to_owned(),
        headers,
        body: None,
        timeout_ms: timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS),
        fetch: fetch.clone(),
        unreachable: Box::new(move |detail| {
            format!(
                "could not reach the daemon dashboard at {url} ({detail}); is Strada running with the dashboard enabled?"
            )
        }),
        auth_hint: " — set WEBSOCKET_DASHBOARD_AUTH_TOKEN to the token the running Strada uses"
            .to_owned(),
    }))
}

#[derive(Clone)]
pub struct DaemonDashboardClientOptions {
    pub base_url: String,
    /// The dashboard bearer token (`WEBSOCKET_DASHBOARD_AUTH_TOKEN`), when one is set.
    pub token: Option<String>,
    pub timeout_ms: Option<f64>,
    pub fetch: FetchLike,
}

#[derive(Clone)]
pub struct DaemonDashboardClient {
    /// Base URL requests go to, for messages.
    pub base_url: String,
    options: DaemonDashboardClientOptions,
}

impl DaemonDashboardClient {
    pub fn get_json(&self, path: &str) -> Task<DashboardReadResult> {
        let options = &self.options;
        get_as_reader(
            &self.base_url,
            path,
            options.token.as_deref(),
            options.timeout_ms,
            &options.fetch,
        )
    }
}

pub fn create_daemon_dashboard_client(
    options: DaemonDashboardClientOptions,
) -> DaemonDashboardClient {
    DaemonDashboardClient {
        base_url: without_trailing_slashes(&options.base_url),
        options,
    }
}

#[derive(Clone)]
pub struct DaemonOperatorClientOptions {
    /// The dashboard URL the credential file names.
    pub base_url: String,
    /// This run's operator token, from the credential file.
    pub operator_token: JsString,
    /// The credential file, for messages.
    pub credential_path: String,
    /// The dashboard bearer token, when the install has one.
    pub token: Option<String>,
    pub timeout_ms: Option<f64>,
    pub fetch: FetchLike,
}

/// Posts the commands that change the running daemon, as the local operator.
#[derive(Clone)]
pub struct DaemonOperatorClient {
    /// Base URL requests go to, for messages.
    pub base_url: String,
    options: DaemonOperatorClientOptions,
}

impl DaemonOperatorClient {
    /// `timeout_ms` is the call's own `options.timeoutMs`.
    pub fn post_json(
        &self,
        path: &str,
        body: &Object,
        timeout_ms: Option<f64>,
    ) -> Result<Task<DashboardReadResult>, sb_js::JsError> {
        let options = &self.options;
        let mut headers = vec![
            ("Accept", JsString::from("application/json")),
            ("Content-Type", JsString::from("application/json")),
            // Only ever a header: the dashboard never reads it from a URL.
            (OPERATOR_TOKEN_HEADER, options.operator_token.clone()),
        ];
        headers.extend(bearer(options.token.as_deref()));
        let body = json::stringify(&Value::Object(body.clone()))?;
        let (url, target, file) = (
            self.base_url.clone(),
            path.to_owned(),
            options.credential_path.clone(),
        );
        let auth_hint = format!(
            " — the operator credential in {file} was not accepted \
             (left from an earlier run, or another Strada now answers on that port)"
        );
        Ok(start(send(SendOptions {
            base_url: self.base_url.clone(),
            method: "POST",
            path: path.to_owned(),
            headers,
            body: Some(body),
            timeout_ms: timeout_ms
                .or(options.timeout_ms)
                .unwrap_or(DEFAULT_POST_TIMEOUT_MS),
            fetch: options.fetch.clone(),
            unreachable: Box::new(move |detail| {
                if detail == NO_ANSWER_IN_TIME {
                    // It was reached and is working on it: say so, not "gone".
                    format!(
                        "the dashboard at {url} did not answer POST {target} in time; the running Strada may still be carrying it out"
                    )
                } else {
                    format!(
                        "could not reach the dashboard at {url} named in {file} ({detail}); \
                         that file may be left from a Strada run that has ended"
                    )
                }
            }),
            auth_hint,
        })))
    }

    /// A read from the same runtime through the dashboard's read gates: the bearer when the
    /// install has one, never the operator token.
    pub fn get_json(&self, path: &str) -> Task<DashboardReadResult> {
        let options = &self.options;
        get_as_reader(
            &self.base_url,
            path,
            options.token.as_deref(),
            None,
            &options.fetch,
        )
    }
}

pub fn create_daemon_operator_client(options: DaemonOperatorClientOptions) -> DaemonOperatorClient {
    DaemonOperatorClient {
        base_url: without_trailing_slashes(&options.base_url),
        options,
    }
}

/// What these two read of the configuration.
#[derive(Clone, Debug, Default)]
pub struct DashboardConfig {
    pub bind_host: String,
    /// `dashboard.enabled` and `dashboard.port`.
    pub enabled: bool,
    pub port: f64,
    /// `websocketDashboard.authToken`.
    pub auth_token: Option<String>,
}

#[derive(Clone)]
pub enum DashboardClientResolution {
    Ok { client: DaemonDashboardClient },
    Unavailable { message: String },
}

/// A client for the dashboard this install's configuration describes.
pub fn resolve_daemon_dashboard_client(
    config: &DashboardConfig,
    timeout_ms: Option<f64>,
    fetch: FetchLike,
) -> DashboardClientResolution {
    if !config.enabled {
        return DashboardClientResolution::Unavailable {
            message: "the dashboard is disabled in this install's configuration (DASHBOARD_ENABLED), so the CLI has no way to reach the running daemon".to_owned(),
        };
    }
    DashboardClientResolution::Ok {
        client: create_daemon_dashboard_client(DaemonDashboardClientOptions {
            base_url: dashboard_base_url(&config.bind_host, config.port),
            token: config.auth_token.clone().filter(|token| !token.is_empty()),
            timeout_ms,
            fetch,
        }),
    }
}

#[derive(Clone)]
pub enum OperatorClientResolution {
    Ok { client: DaemonOperatorClient },
    Unavailable { message: String },
}

/// A client for the runtime whose operator credential sits at `credential_path`.
pub async fn resolve_daemon_operator_client(
    credential_path: String,
    config: DashboardConfig,
    timeout_ms: Option<f64>,
    fetch: FetchLike,
) -> OperatorClientResolution {
    let path = credential_path.clone();
    let read = start(async move { read_operator_credential(&path).await }).await;
    let unavailable = |message| OperatorClientResolution::Unavailable { message };
    match read {
        OperatorCredentialRead::Missing => unavailable(if config.enabled {
            format!(
                "no running Strada has published an operator credential at {credential_path}: \
                 Strada is not running from this install, runs as another OS user, or uses a different config root (STRADA_HOME)"
            )
        } else {
            format!(
                "no operator credential at {credential_path}, and the dashboard is disabled in this install's configuration \
                 (DASHBOARD_ENABLED): the CLI reaches the running daemon only through its dashboard"
            )
        }),
        OperatorCredentialRead::Unreadable { code } => {
            let other_user = if code == "EACCES" || code == "EPERM" {
                ": it belongs to another OS user; run this command as the user that runs Strada"
            } else {
                ""
            };
            unavailable(format!(
                "cannot read the operator credential at {credential_path} ({code}){other_user}"
            ))
        }
        OperatorCredentialRead::Invalid => unavailable(format!(
            "the operator credential at {credential_path} is not one this version can use; restarting Strada rewrites it"
        )),
        OperatorCredentialRead::Ok(credential) => OperatorClientResolution::Ok {
            client: create_daemon_operator_client(DaemonOperatorClientOptions {
                base_url: credential.base_url.to_string_lossy(),
                operator_token: credential.token,
                credential_path,
                token: config.auth_token.filter(|token| !token.is_empty()),
                timeout_ms,
                fetch,
            }),
        },
    }
}
