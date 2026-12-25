//! `skills/bundled/web-search`: fetches a URL and searches the web through DuckDuckGo.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::{Object, Value};
use sb_js::number::number_to_string;
use sb_js::uri::encode_uri_component;
use sb_js::whatwg_url::parse_url;
use sb_js::{JsString, Regex, trim, trim_units};
use sb_rt::{AbortController, AbortReason, AbortSignal, Task, TimerHandle, set_timeout, start};
use sb_security::security::browser_security::{
    FetchError, FetchResponse, FetchWithPolicyOptions, PinnedTransport, TargetResolver,
    discard_body, fetch_with_policy,
};

use super::common::{concat, fail, ok, string_input, tool_declaration};

/// Most UTF-16 units returned from a fetched URL.
const MAX_CONTENT_LENGTH: usize = 8000;
/// Most bytes of a fetched body read; the rest is never pulled.
const MAX_FETCH_BYTES: usize = 1024 * 1024;
const FETCH_TIMEOUT_MS: f64 = 10_000.0;
const MAX_SEARCH_RESULTS: usize = 5;

/// `response.body.getReader()`.
pub trait BodyReader {
    /// The next chunk; `None` at the end.
    fn read(&self) -> Task<Result<Option<Vec<u8>>, AppError>>;
    fn cancel(&self) -> Task<Result<(), AppError>>;
}

/// What `web_fetch_url` reads of the transport's own response.
pub trait ResponseReading {
    fn status_text(&self, response: &FetchResponse) -> String;
    /// `None` where the response has no body.
    fn reader(&self, response: &FetchResponse) -> Option<Rc<dyn BodyReader>>;
}

/// The global `fetch`, as `web_search` calls it.
pub trait PlainFetch {
    fn fetch(
        &self,
        url: &str,
        headers: Object,
        signal: AbortSignal,
    ) -> Task<Result<Rc<dyn PlainResponse>, AppError>>;
}

pub trait PlainResponse {
    fn status(&self) -> f64;
    /// The bytes of the whole body; `text()` decodes them.
    fn bytes(&self) -> Task<Result<Vec<u8>, AppError>>;
}

/// What the two tools reach the network through.
#[derive(Clone)]
pub struct WebWorld {
    /// undici's `Agent` and `fetch`.
    pub transport: Rc<dyn PinnedTransport>,
    pub reading: Rc<dyn ResponseReading>,
    pub fetch: Rc<dyn PlainFetch>,
    /// `None`: the system's resolver.
    pub resolver: Option<TargetResolver>,
}

/// `response.ok`.
fn is_ok(status: f64) -> bool {
    (200.0..300.0).contains(&status)
}

fn user_agent() -> Object {
    let mut headers = Object::new();
    headers.insert("User-Agent", Value::from("StradaBrain/1.0"));
    headers
}

/// The controller of one request and the timer that aborts it.
fn timeout() -> (AbortSignal, TimerHandle) {
    let controller = AbortController::default();
    let signal = controller.signal().clone();
    let timer = set_timeout(FETCH_TIMEOUT_MS, move || {
        controller.abort(AbortReason::Aborted);
    });
    (signal, timer)
}

/// Shape of the URL only: the target policy classifies the addresses before each request.
fn validate_url(url: &str) -> Result<&str, &'static str> {
    let trimmed = trim(url);
    if trimmed.is_empty() {
        return Err("URL parameter is required.");
    }
    // `/^https?:\/\//i`
    let has_scheme = [b"http://".as_slice(), b"https://"].iter().any(|scheme| {
        trimmed
            .as_bytes()
            .get(..scheme.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(scheme))
    });
    if !has_scheme {
        return Err("Only http:// and https:// URLs are allowed.");
    }
    if parse_url(trimmed, None).is_none() {
        return Err("Invalid URL format.");
    }
    Ok(trimmed)
}

/// `new TextDecoder().decode(bytes)`: UTF-8 without its byte order mark.
fn decode(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
}

/// At most `MAX_FETCH_BYTES` of a body as text, and whether that was all of it; the stream is
/// then cancelled.
async fn read_body_capped(reader: Rc<dyn BodyReader>) -> Result<(String, bool), AppError> {
    let mut bytes = Vec::new();
    let read = loop {
        match reader.read().await {
            Err(error) => break Err(error),
            Ok(None) => break Ok(true),
            Ok(Some(chunk)) => {
                let room = MAX_FETCH_BYTES - bytes.len();
                if chunk.len() > room {
                    bytes.extend_from_slice(chunk.get(..room).unwrap_or_default());
                    break Ok(false);
                }
                bytes.extend_from_slice(&chunk);
            }
        }
    };
    // Stops the transfer when we stopped early; a no-op after a full read.
    let cancelling = reader.cancel();
    let _ = start(async move { cancelling.await.is_ok() }).await;
    read.map(|complete| (decode(&bytes), complete))
}

fn fetch_failed(message: &str, timed_out: &str) -> ToolExecutionResult {
    if message.contains("abort") {
        fail(timed_out)
    } else {
        fail(format!("Error: {message}"))
    }
}

/// The `try` of `web_fetch_url` once the response is there.
async fn answer(
    reading: Rc<dyn ResponseReading>,
    response: FetchResponse,
) -> Result<ToolExecutionResult, AppError> {
    if !is_ok(response.status) {
        // A body nobody reads keeps the request in flight, which `dispose` would wait on.
        start(discard_body(response.body.clone())).await;
        return Ok(fail(format!(
            "Error: HTTP {} {}",
            number_to_string(response.status),
            reading.status_text(&response)
        )));
    }

    let (text, complete) = match reading.reader(&response) {
        Some(reader) => start(read_body_capped(reader)).await?,
        None => start(async { Ok::<_, AppError>((String::new(), true)) }).await?,
    };
    let text = JsString::from(text.as_str());
    if complete && text.len() <= MAX_CONTENT_LENGTH {
        return Ok(ok(text));
    }
    let total = if complete {
        format!("{} chars total", text.len())
    } else {
        format!("response larger than {MAX_FETCH_BYTES} bytes")
    };
    Ok(ok(concat(&[
        &text.slice(0, Some(MAX_CONTENT_LENGTH as i64)),
        &format!("\n\n[Truncated — {total}]").as_str().into(),
    ])))
}

struct FetchUrl(WebWorld);

#[async_trait::async_trait(?Send)]
impl IToolBase for FetchUrl {
    tool_declaration!(
        "web_fetch_url",
        "Fetch the text content of a URL. Returns the response body truncated to 8000 characters.",
        r#"{"type":"object","properties":{"url":{"type":"string","description":"The URL to fetch (must start with http:// or https://)"}},"required":["url"]}"#
    );

    async fn execute(
        &self,
        input: Object,
        _context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let url_input = string_input(&input, "url").to_string_lossy();
        let url = match validate_url(&url_input) {
            Ok(url) => url.to_owned(),
            Err(error) => return Ok(fail(format!("Error: {error}"))),
        };

        let (signal, timer) = timeout();
        let options = FetchWithPolicyOptions {
            signal: Some(signal),
            headers: Some(user_agent()),
            resolver: self.0.resolver.clone(),
            ..FetchWithPolicyOptions::default()
        };
        let mut dispose = None;
        let fetched = start(fetch_with_policy(self.0.transport.clone(), url, options)).await;
        let outcome = match fetched {
            Ok(fetched) => {
                dispose = Some(fetched.dispose);
                answer(self.0.reading.clone(), fetched.response)
                    .await
                    .map_err(FetchError::Thrown)
            }
            Err(error) => Err(error),
        };
        let result = outcome.unwrap_or_else(|error| match error {
            FetchError::Forbidden(refused) => fail(format!(
                "Error: Access to internal/private network addresses is blocked. {}",
                refused.message
            )),
            FetchError::Thrown(error) => {
                fetch_failed(&error.message, "Error: Request timed out after 10 seconds.")
            }
        });
        timer.clear();
        if let Some(dispose) = dispose {
            start(dispose.dispose()).await;
        }
        Ok(result)
    }
}

/// The text of each match of `source`, tags stripped, until there are enough.
fn anchors(source: &str, html: &JsString, results: &mut Vec<String>) -> Result<(), AppError> {
    let failed = |e: sb_js::JsError| AppError::new(e.message);
    let mut anchor = Regex::new(source, "gi").map_err(failed)?;
    let mut tag = Regex::new("<[^>]+>", "g").map_err(failed)?;
    while results.len() < MAX_SEARCH_RESULTS {
        let Some(found) = anchor.exec_js(html).map_err(failed)? else {
            break;
        };
        let raw = found.groups.get(1).cloned().flatten().unwrap_or_default();
        let text = trim(&tag.replace(&raw, "").map_err(failed)?).to_owned();
        if !text.is_empty() {
            results.push(text);
        }
    }
    Ok(())
}

/// The result snippets of DuckDuckGo's page, or its result titles where there are none.
fn extract_search_results(html: &str) -> Result<Vec<String>, AppError> {
    let html = JsString::from(html);
    let mut results = Vec::new();
    anchors(
        r#"<a[^>]*class="result__snippet"[^>]*>([\s\S]*?)<\/a>"#,
        &html,
        &mut results,
    )?;
    if results.is_empty() {
        anchors(
            r#"<a[^>]*class="result__a"[^>]*>([\s\S]*?)<\/a>"#,
            &html,
            &mut results,
        )?;
    }
    Ok(results)
}

/// The `try` of `web_search`.
async fn search(
    fetch: Rc<dyn PlainFetch>,
    url: String,
    signal: AbortSignal,
    query: JsString,
) -> Result<ToolExecutionResult, AppError> {
    let response = fetch.fetch(&url, user_agent(), signal).await?;
    if !is_ok(response.status()) {
        return Ok(fail(format!(
            "Error: Search request failed with HTTP {}",
            number_to_string(response.status())
        )));
    }

    let html = decode(&response.bytes().await?);
    let results = extract_search_results(&html)?;
    if results.is_empty() {
        return Ok(ok("No results found."));
    }
    let formatted: Vec<String> = results
        .iter()
        .enumerate()
        .map(|(i, r)| format!("{}. {r}", i + 1))
        .collect();
    Ok(ok(concat(&[
        &"Search results for \"".into(),
        &query,
        &format!("\":\n{}", formatted.join("\n")).as_str().into(),
    ])))
}

struct Search(WebWorld);

#[async_trait::async_trait(?Send)]
impl IToolBase for Search {
    tool_declaration!(
        "web_search",
        "Search the web via DuckDuckGo and return top 5 result snippets.",
        r#"{"type":"object","properties":{"query":{"type":"string","description":"The search query"}},"required":["query"]}"#
    );

    async fn execute(
        &self,
        input: Object,
        _context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let query = string_input(&input, "query");
        let query = JsString::from_units(trim_units(query.units()).to_vec());
        if query.is_empty() {
            return Ok(fail("Error: query parameter is required."));
        }

        let encoded = encode_uri_component(&query).map_err(|_| {
            let mut error = AppError::new("URI malformed");
            error.name = "URIError".to_owned();
            error
        })?;
        let url = format!("https://html.duckduckgo.com/html/?q={encoded}");

        // Cleared only once the page is read: a server may answer and then stall.
        let (signal, timer) = timeout();
        let result = search(self.0.fetch.clone(), url, signal, query)
            .await
            .unwrap_or_else(|error| {
                fetch_failed(
                    &error.message,
                    "Error: Search request timed out after 10 seconds.",
                )
            });
        timer.clear();
        Ok(result)
    }
}

impl ITool for FetchUrl {}
impl ITool for Search {}

pub fn tools(world: &WebWorld) -> Vec<Rc<dyn ITool>> {
    vec![
        Rc::new(FetchUrl(world.clone())),
        Rc::new(Search(world.clone())),
    ]
}
