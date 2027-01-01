//! The Bot API over HTTP, as grammY calls it: one `POST <root>/bot<token>/<method>` per call
//! with the payload as JSON.

use std::fmt;

use rustls_pki_types::CertificateDer;
use rustls_pki_types::pem::PemObject;
use sb_contracts::AppError;
use sb_js::json::{self, Object, Value};
use sb_rt::{AbortReason, AbortSignal, abortable, set_timeout};

use super::inbound::text_of;

/// The address grammY calls.
pub const TELEGRAM_API_ROOT: &str = "https://api.telegram.org";
/// grammY's deadline for one call.
const TIMEOUT_SECONDS: f64 = 500.0;

/// Why a call failed; `Display` is grammY's message.
#[derive(Clone, Debug, PartialEq)]
pub enum ApiError {
    /// `GrammyError`: the server answered `ok: false`.
    Telegram {
        method: String,
        /// What the answer gave; only a number says anything.
        error_code: Box<Value>,
        description: String,
        /// `parameters.retry_after`, when it is neither absent nor null.
        retry_after: Option<Box<Value>>,
    },
    /// `HttpError`: no answer.
    Network { method: String },
    /// The deadline passed.
    Timeout { method: String },
    /// Anything else that was thrown, a `body.json()` that failed among them.
    Other(Box<AppError>),
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Telegram {
                method,
                error_code,
                description,
                ..
            } => write!(
                f,
                "Call to '{method}' failed! ({}: {description})",
                text_of(error_code)
            ),
            Self::Network { method } => write!(f, "Network request for '{method}' failed!"),
            Self::Timeout { method } => write!(
                f,
                "Request to '{method}' timed out after {TIMEOUT_SECONDS} seconds"
            ),
            Self::Other(error) => f.write_str(&error.message),
        }
    }
}

impl std::error::Error for ApiError {}

impl From<ApiError> for AppError {
    fn from(error: ApiError) -> Self {
        let name = match &error {
            ApiError::Telegram { .. } => "GrammyError",
            ApiError::Network { .. } => "HttpError",
            ApiError::Timeout { .. } => "Error",
            ApiError::Other(other) => return (**other).clone(),
        };
        let mut thrown = AppError::new(error.to_string());
        name.clone_into(&mut thrown.name);
        thrown
    }
}

/// grammY's `bot.api`, one method per call.
#[async_trait::async_trait(?Send)]
pub trait BotApi {
    /// The `result` of the call. `signal` ends the request.
    async fn call(
        &self,
        method: &str,
        payload: Object,
        signal: Option<AbortSignal>,
    ) -> Result<Value, ApiError>;
}

/// A `TypeError` of this message.
pub(super) fn type_error(message: String) -> AppError {
    let mut error = AppError::new(message);
    "TypeError".clone_into(&mut error.name);
    error
}

/// What reading `key` of `value` throws, when `value` is `null` or `undefined`.
pub(super) fn readable(value: &Value, key: &str) -> Result<(), AppError> {
    match value {
        Value::Null | Value::Undefined => Err(type_error(format!(
            "Cannot read properties of {} (reading '{key}')",
            text_of(value)
        ))),
        _ => Ok(()),
    }
}

/// The payload without its `null` and `undefined` members, as grammY's replacer writes it.
fn without_nulls(value: &Value) -> Value {
    match value {
        Value::Object(object) => {
            let mut out = Object::new();
            for (key, member) in object.iter() {
                if !matches!(member, Value::Null | Value::Undefined) {
                    out.insert(key.clone(), without_nulls(member));
                }
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(without_nulls).collect()),
        other => other.clone(),
    }
}

/// The request body of a payload.
pub fn request_body(payload: Object) -> Result<String, ApiError> {
    json::stringify(&without_nulls(&Value::Object(payload)))
        .map_err(|e| ApiError::Other(Box::new(AppError::new(e.message.to_string()))))
}

/// What node-fetch throws while a body is read.
fn fetch_error(name: &str, message: String) -> ApiError {
    let mut error = AppError::new(message);
    name.clone_into(&mut error.name);
    ApiError::Other(Box::new(error))
}

/// What a response body says: the `result`, or the error.
pub fn read_answer(method: &str, url: &str, body: &[u8]) -> Result<Value, ApiError> {
    let text = String::from_utf8_lossy(body);
    let answer = json::parse(&text).map_err(|e| {
        fetch_error(
            "FetchError",
            format!("invalid json response body at {url} reason: {}", e.message),
        )
    })?;
    readable(&answer, "ok").map_err(|e| ApiError::Other(Box::new(e)))?;
    let ok = match answer.get("ok") {
        None | Some(Value::Undefined | Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => *n != 0.0 && !n.is_nan(),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    };
    if ok {
        return Ok(answer.get("result").cloned().unwrap_or(Value::Undefined));
    }
    let retry_after = answer
        .get("parameters")
        .and_then(|p| p.get("retry_after"))
        .filter(|v| !matches!(v, Value::Null | Value::Undefined));
    Err(ApiError::Telegram {
        method: method.to_owned(),
        error_code: Box::new(
            answer
                .get("error_code")
                .cloned()
                .unwrap_or(Value::Undefined),
        ),
        description: text_of(answer.get("description").unwrap_or(&Value::Undefined)),
        retry_after: retry_after.cloned().map(Box::new),
    })
}

/// The client of this process: reqwest over TLS with Mozilla's roots, and no proxy, as
/// node-fetch takes none from the environment.
pub struct HttpBotApi {
    token: String,
    root: String,
    client: reqwest::Client,
}

fn tls() -> Result<rustls::ClientConfig, AppError> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    // Node trusts these besides its own.
    let extra = sb_log::runtime_paths::startup_env_var_os("NODE_EXTRA_CA_CERTS")
        .filter(|path| !path.is_empty())
        .and_then(|path| CertificateDer::pem_file_iter(path).ok());
    for certificate in extra.into_iter().flatten().flatten() {
        // One that cannot be a root is passed over.
        let _ = roots.add(certificate);
    }
    let provider = std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    Ok(rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| AppError::new(e.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth())
}

/// The body of an answer, as node-fetch reads it: one that breaks off is an error if it was
/// chunked, and otherwise never ends.
async fn read_body(response: reqwest::Response, url: &str) -> Result<Vec<u8>, ApiError> {
    let chunked = response.headers().contains_key("transfer-encoding");
    match response.bytes().await {
        Ok(bytes) => Ok(bytes.to_vec()),
        Err(_) if chunked => Err(fetch_error(
            "FetchError",
            format!("Invalid response body while trying to fetch {url}: Premature close"),
        )),
        Err(_) => std::future::pending().await,
    }
}

impl HttpBotApi {
    pub fn new(token: impl Into<String>, root: impl Into<String>) -> Result<Self, AppError> {
        let client = reqwest::Client::builder()
            .tls_backend_preconfigured(tls()?)
            .no_proxy()
            // What node-fetch follows.
            .redirect(reqwest::redirect::Policy::limited(20))
            .user_agent("node-fetch/1.0 (+https://github.com/bitinn/node-fetch)")
            .build()
            .map_err(|e| AppError::new(e.to_string()))?;
        Ok(Self {
            token: token.into(),
            root: root.into(),
            client,
        })
    }

    async fn post(&self, url: &str, body: String) -> reqwest::Result<reqwest::Response> {
        self.client
            .post(url)
            .header("content-type", "application/json")
            .header("connection", "keep-alive")
            .header("accept", "*/*")
            .header("accept-encoding", "gzip,deflate")
            .body(body)
            .send()
            .await
    }
}

#[async_trait::async_trait(?Send)]
impl BotApi for HttpBotApi {
    async fn call(
        &self,
        method: &str,
        payload: Object,
        signal: Option<AbortSignal>,
    ) -> Result<Value, ApiError> {
        let body = request_body(payload)?;
        let url = format!("{}/bot{}/{method}", self.root, self.token);
        let deadline = sb_rt::AbortController::new();
        let timer = {
            let deadline = deadline.clone();
            set_timeout(1000.0 * TIMEOUT_SECONDS, move || {
                deadline.abort(AbortReason::TimedOut);
            })
        };
        let signals: Vec<AbortSignal> = signal
            .into_iter()
            .chain([deadline.signal().clone()])
            .collect();
        let either = AbortSignal::any(&signals);
        let done = async {
            let response = match abortable(self.post(&url, body), &either).await {
                Ok(Ok(response)) => response,
                // The client's own deadline is told apart from a caller that gave up.
                Err(_) if deadline.signal().aborted() => {
                    return Err(ApiError::Timeout {
                        method: method.to_owned(),
                    });
                }
                _ => {
                    return Err(ApiError::Network {
                        method: method.to_owned(),
                    });
                }
            };
            abortable(read_body(response, &url), &either)
                .await
                .unwrap_or_else(|_| {
                    Err(fetch_error(
                        "AbortError",
                        "The user aborted a request.".to_owned(),
                    ))
                })
        }
        .await;
        timer.clear();
        read_answer(method, &url, &done?)
    }
}
