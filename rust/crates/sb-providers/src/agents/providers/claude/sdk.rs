//! What `claude.ts` took from `@anthropic-ai/sdk` 0.104.1: the request headers, the errors, the
//! client's own retries (the model listing) and the request middleware (message calls).

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::{AppError, ErrorClass};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::number::{number_to_string, parse_float};
use sb_js::whatwg_url::parse_url;
use sb_log::runtime_paths::Env;
use sb_net::common::fetch_with_retry::{
    BackoffInfo, FetchWithRetryOptions, QuotaExhaustedError, retry_http_attempts,
};
use sb_net::net::{Fetch, Headers, RequestInit, Response, Thrown, byte_string};
use sb_rt::{AbortController, AbortReason, AbortSignal, Task, start};
use sb_security::security::browser_security::FetchBody;

use super::super::http::Http;
use super::super::jsv::{self, json_parse, json_stringify};

const VERSION: &str = "0.104.1";
/// `process.version` of the runtime the original is pinned to.
const RUNTIME_VERSION: &str = "v26.15.0";
const DEFAULT_BASE_URL: &str = "https://api.anthropic.com";
const TIMEOUT_MS: f64 = 600_000.0;
/// The client's `maxRetries`: the model listing keeps it, message calls replace it.
const CLIENT_MAX_RETRIES: u32 = 2;
/// `CLAUDE_MAX_RETRIES` of the request middleware.
const MIDDLEWARE_MAX_RETRIES: u32 = 2;

const ABORTED: &str = "Request was aborted.";
const TIMED_OUT: &str = "Request timed out.";
const CONNECTION: &str = "Connection error.";

/// The one credential of a client.
#[derive(Clone)]
pub(crate) enum Credential {
    ApiKey(String),
    Subscription(String),
}

pub(crate) struct Sdk {
    pub(crate) http: Http,
    credential: Credential,
    base_url: String,
    /// An object: a name given again keeps its first place.
    custom_headers: Object,
}

/// `readEnv(name)`.
fn read_env(env: &Env, name: &str) -> Option<String> {
    let value = sb_js::trim(env.get(name)?);
    (!value.is_empty()).then(|| value.to_owned())
}

/// `Headers` delete-then-append: a name given again moves to the end, and what no header can
/// hold throws here, before a request is made.
fn set(headers: &mut Vec<(String, String)>, name: &str, value: &str) -> Result<(), AppError> {
    let valid = |value: &str| {
        byte_string(name)?;
        byte_string(value)?;
        Headers::from_init(&[(name.to_owned(), value.to_owned())])
    };
    valid("").map_err(|thrown| {
        let mut error = AppError::from(thrown);
        error.message = error
            .message
            .replacen("Headers.append", "Headers.delete", 1);
        error
    })?;
    valid(value).map_err(AppError::from)?;
    headers.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
    let value = value.trim_matches(['\t', '\n', '\r', ' ']);
    headers.push((name.to_owned(), value.to_owned()));
    Ok(())
}

/// `stringifyQuery` for one name or value: all but the unreserved characters is escaped.
fn query_text(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'-' | b'.' | b'_' | b'~' | b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn platform_os() -> String {
    match std::env::consts::OS {
        "macos" => "MacOS".to_owned(),
        "linux" => "Linux".to_owned(),
        "windows" => "Windows".to_owned(),
        "freebsd" => "FreeBSD".to_owned(),
        "openbsd" => "OpenBSD".to_owned(),
        "ios" => "iOS".to_owned(),
        "android" => "Android".to_owned(),
        "solaris" | "illumos" => "Other:sunos".to_owned(),
        other => format!("Other:{other}"),
    }
}

/// By the name Node gives the processor.
fn platform_arch() -> String {
    match std::env::consts::ARCH {
        "x86_64" => "x64".to_owned(),
        "arm" => "arm".to_owned(),
        "aarch64" => "arm64".to_owned(),
        "x86" => "other:ia32".to_owned(),
        "powerpc64" => "other:ppc64".to_owned(),
        other => format!("other:{other}"),
    }
}

fn error_of(message: &str) -> AppError {
    AppError::new(message.to_owned())
}

pub(crate) fn aborted_error() -> AppError {
    error_of(ABORTED)
}

/// Whether the SDK reads a failed `fetch` as a timeout.
fn is_timeout(thrown: &Thrown) -> bool {
    let says = |t: &Thrown| {
        let text = sb_js::to_lower_case(&t.to_string());
        ["timed out", "timedout", "time out", "timeout"]
            .iter()
            .any(|needle| text.contains(needle))
    };
    match thrown {
        Thrown::Error(info) => {
            info.name == "AbortError" || says(thrown) || info.cause.as_ref().is_some_and(says)
        }
        other => says(other),
    }
}

/// `APIError.makeMessage`.
fn api_message(status: Option<f64>, body: Option<&Value>, message: Option<&str>) -> String {
    let own = body
        .and_then(|b| b.get("message"))
        .filter(|m| jsv::truthy(Some(m)));
    let stringify = |v: &Value| json_stringify(v).unwrap_or_default();
    let msg = match own {
        Some(Value::String(s)) => Some(s.to_string_lossy()),
        Some(other) => Some(stringify(other)),
        None => match body.filter(|b| jsv::truthy(Some(b))) {
            Some(body) => Some(stringify(body)),
            None => message.map(str::to_owned),
        },
    }
    .filter(|m| !m.is_empty());
    match (status, msg) {
        (Some(status), Some(msg)) => format!("{} {msg}", number_to_string(status)),
        (Some(status), None) => format!("{} status code (no body)", number_to_string(status)),
        (None, Some(msg)) => msg,
        (None, None) => "(no status code or body)".to_owned(),
    }
}

/// The error of an `error` event of a stream: `data` is its text.
pub(crate) fn stream_error(data: &str) -> AppError {
    // `safeJSON(data) ?? data`.
    let body = json_parse(data)
        .ok()
        .filter(|body| *body != Value::Null)
        .unwrap_or_else(|| Value::String(data.into()));
    AppError::new(api_message(None, Some(&body), None))
}

/// The error of a response that is not ok, after its body is read.
async fn status_error(response: &Response) -> AppError {
    let text = match response.text().await {
        Ok(text) => text,
        Err(error) => error.to_string(),
    };
    let body = json_parse(&text).ok();
    let message = (!jsv::truthy(body.as_ref())).then_some(text.as_str());
    let mut error = AppError::new(api_message(Some(response.status), body.as_ref(), message));
    error.class = Some(ErrorClass::ApiStatus(response.status));
    error
}

/// The controller the SDK makes for one request: the caller's signal aborts it.
pub(crate) struct Linked {
    pub(crate) controller: Rc<AbortController>,
    source: Option<(AbortSignal, u64)>,
}

impl Linked {
    pub(crate) fn new(signal: Option<&AbortSignal>) -> Self {
        let controller = Rc::new(AbortController::new());
        let source = signal.map(|signal| {
            let target = controller.clone();
            let id = signal.add_listener(move |_| {
                target.abort(AbortReason::Aborted);
                Ok(())
            });
            (signal.clone(), id)
        });
        Linked { controller, source }
    }

    pub(crate) fn aborted(&self) -> bool {
        self.controller.signal().aborted()
    }
}

impl Drop for Linked {
    fn drop(&mut self) {
        if let Some((signal, id)) = self.source.take() {
            signal.remove_listener(id);
        }
    }
}

/// One `fetch` under the client's timeout, which ends with the response headers.
struct Timed {
    http: Http,
    controller: Rc<AbortController>,
}

impl Timed {
    async fn run(
        http: Http,
        controller: Rc<AbortController>,
        url: String,
        init: RequestInit,
    ) -> Result<Response, Thrown> {
        let timer = AbortSignal::timeout(TIMEOUT_MS).ok().map(|timer| {
            let id = timer.add_listener(move |_| {
                controller.abort(AbortReason::Aborted);
                Ok(())
            });
            (timer, id)
        });
        let response = http.fetch(&url, init).await;
        if let Some((timer, id)) = timer {
            timer.remove_listener(id);
        }
        response
    }
}

impl Fetch for Timed {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        start(Timed::run(
            self.http.clone(),
            self.controller.clone(),
            url.to_owned(),
            init,
        ))
    }

    fn random(&self) -> f64 {
        self.http.random()
    }
}

/// How long the client's own retry waits, from the headers of the failed response.
fn retry_delay(response: Option<&Response>, remaining: u32, random: &dyn Fn() -> f64) -> f64 {
    let header = |name: &str| response.and_then(|r| r.headers.get(name));
    let mut millis: Option<f64> = None;
    if let Some(value) = header("retry-after-ms").filter(|v| !v.is_empty()) {
        let parsed = parse_float(&value);
        if !parsed.is_nan() {
            millis = Some(parsed);
        }
    }
    if let Some(value) = header("retry-after").filter(|v| !v.is_empty())
        && !jsv::truthy(millis.map(Value::Number).as_ref())
    {
        let seconds = parse_float(&value);
        millis = Some(if seconds.is_nan() {
            sb_js::date::parse(&value) - sb_rt::date_now()
        } else {
            seconds * 1000.0
        });
    }
    millis.unwrap_or_else(|| {
        let tries = f64::from(CLIENT_MAX_RETRIES - remaining);
        let seconds = (0.5 * 2.0_f64.powf(tries)).min(8.0);
        seconds * (1.0 - random() * 0.25) * 1000.0
    })
}

fn should_retry(status: f64, hint: Option<&str>) -> bool {
    match hint {
        Some("true") => true,
        Some("false") => false,
        _ => status == 408.0 || status == 409.0 || status == 429.0 || status >= 500.0,
    }
}

impl Sdk {
    pub(crate) fn new(credential: Credential, env: &Env, http: Http) -> Self {
        let custom_headers = read_env(env, "ANTHROPIC_CUSTOM_HEADERS")
            .map(|text| {
                text.split('\n')
                    .filter_map(|line| line.split_once(':'))
                    .map(|(name, value)| {
                        let value = Value::from(sb_js::trim(value));
                        (JsString::from(sb_js::trim(name)), value)
                    })
                    .collect()
            })
            .unwrap_or_default();
        Sdk {
            http,
            credential,
            base_url: read_env(env, "ANTHROPIC_BASE_URL")
                .unwrap_or_else(|| DEFAULT_BASE_URL.to_owned()),
            custom_headers,
        }
    }

    /// `buildURL`: a query in the base URL is written again with the request's own after it.
    fn url(&self, path: &str, query: &[(&str, &str)]) -> Result<String, AppError> {
        let path = match path.strip_prefix('/') {
            Some(rest) if self.base_url.ends_with('/') => rest,
            _ => path,
        };
        let href = parse_url(&format!("{}{path}", self.base_url), None)
            .ok_or_else(|| jsv::type_error("Invalid URL"))?
            .href;
        // `fetch` leaves the fragment out.
        let href = href.split_once('#').map_or(href.as_str(), |(url, _)| url);
        let (address, stated) = href.split_once('?').unwrap_or((href, ""));
        let mut merged = Object::new();
        for (name, value) in url::form_urlencoded::parse(stated.as_bytes()) {
            merged.insert(&*name, &*value);
        }
        for (name, value) in query {
            merged.insert(*name, *value);
        }
        if merged.is_empty() {
            return Ok(href.to_owned());
        }
        let pairs: Vec<String> = merged
            .iter()
            .map(|(name, value)| {
                let value = jsv::text_of(value).to_string_lossy();
                let name = name.to_string_lossy();
                format!("{}={}", query_text(&name), query_text(&value))
            })
            .collect();
        Ok(format!("{address}?{}", pairs.join("&")))
    }

    fn headers(
        &self,
        retry_count: u32,
        json_body: bool,
        stream_helper: bool,
    ) -> Result<Vec<(String, String)>, AppError> {
        let mut headers = Vec::new();
        let agent = format!("Anthropic/JS {VERSION}");
        let retries = retry_count.to_string();
        let (os, arch) = (platform_os(), platform_arch());
        for (name, value) in [
            ("Accept", "application/json"),
            ("User-Agent", agent.as_str()),
            ("X-Stainless-Retry-Count", retries.as_str()),
            ("X-Stainless-Lang", "js"),
            ("X-Stainless-Package-Version", VERSION),
            ("X-Stainless-OS", os.as_str()),
            ("X-Stainless-Arch", arch.as_str()),
            ("X-Stainless-Runtime", "node"),
            ("X-Stainless-Runtime-Version", RUNTIME_VERSION),
            ("anthropic-version", "2023-06-01"),
        ] {
            set(&mut headers, name, value)?;
            // `messages.create` states a timeout; the model listing states none.
            if name == "X-Stainless-Retry-Count" && json_body {
                set(
                    &mut headers,
                    "X-Stainless-Timeout",
                    &number_to_string(TIMEOUT_MS / 1000.0),
                )?;
            }
        }
        let mut defaults = self.custom_headers.clone();
        match &self.credential {
            // The names the SDK passes through a `Headers` of its own come out in lower case.
            Credential::ApiKey(key) => set(&mut headers, "x-api-key", key)?,
            Credential::Subscription(token) => {
                set(&mut headers, "authorization", &format!("Bearer {token}"))?;
                defaults.insert("anthropic-beta", "oauth-2025-04-20");
            }
        }
        for (name, value) in defaults.iter() {
            let value = jsv::text_of(value).to_string_lossy();
            set(&mut headers, &name.to_string_lossy(), &value)?;
        }
        if json_body {
            set(&mut headers, "content-type", "application/json")?;
        }
        if stream_helper {
            set(&mut headers, "x-stainless-helper-method", "stream")?;
        }
        let has = |wanted: &str, truthy: &dyn Fn(&str) -> bool| {
            headers
                .iter()
                .any(|(n, v)| n.eq_ignore_ascii_case(wanted) && truthy(v))
        };
        if !has("x-api-key", &|v| !v.is_empty()) && !has("authorization", &|v| !v.is_empty()) {
            return Err(error_of(
                "Could not resolve authentication method. Expected one of apiKey, authToken, \
                 credentials, config, or profile to be set. Or for one of the \"X-Api-Key\" or \
                 \"Authorization\" headers to be explicitly omitted",
            ));
        }
        Ok(headers)
    }

    /// `POST /v1/messages`: no client retries, the middleware retries each attempt and reports
    /// its backoffs. The response is ok.
    pub(crate) async fn post_message(
        &self,
        body: String,
        link: &Linked,
        signal: Option<&AbortSignal>,
        streaming: bool,
        on_backoff: Option<Rc<dyn Fn(BackoffInfo)>>,
    ) -> Result<Response, AppError> {
        let url = self.url("/v1/messages", &[])?;
        let headers = self.headers(0, true, streaming)?;
        // The draw of the request's log id.
        self.http.random();
        if signal.is_some_and(AbortSignal::aborted) {
            return Err(aborted_error());
        }
        let init = RequestInit {
            method: Some("POST".to_owned()),
            headers,
            body: Some(FetchBody::Text(body)),
            signal: Some(link.controller.signal().clone()),
            manual_redirect: false,
        };
        let send: Rc<dyn Fetch> = Rc::new(Timed {
            http: self.http.clone(),
            controller: link.controller.clone(),
        });
        let options = FetchWithRetryOptions {
            caller_name: Some("claude".to_owned()),
            max_retries: Some(MIDDLEWARE_MAX_RETRIES.into()),
            network_max_retries: Some(MIDDLEWARE_MAX_RETRIES.into()),
            is_retryable_status: Some(Rc::new(|status, headers| {
                should_retry(status, headers.get("x-should-retry").as_deref())
            })),
            return_final_response: true,
            on_backoff,
            ..FetchWithRetryOptions::default()
        };
        let sent = retry_http_attempts(url, init, send, options).await;
        match sent {
            Ok(response) if response.ok() => Ok(response),
            Ok(response) => Err(status_error(&response).await),
            Err(_) if signal.is_some_and(AbortSignal::aborted) => Err(aborted_error()),
            Err(thrown) if is_timeout(&thrown) => Err(error_of(TIMED_OUT)),
            Err(thrown @ Thrown::Quota(_)) => {
                let mut error = AppError::from(thrown);
                error.name = QuotaExhaustedError::NAME.to_owned();
                Err(error)
            }
            Err(_) => Err(error_of(CONNECTION)),
        }
    }

    /// `models.list(query)`: the body a page is made of, which must be one `data` can be read of.
    pub(crate) async fn models_page(
        &self,
        query: &[(&str, &str)],
        signal: Option<&AbortSignal>,
    ) -> Result<Value, AppError> {
        let body = self.get("/v1/models", query, signal).await?;
        jsv::prop(Some(&body), "data")?;
        Ok(body)
    }

    /// A `GET` with the client's own retries; the parsed body.
    async fn get(
        &self,
        path: &str,
        query: &[(&str, &str)],
        signal: Option<&AbortSignal>,
    ) -> Result<Value, AppError> {
        let url = self.url(path, query)?;
        let remaining = Cell::new(CLIENT_MAX_RETRIES);
        loop {
            let headers = self.headers(CLIENT_MAX_RETRIES - remaining.get(), false, false)?;
            self.http.random();
            if signal.is_some_and(AbortSignal::aborted) {
                return Err(aborted_error());
            }
            let link = Linked::new(signal);
            let init = RequestInit {
                method: Some("GET".to_owned()),
                headers,
                body: None,
                signal: Some(link.controller.signal().clone()),
                manual_redirect: false,
            };
            let timed = Timed {
                http: self.http.clone(),
                controller: link.controller.clone(),
            };
            let random = || self.http.random();
            let delay = match timed.fetch(&url, init).await {
                Err(thrown) => {
                    if signal.is_some_and(AbortSignal::aborted) {
                        return Err(aborted_error());
                    }
                    if remaining.get() == 0 {
                        return Err(error_of(if is_timeout(&thrown) {
                            TIMED_OUT
                        } else {
                            CONNECTION
                        }));
                    }
                    retry_delay(None, remaining.get(), &random)
                }
                Ok(response) if response.ok() => return parsed_body(&response).await,
                Ok(response) => {
                    let hint = response.headers.get("x-should-retry");
                    if remaining.get() == 0 || !should_retry(response.status, hint.as_deref()) {
                        return Err(status_error(&response).await);
                    }
                    if let Some(body) = &response.body {
                        // `CancelReadableStream` swallows what cancelling says.
                        let _ = body.cancel().await;
                    }
                    retry_delay(Some(&response), remaining.get(), &random)
                }
            };
            sb_rt::sleep(delay).await;
            remaining.set(remaining.get() - 1);
        }
    }
}

/// `defaultParseResponse` of a response that is not a stream.
pub(crate) async fn parsed_body(response: &Response) -> Result<Value, AppError> {
    if response.status == 204.0 {
        return Ok(Value::Null);
    }
    let content_type = response.headers.get("content-type").unwrap_or_default();
    let media = sb_js::trim(content_type.split(';').next().unwrap_or_default());
    if media.contains("application/json") || media.ends_with("+json") {
        if response.headers.get("content-length").as_deref() == Some("0") {
            return Ok(Value::Undefined);
        }
        let text = response.text().await.map_err(AppError::from)?;
        return json_parse(&text);
    }
    let text = response.text().await.map_err(AppError::from)?;
    Ok(Value::String(JsString::from(text.as_str())))
}
