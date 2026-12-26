//! `WebClient` of `@slack/web-api` 7.14.1, what the channel and Bolt use of it: form-encoded
//! POSTs, its retry policy, the wait of a 429, and `files.uploadV2`.

use std::cell::RefCell;
use std::rc::Rc;

use sb_js::json::{self, Object, Value};
use sb_js::number::{number_to_string, parse_int};
use sb_net::common::env_proxy::EnvProxyAgent;
use sb_rt::{Task, sleep, start};

use super::encode::{file_form, form_body};
use super::{Call, SlackError, Upload, WebApi, member};

pub const SLACK_API_URL: &str = "https://slack.com/api/";
const USER_AGENT: &str = "@slack:socket-mode/2.0.5 @slack:bolt/4.6.0 @slack:web-api/7.14.1";

/// `retryConfig`, as the `retry` package reads it.
#[derive(Clone, Copy, Debug)]
pub struct RetryPolicy {
    pub retries: u32,
    pub factor: f64,
    pub randomize: bool,
    pub min_timeout: f64,
}

/// `tenRetriesInAboutThirtyMinutes`, the client's default.
pub const TEN_RETRIES_IN_ABOUT_THIRTY_MINUTES: RetryPolicy = RetryPolicy {
    retries: 10,
    factor: 1.96821,
    randomize: true,
    min_timeout: 1000.0,
};

/// What the Socket Mode client opens its connection with.
pub const SOCKET_MODE_RETRIES: RetryPolicy = RetryPolicy {
    retries: 100,
    factor: 1.3,
    randomize: false,
    min_timeout: 1000.0,
};

/// One answer of the server.
#[derive(Clone)]
pub struct Answer {
    pub status: u16,
    pub content_type: String,
    pub retry_after: Option<String>,
    pub body: Vec<u8>,
}

/// One POST. The error is the message of the network failure, as Node words it.
pub trait Transport {
    fn post(
        &self,
        url: String,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) -> Task<Result<Answer, String>>;
}

/// reqwest over TLS with Mozilla's roots plus `NODE_EXTRA_CA_CERTS`, through the environment's
/// proxy where there is one.
pub struct HttpTransport {
    client: reqwest::Client,
}

/// What Node says of a request that got no answer.
fn node_message(error: &reqwest::Error, url: &str) -> String {
    let parsed = reqwest::Url::parse(url).ok();
    let host = parsed
        .as_ref()
        .and_then(|u| u.host_str())
        .unwrap_or_default();
    let port = parsed
        .as_ref()
        .and_then(reqwest::Url::port_or_known_default)
        .unwrap_or(443);
    let mut cause: Option<&dyn std::error::Error> = Some(error);
    while let Some(this) = cause {
        if this.to_string().contains("dns error") {
            return format!("getaddrinfo ENOTFOUND {host}");
        }
        if let Some(io) = this.downcast_ref::<std::io::Error>() {
            return match io.kind() {
                std::io::ErrorKind::ConnectionRefused => {
                    format!("connect ECONNREFUSED {host}:{port}")
                }
                std::io::ErrorKind::ConnectionReset => "read ECONNRESET".to_owned(),
                _ => "socket hang up".to_owned(),
            };
        }
        cause = this.source();
    }
    "socket hang up".to_owned()
}

impl HttpTransport {
    pub fn new(agent: Option<EnvProxyAgent>) -> Result<Self, SlackError> {
        let mut builder = reqwest::Client::builder()
            .tls_backend_preconfigured(super::tls::client_config()?)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none());
        if let Some(agent) = agent {
            let proxy = reqwest::Url::parse(agent.proxy_href())
                .map_err(|e| SlackError::new(e.to_string()))?;
            builder = builder.proxy(reqwest::Proxy::custom(move |url| {
                let host = url.host_str().unwrap_or_default();
                let port = url.port_or_known_default().unwrap_or(443);
                (!agent.bypasses(host, port)).then(|| proxy.clone())
            }));
        }
        Ok(Self {
            client: builder
                .build()
                .map_err(|e| SlackError::new(e.to_string()))?,
        })
    }
}

impl Transport for HttpTransport {
    fn post(
        &self,
        url: String,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) -> Task<Result<Answer, String>> {
        let client = self.client.clone();
        start(async move {
            let mut request = client.post(&url).body(body);
            for (name, value) in headers {
                request = request.header(name, value);
            }
            let response = request.send().await.map_err(|e| node_message(&e, &url))?;
            let header = |name: &str| {
                response
                    .headers()
                    .get(name)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned)
            };
            let status = response.status().as_u16();
            let content_type = header("content-type").unwrap_or_default();
            let retry_after = header("retry-after");
            let body = response
                .bytes()
                .await
                .map_err(|e| node_message(&e, &url))?
                .to_vec();
            Ok(Answer {
                status,
                content_type,
                retry_after,
                body,
            })
        })
    }
}

struct Inner {
    token: String,
    /// The `Authorization` header given to the constructor, or the token's.
    authorization: Option<String>,
    base_url: String,
    retry: RetryPolicy,
    transport: Rc<dyn Transport>,
    random: Rc<dyn Fn() -> f64>,
    /// Set while a 429 holds the request queue.
    paused: RefCell<Option<Task<()>>>,
}

/// `WebClient`. Clones are the same client.
#[derive(Clone)]
pub struct WebClient(Rc<Inner>);

/// What a `WebClient` is made with.
pub struct WebClientOptions {
    pub base_url: String,
    pub retry: RetryPolicy,
    pub transport: Rc<dyn Transport>,
    /// `Math.random`, for the retry's jitter and the form's boundary.
    pub random: Rc<dyn Fn() -> f64>,
}

/// Why an attempt failed, and whether another is made.
struct Failed {
    error: SlackError,
    abort: bool,
}

fn again(error: SlackError) -> Failed {
    Failed {
        error,
        abort: false,
    }
}

impl WebClient {
    /// `new WebClient(token, options)`; `bearer` is the constructor's `Authorization` header.
    pub fn new(token: &str, bearer: Option<&str>, options: WebClientOptions) -> Self {
        let authorization = bearer
            .or((!token.is_empty()).then_some(token))
            .map(|t| format!("Bearer {t}"));
        Self(Rc::new(Inner {
            token: token.to_owned(),
            authorization,
            base_url: options.base_url,
            retry: options.retry,
            transport: options.transport,
            random: options.random,
            paused: RefCell::default(),
        }))
    }

    pub fn token(&self) -> &str {
        &self.0.token
    }

    async fn attempt(
        &self,
        url: &str,
        headers: &[(String, String)],
        body: &[u8],
    ) -> Result<Answer, Failed> {
        loop {
            let held = self.0.paused.borrow().clone();
            match held {
                Some(held) if !held.is_settled() => held.await,
                _ => break,
            }
        }
        let answer = self
            .0
            .transport
            .post(url.to_owned(), headers.to_vec(), body.to_vec())
            .await
            .map_err(|message| {
                again(SlackError::coded(
                    format!("A request error occurred: {message}"),
                    "slack_webapi_request_error",
                ))
            })?;
        if answer.status == 429 {
            let wait = answer
                .retry_after
                .as_deref()
                .map(|h| parse_int(h, 10))
                .filter(|n| !n.is_nan());
            let Some(wait) = wait else {
                return Err(Failed {
                    error: SlackError::new(format!(
                        "Retry header did not contain a valid timeout (url: {url}, retry-after header: {})",
                        answer.retry_after.as_deref().unwrap_or("undefined")
                    )),
                    abort: true,
                });
            };
            let held: Task<()> = Task::pending();
            *self.0.paused.borrow_mut() = Some(held.clone());
            sleep(wait * 1000.0).await;
            held.settle(());
            return Err(again(SlackError::new(format!(
                "A rate limit was exceeded (url: {url}, retry-after: {})",
                number_to_string(wait)
            ))));
        }
        if answer.status != 200 {
            return Err(again(SlackError {
                message: format!(
                    "An HTTP protocol error occurred: statusCode = {}",
                    answer.status
                ),
                code: Some("slack_webapi_http_error".to_owned()),
                status_code: Some(f64::from(answer.status)),
                retry_after: None,
            }));
        }
        Ok(answer)
    }

    /// `makeRequest`: the attempts under the retry policy.
    async fn request(
        self,
        url: String,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) -> Result<Answer, SlackError> {
        let policy = self.0.retry;
        let mut tried = 0;
        loop {
            match self.attempt(&url, &headers, &body).await {
                Ok(answer) => return Ok(answer),
                Err(failed) => {
                    if failed.abort || tried >= policy.retries {
                        return Err(failed.error);
                    }
                    let spread = if policy.randomize {
                        (self.0.random)() + 1.0
                    } else {
                        1.0
                    };
                    let wait = (spread * policy.min_timeout * policy.factor.powf(f64::from(tried))
                        + 0.5)
                        .floor();
                    tried += 1;
                    sleep(wait).await;
                }
            }
        }
    }

    /// The headers of one request: the client's, with `token` of the call over them.
    fn headers(&self, content_type: String, token: Option<&str>) -> Vec<(String, String)> {
        let mut headers = vec![
            (
                "accept".to_owned(),
                "application/json, text/plain, */*".to_owned(),
            ),
            ("user-agent".to_owned(), USER_AGENT.to_owned()),
            ("content-type".to_owned(), content_type),
        ];
        let authorization = token
            .map(|t| format!("Bearer {t}"))
            .or_else(|| self.0.authorization.clone());
        if let Some(authorization) = authorization {
            headers.push(("authorization".to_owned(), authorization));
        }
        headers
    }

    fn url(&self, method: &str) -> String {
        format!("{}{method}", self.0.base_url)
    }

    /// `apiCall(method, args)`.
    async fn api_call(self, method: String, args: Value) -> Result<Value, SlackError> {
        // `team_id` comes first, and an argument of that name replaces it.
        let token = member(&args, "token").as_str().map(|t| t.to_string_lossy());
        let headers = self.headers(
            "application/x-www-form-urlencoded".to_owned(),
            token.as_deref().filter(|t| !t.is_empty()),
        );
        let body = form_body(&args)?.into_bytes();
        let url = self.url(&method);
        let answer = start(self.clone().request(url, headers, body)).await?;
        result_of(&answer)
    }

    /// `files.uploadV2` of one Buffer: an upload URL, the bytes, the completion.
    async fn upload_v2(self, upload: Upload) -> Result<(), SlackError> {
        let filename = upload.filename.clone();
        let title = upload.title.clone().unwrap_or_else(|| filename.clone());
        let mut args = Object::new();
        args.insert("filename", filename.clone());
        args.insert("length", upload.file.len() as f64);
        let slot = start(
            self.clone()
                .api_call("files.getUploadURLExternal".to_owned(), Value::Object(args)),
        )
        .await?;
        let file_id = member(&slot, "file_id");
        let upload_url = member(&slot, "upload_url")
            .as_str()
            .map(|u| u.to_string_lossy())
            .filter(|u| !u.is_empty());
        let shown = |value: &Value| {
            value
                .as_str()
                .map_or_else(|| "undefined".to_owned(), |s| s.to_string_lossy())
        };
        let Some(upload_url) = upload_url else {
            return Err(SlackError::new(format!(
                "No upload url found for file (id: {}, filename: {filename}",
                shown(file_id)
            )));
        };

        let random = (self.0.random)();
        let boundary = format!("--------------------------{:024}", (random * 1e18) as u64);
        let body = file_form(&boundary, &upload.file);
        let headers = self.headers(format!("multipart/form-data; boundary={boundary}"), None);
        start(self.clone().request(upload_url, headers, body)).await?;

        if !file_id.as_str().is_some_and(|id| !id.is_empty()) {
            return Err(SlackError::new(
                "Missing required file id for file upload completion",
            ));
        }
        let mut file = Object::new();
        file.insert("id", file_id.clone());
        file.insert("title", title);
        let mut complete = Object::new();
        complete.insert("files", Value::Array(vec![Value::Object(file)]));
        complete.insert("channel_id", upload.channel_id.as_str());
        if let Some(comment) = upload.initial_comment {
            complete.insert("initial_comment", comment);
        }
        if let Some(thread_ts) = upload.thread_ts.filter(|t| !t.is_empty())
            && !upload.channel_id.is_empty()
        {
            complete.insert("thread_ts", thread_ts);
        }
        start(self.clone().api_call(
            "files.completeUploadExternal".to_owned(),
            Value::Object(complete),
        ))
        .await?;
        Ok(())
    }

    /// `client.<method>(args)`, as the `Promise` the SDK returns.
    pub fn call_promise(&self, method: &str, args: Value) -> Call {
        start(self.clone().api_call(method.to_owned(), args))
    }
}

/// `buildResult` and the checks of `apiCall`.
fn result_of(answer: &Answer) -> Result<Value, SlackError> {
    let text = String::from_utf8_lossy(&answer.body);
    let data = json::parse(&text).unwrap_or_else(|_| {
        let mut failed = Object::new();
        failed.insert("ok", false);
        failed.insert("error", text.as_ref());
        Value::Object(failed)
    });
    let ok = matches!(member(&data, "ok"), Value::Bool(true));
    let gzip = answer.content_type == "application/gzip";
    if !ok && (!gzip || matches!(member(&data, "ok"), Value::Bool(false))) {
        let error = match member(&data, "error") {
            Value::String(s) => s.to_string_lossy(),
            Value::Undefined => "undefined".to_owned(),
            other => json::stringify(other).unwrap_or_default(),
        };
        return Err(SlackError::coded(
            format!("An API error occurred: {error}"),
            "slack_webapi_platform_error",
        ));
    }
    Ok(data)
}

impl WebApi for WebClient {
    fn call(&self, method: &str, args: Value) -> Call {
        self.call_promise(method, args)
    }

    fn upload(&self, upload: Upload) -> Call<()> {
        start(self.clone().upload_v2(upload))
    }
}
