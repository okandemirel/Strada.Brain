//! `WebClient` of `@slack/web-api` 7.14.1, what the channel and Bolt use of it: form-encoded
//! POSTs, its retry policy, the wait of a 429, and `files.uploadV2`.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::io::Read as _;
use std::net::IpAddr;
#[cfg(any(test, feature = "test-hooks"))]
use std::net::SocketAddr;
use std::rc::Rc;

use flate2::read::{MultiGzDecoder, ZlibDecoder};
use sb_js::json::{self, Object, Value};
use sb_js::number::{number_to_string, parse_int};
use sb_net::common::env_proxy::EnvProxyAgent;
use sb_rt::{Task, sleep, start};

use super::console::{self, APP, Level, inspect_strings};
use super::dial;
use super::encode::{file_form, form_body};
use super::value::{is_truthy, reading, to_text, type_of};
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

    /// The POST of `respond`, which goes where its answers send it.
    fn post_following(
        &self,
        url: String,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) -> Task<Result<Answer, String>> {
        self.post(url, headers, body)
    }
}

/// reqwest over TLS with Mozilla's roots plus `NODE_EXTRA_CA_CERTS`, through the environment's
/// proxy where there is one.
pub struct HttpTransport {
    client: reqwest::Client,
    names: Names,
    proxied: bool,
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
            if let Some((message, _)) = sb_net::net::request_fault(io, error.is_connect()) {
                return message;
            }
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

/// The addresses of host names: the system's, or those a test gives.
#[derive(Clone, Default)]
struct Names(std::sync::Arc<HashMap<String, Vec<IpAddr>>>);

impl Names {
    pub(super) async fn resolve(self, host: String) -> std::io::Result<Vec<IpAddr>> {
        if let Some(given) = self.0.get(&host) {
            return Ok(given.clone());
        }
        let found = tokio::net::lookup_host((host.as_str(), 0)).await?;
        Ok(found.map(|address| address.ip()).collect())
    }
}

#[cfg(any(test, feature = "test-hooks"))]
impl reqwest::dns::Resolve for Names {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let found = self.clone().resolve(name.as_str().to_owned());
        Box::pin(async move {
            let found = found.await?.into_iter();
            let found: reqwest::dns::Addrs = Box::new(found.map(|ip| SocketAddr::new(ip, 0)));
            Ok(found)
        })
    }
}

/// What axios takes.
const ACCEPT_ENCODING: &str = "gzip, compress, deflate, br";

fn builder() -> Result<reqwest::ClientBuilder, SlackError> {
    let encodings = reqwest::header::HeaderValue::from_static(ACCEPT_ENCODING);
    Ok(reqwest::Client::builder()
        .default_headers(
            [(reqwest::header::ACCEPT_ENCODING, encodings)]
                .into_iter()
                .collect(),
        )
        .tls_backend_preconfigured(super::tls::client_config()?)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none()))
}

impl HttpTransport {
    pub fn new(agent: Option<EnvProxyAgent>) -> Result<Self, SlackError> {
        Self::built(builder()?, agent, Names::default())
    }

    /// A transport that takes the addresses of the names in `names` from there.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn resolving(names: HashMap<String, Vec<IpAddr>>) -> Result<Self, SlackError> {
        let names = Names(std::sync::Arc::new(names));
        let builder = builder()?.dns_resolver(names.clone());
        Self::built(builder, None, names)
    }

    fn built(
        mut builder: reqwest::ClientBuilder,
        agent: Option<EnvProxyAgent>,
        names: Names,
    ) -> Result<Self, SlackError> {
        let proxied = agent.is_some();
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
            names,
            proxied,
        })
    }
}

/// `maxRedirects` of `follow-redirects`.
const MAX_REDIRECTS: u32 = 21;

/// What a request is sent with.
struct Exchange {
    client: reqwest::Client,
    names: Names,
    proxied: bool,
}

impl Exchange {
    /// One request, up to the head of its answer.
    async fn send(
        &self,
        method: reqwest::Method,
        url: &str,
        headers: &[(String, String)],
        body: Vec<u8>,
    ) -> Result<reqwest::Response, String> {
        let mut request = self.client.request(method, url).body(body);
        for (name, value) in headers {
            request = request.header(name, value);
        }
        match request.send().await {
            Ok(response) => Ok(response),
            Err(error) => Err(self.no_answer(&error, url).await),
        }
    }

    async fn no_answer(&self, error: &reqwest::Error, url: &str) -> String {
        let message = node_message(error, url);
        if self.proxied || !error.is_connect() || !connect_failed(error) {
            return message;
        }
        self.each_address(url).await.unwrap_or(message)
    }

    /// Node words the failure of each address, and axios joins them. reqwest keeps only the last
    /// one's, so each is tried once more.
    async fn each_address(&self, url: &str) -> Option<String> {
        let url = reqwest::Url::parse(url).ok()?;
        let port = url.port_or_known_default()?;
        let host = url.host_str()?.trim_matches(['[', ']']).to_owned();
        let found = match host.parse() {
            Ok(address) => vec![address],
            Err(_) => self.names.clone().resolve(host).await.ok()?,
        };
        let failed = dial::connect(found, port, Some(REPROBE_MS)).await.err()?;
        (!failed.is_empty()).then(|| failed.join("; "))
    }
}

/// Whether the error under `error` is that of a connection attempt.
fn connect_failed(error: &reqwest::Error) -> bool {
    let mut cause: Option<&dyn std::error::Error> = Some(error);
    while let Some(this) = cause {
        if let Some(io) = this.downcast_ref::<std::io::Error>() {
            return dial::is_connect_failure(io.kind());
        }
        cause = this.source();
    }
    false
}

/// An address that did not answer the request is not waited for again.
const REPROBE_MS: f64 = 250.0;

/// The whole answer to a request sent to `url`.
async fn answer(response: reqwest::Response, url: &str) -> Result<Answer, String> {
    let retry_after = response.headers().get("retry-after");
    let retry_after = retry_after.and_then(|v| v.to_str().ok()).map(str::to_owned);
    let status = response.status().as_u16();
    // reqwest unpacks the other encodings offered and takes their header off.
    let compressed = response
        .headers()
        .get("content-encoding")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| matches!(&*sb_js::to_lower_case(v), "compress" | "x-compress"));
    let body = response.bytes().await;
    let body = body.map_err(|e| match node_message(&e, url) {
        // An answer that ends early, in axios's words.
        ended if ended == "socket hang up" => "stream has been aborted".to_owned(),
        other => other,
    })?;
    let body = match compressed {
        true => unzip(&body)?,
        false => body.to_vec(),
    };
    Ok(Answer {
        status,
        retry_after,
        body,
    })
}

/// `zlib.createUnzip`, as axios uses it: gzip or zlib data, and what there is of it where it
/// ends early.
fn unzip(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut unpacked = Vec::new();
    let read = match data {
        [] => return Ok(unpacked),
        [0x1f, 0x8b, ..] => MultiGzDecoder::new(data).read_to_end(&mut unpacked),
        [first, second, ..]
            if first & 0x0f != 8 || u16::from_be_bytes([*first, *second]) % 31 != 0 =>
        {
            return Err("incorrect header check".to_owned());
        }
        _ => ZlibDecoder::new(data).read_to_end(&mut unpacked),
    };
    match read {
        Err(error) if error.kind() != std::io::ErrorKind::UnexpectedEof => Err(error.to_string()),
        _ => Ok(unpacked),
    }
}

/// Where a 3xx sends its request on to, if anywhere.
fn location(response: &reqwest::Response) -> Option<String> {
    let location = response.headers().get("location")?;
    // Node reads a header's bytes as characters.
    let location: String = location
        .as_bytes()
        .iter()
        .copied()
        .map(char::from)
        .collect();
    (response.status().is_redirection() && !location.is_empty()).then_some(location)
}

impl HttpTransport {
    fn exchange(&self) -> Exchange {
        Exchange {
            client: self.client.clone(),
            names: self.names.clone(),
            proxied: self.proxied,
        }
    }
}

impl Transport for HttpTransport {
    fn post(
        &self,
        url: String,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) -> Task<Result<Answer, String>> {
        let exchange = self.exchange();
        start(async move {
            let sent = exchange.send(reqwest::Method::POST, &url, &headers, body);
            answer(sent.await?, &url).await
        })
    }

    /// As `follow-redirects`, which axios sends through: any 3xx that names a place is gone to,
    /// with a `GET` without a body after a 301, 302 or 303 to a `POST`.
    fn post_following(
        &self,
        mut url: String,
        mut headers: Vec<(String, String)>,
        mut body: Vec<u8>,
    ) -> Task<Result<Answer, String>> {
        let exchange = self.exchange();
        start(async move {
            let mut method = reqwest::Method::POST;
            let mut redirects = 0;
            // The agent behind a proxy is an `https.Agent`: Node takes no `http:` with it.
            let refused = |url: &reqwest::Url| exchange.proxied && url.scheme() == "http";
            const NOT_HTTPS: &str = r#"Protocol "http:" not supported. Expected "https:""#;
            if reqwest::Url::parse(&url).is_ok_and(|url| refused(&url)) {
                return Err(NOT_HTTPS.to_owned());
            }
            loop {
                let sent = exchange.send(method.clone(), &url, &headers, body.clone());
                let response = sent.await?;
                let Some(location) = location(&response) else {
                    return answer(response, &url).await;
                };
                let status = response.status().as_u16();
                // What is left of the answer is not waited for.
                drop(response);
                redirects += 1;
                if redirects > MAX_REDIRECTS {
                    return Err("Maximum number of redirects exceeded".to_owned());
                }
                if method == reqwest::Method::POST && matches!(status, 301..=303) {
                    method = reqwest::Method::GET;
                    body = Vec::new();
                    headers.retain(|(name, _)| !name.starts_with("content-"));
                }
                let failed = |why: String| format!("Redirected request failed: {why}");
                let mut next = reqwest::Url::parse(&url)
                    .and_then(|base| base.join(&location))
                    .map_err(|_| failed("Invalid URL".to_owned()))?;
                if !matches!(next.scheme(), "http" | "https") {
                    return Err(failed(format!("Unsupported protocol {}:", next.scheme())));
                }
                if refused(&next) {
                    return Err(failed(NOT_HTTPS.to_owned()));
                }
                // The library passes no name or password on.
                let _ = next.set_username("");
                let _ = next.set_password(None);
                url = next.into();
            }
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
    queue: RequestQueue,
}

/// `maxRequestConcurrency`.
const MAX_REQUESTS: usize = 100;

/// The client's `p-queue`: requests in the order they were asked for, a hundred at a time, none
/// started while a 429 holds it.
#[derive(Default)]
struct RequestQueue {
    paused: Cell<bool>,
    running: Cell<usize>,
    waiting: RefCell<VecDeque<Task<()>>>,
}

impl RequestQueue {
    async fn enter(&self) {
        let turn: Task<()> = Task::pending();
        self.waiting.borrow_mut().push_back(turn.clone());
        self.advance();
        // One that starts at once waits no tick.
        if !turn.is_settled() {
            turn.await;
        }
    }

    fn leave(&self) {
        self.running.set(self.running.get() - 1);
        self.advance();
    }

    fn resume(&self) {
        self.paused.set(false);
        self.advance();
    }

    fn advance(&self) {
        while !self.paused.get() && self.running.get() < MAX_REQUESTS {
            let Some(next) = self.waiting.borrow_mut().pop_front() else {
                return;
            };
            self.running.set(self.running.get() + 1);
            next.settle(());
        }
    }
}

/// `WebClient`. Clones are the same client.
#[derive(Clone)]
pub struct WebClient(Rc<Inner>);

/// What a `WebClient` is made with.
pub struct WebClientOptions {
    pub base_url: String,
    pub retry: RetryPolicy,
    pub transport: Rc<dyn Transport>,
    /// `Math.random`, for the retry's jitter.
    pub random: Rc<dyn Fn() -> f64>,
}

/// `form-data`'s boundary.
fn boundary() -> String {
    let mut bytes = [0_u8; 12];
    if let Err(error) = getrandom::fill(&mut bytes) {
        panic!("no random bytes for a boundary: {error}");
    }
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("--------------------------{hex}")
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

impl RetryPolicy {
    /// `retry.timeouts`: every wait is drawn before the first attempt, and they are sorted.
    fn waits(&self, random: &dyn Fn() -> f64) -> VecDeque<f64> {
        let mut waits: Vec<f64> = (0..self.retries)
            .map(|attempt| {
                let spread = if self.randomize { random() + 1.0 } else { 1.0 };
                (spread * self.min_timeout * self.factor.powf(f64::from(attempt)) + 0.5).floor()
            })
            .collect();
        waits.sort_by(f64::total_cmp);
        waits.into()
    }
}

/// `mainError`: the message that came most often, the later one of two as frequent.
fn main_error(errors: Vec<SlackError>) -> SlackError {
    let mut counts: HashMap<String, usize> = HashMap::new();
    let (mut main, mut most) = (SlackError::default(), 0);
    for error in errors {
        let count = counts.entry(error.message.clone()).or_default();
        *count += 1;
        if *count >= most {
            most = *count;
            main = error;
        }
    }
    main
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
            queue: RequestQueue::default(),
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
        let answer = self
            .0
            .transport
            .post(url.to_owned(), headers.to_vec(), body.to_vec())
            .await
            .map_err(|message| {
                request_failed(&message);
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
                let message = format!(
                    "Retry header did not contain a valid timeout (url: {url}, retry-after header: {})",
                    answer.retry_after.as_deref().unwrap_or("undefined")
                );
                request_failed(&message);
                return Err(Failed {
                    error: SlackError::new(message),
                    abort: true,
                });
            };
            console::line(
                Level::Info,
                APP,
                &format!(
                    "API Call failed due to rate limiting. Will retry in {} seconds.",
                    number_to_string(wait)
                ),
            );
            self.0.queue.paused.set(true);
            sleep(wait * 1000.0).await;
            self.0.queue.resume();
            let message = format!(
                "A rate limit was exceeded (url: {url}, retry-after: {})",
                number_to_string(wait)
            );
            request_failed(&message);
            return Err(again(SlackError::new(message)));
        }
        if answer.status != 200 {
            let message = format!(
                "An HTTP protocol error occurred: statusCode = {}",
                answer.status
            );
            request_failed(&message);
            return Err(again(SlackError {
                message,
                code: Some("slack_webapi_http_error".to_owned()),
                status_code: Some(f64::from(answer.status)),
                retry_after: None,
            }));
        }
        Ok(answer)
    }

    /// `makeRequest`: the attempts under the retry policy. A body that cannot be encoded fails each
    /// of them, for the encoding is part of the attempt.
    async fn request(
        self,
        url: String,
        headers: Vec<(String, String)>,
        body: Result<Vec<u8>, SlackError>,
    ) -> Result<Answer, SlackError> {
        let mut waits = self.0.retry.waits(&*self.0.random);
        let mut errors = Vec::new();
        loop {
            self.0.queue.enter().await;
            let done = match &body {
                Ok(body) => self.attempt(&url, &headers, body).await,
                Err(error) => {
                    request_failed(&error.message);
                    Err(again(error.clone()))
                }
            };
            self.0.queue.leave();
            match done {
                Ok(answer) => return Ok(answer),
                Err(failed) if failed.abort => return Err(failed.error),
                Err(failed) => errors.push(failed.error),
            }
            match waits.pop_front() {
                Some(wait) => sleep(wait).await,
                None => return Err(main_error(errors)),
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
    async fn api_call(self, method: String, mut args: Value) -> Result<Value, SlackError> {
        // `{ team_id, ...options }`.
        if let Value::Object(given) = &args
            && let Some(team) = given.get("team_id")
        {
            let mut first = Object::new();
            first.insert("team_id", team.clone());
            for (key, value) in given.iter() {
                first.insert(key.clone(), value.clone());
            }
            args = Value::Object(first);
        }
        warn_of_arguments(&method, &args);
        let token = member(&args, "token").as_str().map(|t| t.to_string_lossy());
        let headers = self.headers(
            "application/x-www-form-urlencoded".to_owned(),
            token.as_deref().filter(|t| !t.is_empty()),
        );
        let body = form_body(&args).map(String::into_bytes);
        let url = self.url(&method);
        let answer = start(self.clone().request(url, headers, body)).await?;
        result_of(&answer)
    }

    /// `files.uploadV2` of one Buffer: an upload URL, the bytes, the completion.
    async fn upload_v2(self, upload: Upload) -> Result<(), SlackError> {
        let filename = upload.filename.clone();
        warn_of_filename(&filename.to_string_lossy());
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

        let boundary = boundary();
        let body = file_form(&boundary, &upload.file);
        let headers = self.headers(format!("multipart/form-data; boundary={boundary}"), None);
        start(self.clone().request(upload_url, headers, Ok(body))).await?;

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

/// What `makeRequest` says of an attempt that failed.
fn request_failed(message: &str) {
    console::line(Level::Warn, APP, &format!("http request failed {message}"));
}

/// `warnIfMissingOrInvalidFileNameAndDefault`.
fn warn_of_filename(filename: &str) {
    let text = if filename.is_empty() {
        "filename is a required field for files.uploadV2. \n For backwards compatibility and ease \
         of migration, defaulting the filename. For best experience and consistent unfurl \
         behavior, you should set the filename property with correct file extension, e.g. \
         image.png, text.txt"
            .to_owned()
    } else if !filename.contains('.') {
        format!(
            "filename supplied '{filename}' may be missing a proper extension. Missing extenions \
             may result in unexpected unfurl behavior when shared"
        )
    } else {
        return;
    };
    console::line(Level::Warn, APP, &text);
}

/// `warnIfFallbackIsMissing` and `warnIfThreadTsIsNotString`.
fn warn_of_arguments(method: &str, args: &Value) {
    if !matches!(
        method,
        "chat.postEphemeral" | "chat.postMessage" | "chat.scheduleMessage"
    ) {
        return;
    }
    let warn = |text: &str| console::line(Level::Warn, APP, text);
    let missing_text = format!(
        "The top-level `text` argument is missing in the request payload for a {method} call - \
         It's a best practice to always provide a `text` argument when posting a message. The \
         `text` is used in places where the content cannot be rendered such as: system push \
         notifications, assistive technology such as screen readers, etc."
    );
    let text = member(args, "text");
    let markdown = member(args, "markdown_text");
    let empty = |v: &Value| v.as_str().is_some_and(|s| s.units().is_empty());
    let no_text = (matches!(text, Value::Undefined | Value::Null) || empty(text))
        && (matches!(markdown, Value::Undefined)
            || matches!(member(args, "markdown"), Value::Null)
            || empty(markdown));
    let attachments = member(args, "attachments").as_array().unwrap_or_default();
    let no_fallback = attachments.iter().any(|attachment| {
        let fallback = member(attachment, "fallback");
        !is_truthy(fallback)
            || fallback
                .as_str()
                .is_some_and(|s| sb_js::trim(&s.to_string_lossy()).is_empty())
    });
    if !attachments.is_empty() {
        if no_fallback && no_text {
            warn(&missing_text);
            warn(&format!(
                "Additionally, the attachment-level `fallback` argument is missing in the request \
                 payload for a {method} call - To avoid this warning, it is recommended to always \
                 provide a top-level `text` argument when posting a message. Alternatively, you \
                 can provide an attachment-level `fallback` argument, though this is now \
                 considered a legacy field (see https://docs.slack.dev/legacy/legacy-messaging/\
                 legacy-secondary-message-attachments for more details)."
            ));
        }
    } else if no_text {
        warn(&missing_text);
    }
    if !matches!(
        member(args, "thread_ts"),
        Value::Undefined | Value::String(_)
    ) {
        warn(&format!(
            "The given thread_ts value in the request payload for a {method} call is a float \
             value. We highly recommend using a string value instead."
        ));
    }
}

/// The warnings and errors an answer's `response_metadata` carries.
fn warn_of_metadata(metadata: &Value) {
    if let Some(warnings) = member(metadata, "warnings").as_array() {
        let all: Vec<String> = warnings.iter().map(to_text).collect();
        for (index, warning) in all.iter().enumerate() {
            let text = format!("{warning} {index} {}", inspect_strings(&all));
            console::line(Level::Warn, APP, &text);
        }
    }
    for message in member(metadata, "messages").as_array().unwrap_or_default() {
        let message = to_text(message);
        let after = |tag| {
            let (_, rest) = message.split_once(tag)?;
            let line = rest.split(['\n', '\r', '\u{2028}', '\u{2029}']).next()?;
            Some(sb_js::trim(line).to_owned())
        };
        if let Some(said) = after("[ERROR]") {
            console::line(Level::Error, APP, &said);
        } else if let Some(said) = after("[WARN]") {
            console::line(Level::Warn, APP, &said);
        }
    }
}

/// `buildResult` and the checks of `apiCall`.
fn result_of(answer: &Answer) -> Result<Value, SlackError> {
    let text = String::from_utf8_lossy(&answer.body);
    // axios parses the body, and `buildResult` parses what is still a string.
    let mut data = json::parse(&text).unwrap_or_else(|_| Value::from(text.as_ref()));
    if let Value::String(text) = &data {
        data = json::parse(&text.to_string_lossy()).unwrap_or_else(|_| {
            let mut failed = Object::new();
            failed.insert("ok", false);
            failed.insert("error", text.clone());
            Value::Object(failed)
        });
    }
    warn_of_metadata(member(&data, "response_metadata"));
    match &data {
        Value::Object(_) | Value::Array(_) => {}
        Value::Null => return Err(reading(&data, "response_metadata")),
        other => {
            return Err(SlackError::new(format!(
                "Cannot create property 'response_metadata' on {} '{}'",
                type_of(other),
                to_text(other)
            )));
        }
    }
    if !is_truthy(member(&data, "ok")) {
        return Err(SlackError::coded(
            format!("An API error occurred: {}", to_text(member(&data, "error"))),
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
