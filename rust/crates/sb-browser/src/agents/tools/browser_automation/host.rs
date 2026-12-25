//! What the tool takes from Playwright: the structural `Policy*` interfaces of the original, and
//! the parts of `Browser`, `BrowserContext`, `Page` and `Download` it calls.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_rt::{Task, set_immediate, start};

use super::js_value::JsValue;

/// A promise of a Playwright call.
pub type Reply<T> = Task<Result<T, AppError>>;

/// An `fs/promises` call: the work happens at the call, and the answer comes a turn later.
pub(super) async fn io<T>(done: T) -> T {
    set_immediate().await;
    done
}

/// `await promise.catch(() => undefined)`.
pub(super) async fn caught<T: Clone + 'static, E: Clone + 'static>(promise: Task<Result<T, E>>) {
    start(async move {
        let _ = promise.await;
    })
    .await;
}

/// `Record<string, string>` of request headers, in order.
pub type Headers = Vec<(String, String)>;

/// `record[name] = value`; `__proto__` makes no property.
pub(crate) fn set_header(record: &mut Object, name: &str, value: &str) {
    if name != "__proto__" {
        record.insert(name, value);
    }
}

/// `Object.entries(record)`.
pub(crate) fn header_entries(record: &Object) -> Headers {
    let text = |value: &Value| value.as_str().map(|s| s.to_string_lossy());
    record
        .iter()
        .filter_map(|(name, value)| Some((name.to_string_lossy(), text(value)?)))
        .collect()
}

pub trait PolicyRequest {
    fn url(&self) -> String;
    fn is_navigation_request(&self) -> bool;
    fn resource_type(&self) -> String;
    fn method(&self) -> String;
    /// The headers as sent on the wire, cookies included.
    fn all_headers(&self) -> Reply<Headers>;
    fn post_data_buffer(&self) -> Option<Rc<[u8]>>;
    fn redirected_from(&self) -> Option<Rc<dyn PolicyRequest>>;
}

/// The argument of `route.fulfill`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fulfillment {
    pub status: f64,
    pub headers: Headers,
    pub body: Option<Rc<[u8]>>,
    /// The body is read from this file instead.
    pub path: Option<String>,
    pub content_type: Option<String>,
}

pub trait PolicyRoute {
    fn request(&self) -> Rc<dyn PolicyRequest>;
    fn continue_(&self) -> Reply<()>;
    fn abort(&self, error_code: &str) -> Reply<()>;
    fn fulfill(&self, response: Fulfillment) -> Reply<()>;
}

pub trait PolicyResponse {
    fn url(&self) -> String;
    fn request(&self) -> Rc<dyn PolicyRequest>;
}

pub trait PolicyWebSocketRoute {
    fn url(&self) -> String;
    fn close(&self, code: f64, reason: &str) -> Reply<()>;
}

/// A cookie as `BrowserContext.addCookies` accepts it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PolicyCookie {
    pub name: String,
    pub value: String,
    pub url: Option<String>,
    pub domain: Option<String>,
    pub path: Option<String>,
    pub expires: Option<f64>,
    pub http_only: Option<bool>,
    pub secure: Option<bool>,
    pub same_site: Option<String>,
}

/// A cookie as `BrowserContext.cookies()` reports it. A leading dot on `domain` marks a domain
/// cookie, its absence a host-only one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PolicyJarCookie {
    pub name: String,
    pub value: String,
    pub domain: Option<String>,
    pub path: Option<String>,
    pub expires: Option<f64>,
    pub http_only: Option<bool>,
    pub secure: Option<bool>,
    pub same_site: Option<String>,
}

/// The handler of `context.route`; the promise it returns.
pub type RouteHandler = Rc<dyn Fn(Rc<dyn PolicyRoute>) -> Reply<()>>;
pub type WebSocketHandler = Rc<dyn Fn(Rc<dyn PolicyWebSocketRoute>) -> Reply<()>>;
pub type ResponseListener = Rc<dyn Fn(Rc<dyn PolicyResponse>)>;
pub type PageListener = Rc<dyn Fn(Rc<dyn PolicyPage>)>;
/// A `framenavigated` listener, given `frame.url()`.
pub type FrameListener = Rc<dyn Fn(String)>;

pub trait PolicyContext {
    fn route(&self, pattern: &str, handler: RouteHandler) -> Reply<()>;
    fn cookies(&self, url: &str) -> Reply<Vec<PolicyJarCookie>>;
    fn add_cookies(&self, cookies: Vec<PolicyCookie>) -> Reply<()>;
    fn route_web_socket(&self, pattern: &str, handler: WebSocketHandler) -> Reply<()>;
    fn on_response(&self, listener: ResponseListener);
    fn on_page(&self, listener: PageListener);
}

pub trait PolicyPage {
    fn on_frame_navigated(&self, listener: FrameListener);
}

/// The functions the tool evaluates in the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Script {
    ScrollBy,
    InnerText,
    /// The argument is `{ source, asExpression }`.
    UserScript,
    /// The argument is the URL.
    ClickDownloadAnchor,
}

impl Script {
    /// The function as the compiled original sends it.
    pub fn source(self) -> &'static str {
        match self {
            Script::ScrollBy => "({ x, y }) => window.scrollBy(x, y)",
            Script::InnerText => "() => document.body.innerText",
            Script::UserScript => USER_SCRIPT,
            Script::ClickDownloadAnchor => {
                r#"(downloadUrl) => {
                    const a = document.createElement("a");
                    a.href = downloadUrl;
                    a.download = "";
                    document.body.appendChild(a);
                    a.click();
                    document.body.removeChild(a);
                }"#
            }
        }
    }
}

const USER_SCRIPT: &str = r#"({ source, asExpression }) => {
                    const target = document.head ?? document.documentElement;
                    if (!target) {
                        throw new Error("Document is not ready for script execution");
                    }
                    const stradaWindow = window;
                    delete stradaWindow.__stradaEvalResult;
                    delete stradaWindow.__stradaEvalError;
                    const wrappedSource = asExpression
                        ? `window.__stradaEvalResult = (() => (${source}))();`
                        : `window.__stradaEvalResult = (() => {\n${source}\n})();`;
                    const script = document.createElement("script");
                    script.textContent = `
            try {
              ${wrappedSource}
            } catch (error) {
              window.__stradaEvalError = error instanceof Error ? error.message : String(error);
            }
          `;
                    target.appendChild(script);
                    script.remove();
                    if (stradaWindow.__stradaEvalError) {
                        throw new Error(stradaWindow.__stradaEvalError);
                    }
                    return stradaWindow.__stradaEvalResult;
                }"#;

/// `browser.newContext(options)`.
#[derive(Clone, Debug, PartialEq)]
pub struct ContextOptions {
    pub viewport: Value,
    pub user_agent: String,
    pub service_workers: &'static str,
}

/// `chromium`.
pub trait BrowserType {
    fn launch(&self, headless: bool) -> Reply<Rc<dyn Browser>>;
}

pub trait Browser {
    fn new_context(&self, options: ContextOptions) -> Reply<Rc<dyn BrowserContext>>;
    fn close(&self) -> Reply<()>;
}

pub trait BrowserContext: PolicyContext {
    fn new_page(&self) -> Reply<Rc<dyn Page>>;
    fn close(&self) -> Reply<()>;
}

/// A page. Arguments that come from the tool's input stay the values they were given, so that
/// Playwright is the one to refuse a wrong one.
pub trait Page: PolicyPage {
    fn set_extra_http_headers(&self, headers: Headers) -> Reply<()>;
    /// `goto(url, { waitUntil, timeout })`.
    fn goto(&self, url: &Value, wait_until: &str, timeout: &Value) -> Reply<()>;
    fn url(&self) -> String;
    fn title(&self) -> Reply<JsString>;
    fn wait_for_load_state(&self, state: &str, timeout: &Value) -> Reply<()>;
    fn click(&self, selector: &Value) -> Reply<()>;
    fn type_text(&self, selector: &Value, text: &Value) -> Reply<()>;
    fn fill(&self, selector: &Value, value: &Value) -> Reply<()>;
    fn select_option(&self, selector: &Value, option: &Value) -> Reply<()>;
    fn evaluate(&self, script: Script, arg: Value) -> Reply<JsValue>;
    /// `screenshot({ fullPage, type: "png" })`.
    fn screenshot(&self, full_page: &Value) -> Reply<Rc<[u8]>>;
    fn content(&self) -> Reply<JsString>;
    /// `waitForSelector(selector, { timeout })`.
    fn wait_for_selector(&self, selector: &Value, timeout: &Value) -> Reply<()>;
    fn wait_for_timeout(&self, timeout: &Value) -> Reply<()>;
    /// `waitForEvent("download")`.
    fn wait_for_download(&self) -> Reply<Rc<dyn Download>>;
    fn close(&self) -> Reply<()>;
}

pub trait Download {
    fn suggested_filename(&self) -> String;
    fn create_read_stream(&self) -> Reply<Rc<dyn ByteStream>>;
}

/// The stream of a download.
pub trait ByteStream {
    /// The next chunk; `None` at the end.
    fn read(&self) -> Reply<Option<Vec<u8>>>;
}
