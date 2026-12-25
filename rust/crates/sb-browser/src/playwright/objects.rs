//! The objects of a browser: each method sends what the JS client's method of the same name
//! sends, and names its error as that client does.

use std::cell::RefCell;
use std::io::Read;
use std::rc::{Rc, Weak};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use playwright_rs::protocol::{
    BrowserContext as LibContext, BrowserContextOptions, Download as LibDownload, Request, Route,
    Viewport, WaitUntil, WebSocketRoute,
};
use playwright_rs::server::channel_owner::ChannelOwner;
use playwright_rs::server::connection::ConnectionExt;
use sb_contracts::AppError;
use sb_js::json::Value;
use sb_rt::{Task, set_timeout, start};
use serde_json::{Value as Json, json};
use tokio::sync::{mpsc, oneshot};

use super::protocol::{all_headers, api_error, argument, invalid, parse_value, to_wire};
use crate::agents::tools::browser_automation::{
    Browser, BrowserContext, ByteStream, ContextOptions, Download, FrameListener, Fulfillment,
    Headers, JsValue, Page, PageListener, PolicyContext, PolicyCookie, PolicyJarCookie, PolicyPage,
    PolicyRequest, PolicyResponse, PolicyRoute, PolicyWebSocketRoute, Reply, ResponseListener,
    RouteHandler, Script, WebSocketHandler,
};

/// The client's default timeout.
const DEFAULT_TIMEOUT_MS: f64 = 30_000.0;

/// `channel.<method>(params)`.
async fn send<T: ChannelOwner>(
    owner: &T,
    api: &str,
    method: &str,
    params: Json,
) -> Result<Json, AppError> {
    owner
        .channel()
        .send::<_, Json>(method, params)
        .await
        .map_err(|e| api_error(api, e))
}

/// A call as a promise.
fn call<T: Clone + 'static>(work: impl Future<Output = Result<T, AppError>> + 'static) -> Reply<T> {
    start(work)
}

fn done<T: Clone + 'static>(outcome: Result<T, AppError>) -> Reply<T> {
    let task = Task::pending();
    task.settle(outcome);
    task
}

/// The `timeout` of a call: the client takes its default for what is not a number, and the
/// validator refuses a number that JSON cannot hold.
fn timeout_of(api: &str, timeout: &Value) -> Result<Json, AppError> {
    match timeout {
        Value::Number(n) if n.is_finite() => Ok(json!(n)),
        Value::Number(_) => Err(invalid(api, "timeout", "float", &Value::Null)),
        _ => Ok(json!(DEFAULT_TIMEOUT_MS)),
    }
}

pub(super) struct BrowserHandle<K> {
    browser: playwright_rs::protocol::Browser,
    /// Keeps the driver running while the browser is used.
    _driver: Rc<K>,
}

impl<K> BrowserHandle<K> {
    pub(super) fn new(browser: playwright_rs::protocol::Browser, driver: Rc<K>) -> Self {
        Self {
            browser,
            _driver: driver,
        }
    }
}

/// The viewport of `newContext`, checked as the validator checks it.
fn viewport_of(value: &Value) -> Result<Viewport, AppError> {
    let api = "browser.newContext";
    let Value::Object(object) = value else {
        return Err(invalid(api, "viewport", "object", value));
    };
    let side = |name: &str| {
        let value = object.get(name).cloned().unwrap_or(Value::Undefined);
        match value {
            Value::Number(n) if n.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(&n) => {
                Ok(n as u32)
            }
            other => Err(invalid(api, &format!("viewport.{name}"), "integer", &other)),
        }
    };
    Ok(Viewport {
        width: side("width")?,
        height: side("height")?,
    })
}

impl<K: 'static> Browser for BrowserHandle<K> {
    fn new_context(&self, options: ContextOptions) -> Reply<Rc<dyn BrowserContext>> {
        let browser = self.browser.clone();
        call(async move {
            let viewport = viewport_of(&options.viewport)?;
            let context = browser
                .new_context_with_options(
                    BrowserContextOptions::builder()
                        .viewport(viewport)
                        .user_agent(options.user_agent)
                        .service_workers(options.service_workers.to_owned())
                        .accept_downloads(true)
                        .build(),
                )
                .await
                .map_err(|e| api_error("browser.newContext", e))?;
            let handle: Rc<dyn BrowserContext> = ContextHandle::open(context).await?;
            Ok(handle)
        })
    }

    fn close(&self) -> Reply<()> {
        let browser = self.browser.clone();
        call(async move {
            browser
                .close()
                .await
                .map_err(|e| api_error("browser.close", e))
        })
    }
}

/// What the library's callbacks hand to the runtime's thread.
enum Event {
    Route(Box<Route>, oneshot::Sender<()>),
    WebSocket(Box<WebSocketRoute>, oneshot::Sender<()>),
    Response(Box<Request>, String),
    Page(Box<playwright_rs::protocol::Page>),
}

#[derive(Default)]
struct Listeners {
    route: RefCell<Option<RouteHandler>>,
    web_socket: RefCell<Option<WebSocketHandler>>,
    responses: RefCell<Vec<ResponseListener>>,
    pages: RefCell<Vec<PageListener>>,
}

struct ContextHandle {
    context: LibContext,
    events: mpsc::UnboundedSender<Event>,
    listeners: Rc<Listeners>,
}

impl ContextHandle {
    async fn open(context: LibContext) -> Result<Rc<Self>, AppError> {
        let failed = |e| api_error("browser.newContext", e);
        let (events, mut incoming) = mpsc::unbounded_channel();
        let listeners = Rc::new(Listeners::default());

        let sender = events.clone();
        context
            .on_response(move |response| {
                let sender = sender.clone();
                async move {
                    let url = response.url().to_owned();
                    let guid = response.initializer()["request"]["guid"]
                        .as_str()
                        .map(str::to_owned);
                    if let Some(guid) = guid {
                        let request = response.connection().get_typed::<Request>(&guid).await?;
                        let _ = sender.send(Event::Response(Box::new(request), url));
                    }
                    Ok(())
                }
            })
            .await
            .map_err(failed)?;
        let sender = events.clone();
        context
            .on_page(move |page| {
                let _ = sender.send(Event::Page(Box::new(page)));
                async { Ok(()) }
            })
            .await
            .map_err(failed)?;

        let held: Weak<Listeners> = Rc::downgrade(&listeners);
        start(async move {
            while let Some(event) = incoming.recv().await {
                let Some(listeners) = held.upgrade() else {
                    return;
                };
                dispatch(&listeners, event).await;
            }
        });
        Ok(Rc::new(Self {
            context,
            events,
            listeners,
        }))
    }
}

/// Calls the listeners of one event. A handler runs on by itself; the library's callback is
/// answered when it is done.
async fn dispatch(listeners: &Listeners, event: Event) {
    match event {
        Event::Route(route, ack) => {
            let handler = listeners.route.borrow().clone();
            if let Some(handler) = handler {
                let handled = handler(Rc::new(RouteHandle { route: *route }));
                start(async move {
                    let _ = handled.await;
                    let _ = ack.send(());
                });
            }
        }
        Event::WebSocket(web_socket, ack) => {
            let handler = listeners.web_socket.borrow().clone();
            if let Some(handler) = handler {
                let handled = handler(Rc::new(WebSocketHandle {
                    web_socket: *web_socket,
                }));
                start(async move {
                    let _ = handled.await;
                    let _ = ack.send(());
                });
            }
        }
        Event::Response(request, url) => {
            let response: Rc<dyn PolicyResponse> = Rc::new(ResponseHandle {
                request: *request,
                url,
            });
            let held = listeners.responses.borrow().clone();
            for listener in held {
                listener(response.clone());
            }
        }
        Event::Page(page) => {
            let held = listeners.pages.borrow().clone();
            if held.is_empty() {
                return;
            }
            if let Ok(page) = PageHandle::open(*page).await {
                let page: Rc<dyn PolicyPage> = page;
                for listener in held {
                    listener(page.clone());
                }
            }
        }
    }
}

struct ResponseHandle {
    request: Request,
    url: String,
}

impl PolicyResponse for ResponseHandle {
    fn url(&self) -> String {
        self.url.clone()
    }

    fn request(&self) -> Rc<dyn PolicyRequest> {
        Rc::new(RequestHandle {
            request: self.request.clone(),
        })
    }
}

struct RequestHandle {
    request: Request,
}

impl PolicyRequest for RequestHandle {
    fn url(&self) -> String {
        self.request.url().to_owned()
    }

    fn is_navigation_request(&self) -> bool {
        self.request.is_navigation_request()
    }

    fn resource_type(&self) -> String {
        self.request.resource_type().to_owned()
    }

    fn method(&self) -> String {
        self.request.method().to_owned()
    }

    fn all_headers(&self) -> Reply<Headers> {
        let request = self.request.clone();
        call(async move {
            let answer = send(
                &request,
                "request.allHeaders",
                "rawRequestHeaders",
                json!({}),
            )
            .await?;
            let headers = answer.get("headers").and_then(Json::as_array);
            Ok(headers.map(|h| all_headers(h)).unwrap_or_default())
        })
    }

    fn post_data_buffer(&self) -> Option<Rc<[u8]>> {
        self.request.post_data_buffer().map(Rc::from)
    }

    fn redirected_from(&self) -> Option<Rc<dyn PolicyRequest>> {
        let request = self.request.redirected_from()?;
        Some(Rc::new(RequestHandle { request }))
    }
}

struct RouteHandle {
    route: Route,
}

impl RouteHandle {
    fn command(&self, api: &'static str, method: &'static str, params: Json) -> Reply<()> {
        let route = self.route.clone();
        call(async move { send(&route, api, method, params).await.map(|_| ()) })
    }
}

/// `mime.getType(path)` of a spool file, which is always `body.bin`.
const SPOOL_CONTENT_TYPE: &str = "application/octet-stream";

/// The parameters `route.fulfill` sends.
fn fulfill_params(response: &Fulfillment) -> Result<Json, AppError> {
    let body: Vec<u8> = match &response.path {
        Some(path) => std::fs::read(path).map_err(|e| {
            AppError::new(
                sb_rt::common::rename::FsError::new(&e, &format!("open '{path}'")).message,
            )
        })?,
        None => response.body.as_deref().unwrap_or_default().to_vec(),
    };
    let mut headers: Vec<(String, String)> = Vec::new();
    let mut set = |name: String, value: String| match headers.iter_mut().find(|(n, _)| *n == name) {
        Some(entry) => entry.1 = value,
        None => headers.push((name, value)),
    };
    for (name, value) in &response.headers {
        set(sb_js::to_lower_case(name), value.clone());
    }
    match &response.content_type {
        Some(content_type) if !content_type.is_empty() => {
            set("content-type".to_owned(), content_type.clone());
        }
        _ if response.path.is_some() => {
            set("content-type".to_owned(), SPOOL_CONTENT_TYPE.to_owned());
        }
        _ => {}
    }
    if !body.is_empty() && !headers.iter().any(|(n, _)| n == "content-length") {
        headers.push(("content-length".to_owned(), body.len().to_string()));
    }
    let headers: Vec<Json> = headers
        .into_iter()
        .map(|(name, value)| json!({ "name": name, "value": value }))
        .collect();
    let status = if response.status == 0.0 {
        200.0
    } else {
        response.status
    };
    Ok(json!({
        "status": status as i64,
        "headers": headers,
        "body": STANDARD.encode(body),
        "isBase64": true,
    }))
}

impl PolicyRoute for RouteHandle {
    fn request(&self) -> Rc<dyn PolicyRequest> {
        Rc::new(RequestHandle {
            request: self.route.request(),
        })
    }

    fn continue_(&self) -> Reply<()> {
        self.command("route.continue", "continue", json!({ "isFallback": false }))
    }

    fn abort(&self, error_code: &str) -> Reply<()> {
        self.command("route.abort", "abort", json!({ "errorCode": error_code }))
    }

    fn fulfill(&self, response: Fulfillment) -> Reply<()> {
        match fulfill_params(&response) {
            Ok(params) => self.command("route.fulfill", "fulfill", params),
            Err(error) => done(Err(error)),
        }
    }
}

struct WebSocketHandle {
    web_socket: WebSocketRoute,
}

impl PolicyWebSocketRoute for WebSocketHandle {
    fn url(&self) -> String {
        self.web_socket.url().to_owned()
    }

    fn close(&self, code: f64, reason: &str) -> Reply<()> {
        let web_socket = self.web_socket.clone();
        let params = json!({ "code": code as i64, "reason": reason, "wasClean": true });
        call(async move {
            send(&web_socket, "webSocketRoute.close", "closePage", params)
                .await
                .map(|_| ())
        })
    }
}

fn jar_cookie(cookie: &Json) -> PolicyJarCookie {
    let text = |name: &str| cookie.get(name).and_then(Json::as_str).map(str::to_owned);
    PolicyJarCookie {
        name: text("name").unwrap_or_default(),
        value: text("value").unwrap_or_default(),
        domain: text("domain"),
        path: text("path"),
        expires: cookie.get("expires").and_then(Json::as_f64),
        http_only: cookie.get("httpOnly").and_then(Json::as_bool),
        secure: cookie.get("secure").and_then(Json::as_bool),
        same_site: text("sameSite"),
    }
}

fn wire_cookie(cookie: &PolicyCookie) -> Json {
    let mut out = serde_json::Map::new();
    out.insert("name".to_owned(), json!(cookie.name));
    out.insert("value".to_owned(), json!(cookie.value));
    let texts = [
        ("url", &cookie.url),
        ("domain", &cookie.domain),
        ("path", &cookie.path),
        ("sameSite", &cookie.same_site),
    ];
    for (name, value) in texts {
        if let Some(value) = value {
            out.insert(name.to_owned(), json!(value));
        }
    }
    if let Some(expires) = cookie.expires {
        out.insert("expires".to_owned(), json!(expires));
    }
    if let Some(http_only) = cookie.http_only {
        out.insert("httpOnly".to_owned(), json!(http_only));
    }
    if let Some(secure) = cookie.secure {
        out.insert("secure".to_owned(), json!(secure));
    }
    Json::Object(out)
}

impl PolicyContext for ContextHandle {
    fn route(&self, pattern: &str, handler: RouteHandler) -> Reply<()> {
        *self.listeners.route.borrow_mut() = Some(handler);
        let context = self.context.clone();
        let events = self.events.clone();
        let pattern = pattern.to_owned();
        call(async move {
            context
                .route(&pattern, move |route| {
                    let (ack, answered) = oneshot::channel();
                    let sent = events.send(Event::Route(Box::new(route), ack));
                    async move {
                        if sent.is_ok() {
                            let _ = answered.await;
                        }
                        Ok(())
                    }
                })
                .await
                .map_err(|e| api_error("browserContext.route", e))
        })
    }

    fn cookies(&self, url: &str) -> Reply<Vec<PolicyJarCookie>> {
        let context = self.context.clone();
        let params = json!({ "urls": [url] });
        call(async move {
            let answer = send(&context, "browserContext.cookies", "cookies", params).await?;
            let cookies = answer.get("cookies").and_then(Json::as_array);
            Ok(cookies.map_or_else(Vec::new, |c| c.iter().map(jar_cookie).collect()))
        })
    }

    fn add_cookies(&self, cookies: Vec<PolicyCookie>) -> Reply<()> {
        let context = self.context.clone();
        let cookies: Vec<Json> = cookies.iter().map(wire_cookie).collect();
        call(async move {
            let params = json!({ "cookies": cookies });
            send(&context, "browserContext.addCookies", "addCookies", params)
                .await
                .map(|_| ())
        })
    }

    fn route_web_socket(&self, pattern: &str, handler: WebSocketHandler) -> Reply<()> {
        *self.listeners.web_socket.borrow_mut() = Some(handler);
        let context = self.context.clone();
        let events = self.events.clone();
        let pattern = pattern.to_owned();
        call(async move {
            context
                .route_web_socket(&pattern, move |web_socket| {
                    let (ack, answered) = oneshot::channel();
                    let sent = events.send(Event::WebSocket(Box::new(web_socket), ack));
                    async move {
                        if sent.is_ok() {
                            let _ = answered.await;
                        }
                        Ok(())
                    }
                })
                .await
                .map_err(|e| api_error("browserContext.routeWebSocket", e))
        })
    }

    fn on_response(&self, listener: ResponseListener) {
        self.listeners.responses.borrow_mut().push(listener);
    }

    fn on_page(&self, listener: PageListener) {
        self.listeners.pages.borrow_mut().push(listener);
    }
}

impl BrowserContext for ContextHandle {
    fn new_page(&self) -> Reply<Rc<dyn Page>> {
        let context = self.context.clone();
        call(async move {
            let page = context
                .new_page()
                .await
                .map_err(|e| api_error("browserContext.newPage", e))?;
            let page: Rc<dyn Page> = PageHandle::open(page).await?;
            Ok(page)
        })
    }

    fn close(&self) -> Reply<()> {
        let context = self.context.clone();
        call(async move {
            context
                .close()
                .await
                .map_err(|e| api_error("browserContext.close", e))
        })
    }
}

struct PageHandle {
    page: playwright_rs::protocol::Page,
    frame: playwright_rs::protocol::Frame,
    frame_listeners: Rc<RefCell<Vec<FrameListener>>>,
    downloads: Rc<RefCell<mpsc::UnboundedReceiver<LibDownload>>>,
}

impl PageHandle {
    async fn open(page: playwright_rs::protocol::Page) -> Result<Rc<Self>, AppError> {
        let failed = |e| api_error("browserContext.newPage", e);
        let frame = page.main_frame().await.map_err(failed)?;
        let (navigated, mut incoming) = mpsc::unbounded_channel::<String>();
        page.on_framenavigated(move |frame| {
            let _ = navigated.send(frame.url());
            async { Ok(()) }
        })
        .await
        .map_err(failed)?;
        let (downloaded, downloads) = mpsc::unbounded_channel();
        page.on_download(move |download| {
            let _ = downloaded.send(download);
            async { Ok(()) }
        })
        .await
        .map_err(failed)?;
        let frame_listeners: Rc<RefCell<Vec<FrameListener>>> = Rc::default();
        let held = Rc::downgrade(&frame_listeners);
        start(async move {
            while let Some(url) = incoming.recv().await {
                let Some(listeners) = held.upgrade() else {
                    return;
                };
                let listeners = listeners.borrow().clone();
                for listener in listeners {
                    listener(url.clone());
                }
            }
        });
        Ok(Rc::new(Self {
            page,
            frame,
            frame_listeners,
            downloads: Rc::new(RefCell::new(downloads)),
        }))
    }

    /// A call on the main frame.
    fn on_frame(&self, api: &'static str, method: &'static str, params: Json) -> Reply<Json> {
        let frame = self.frame.clone();
        call(async move { send(&frame, api, method, params).await })
    }

    /// A call on the main frame with the client's default timeout.
    fn action(&self, api: &'static str, method: &'static str, mut params: Json) -> Reply<()> {
        if let Json::Object(object) = &mut params {
            object.insert("timeout".to_owned(), json!(DEFAULT_TIMEOUT_MS));
        }
        let answer = self.on_frame(api, method, params);
        call(async move { answer.await.map(|_| ()) })
    }

    fn timed(
        &self,
        api: &'static str,
        method: &'static str,
        mut params: Json,
        timeout: &Value,
    ) -> Reply<()> {
        let timeout = match timeout_of(api, timeout) {
            Ok(timeout) => timeout,
            Err(error) => return done(Err(error)),
        };
        if let Json::Object(object) = &mut params {
            object.insert("timeout".to_owned(), timeout);
        }
        let answer = self.on_frame(api, method, params);
        call(async move { answer.await.map(|_| ()) })
    }
}

impl PolicyPage for PageHandle {
    fn on_frame_navigated(&self, listener: FrameListener) {
        self.frame_listeners.borrow_mut().push(listener);
    }
}

/// `convertSelectOptionValues`.
fn select_values(option: &Value) -> Result<Json, AppError> {
    let values: Vec<&Value> = match option {
        Value::Array(items) => items.iter().collect(),
        Value::Null => return Ok(json!({})),
        one => vec![one],
    };
    if let Some(at) = values.iter().position(|v| matches!(v, Value::Null)) {
        return Err(AppError::new(format!(
            "page.selectOption: options[{at}]: expected object, got null"
        )));
    }
    Ok(match values.first() {
        None => json!({}),
        Some(Value::String(_)) => {
            let options: Vec<Json> = values
                .iter()
                .map(|v| json!({ "valueOrLabel": to_wire(v) }))
                .collect();
            json!({ "options": options })
        }
        Some(_) => {
            let options: Vec<Json> = values.iter().map(|v| to_wire(v)).collect();
            json!({ "options": options })
        }
    })
}

impl Page for PageHandle {
    fn set_extra_http_headers(&self, headers: Headers) -> Reply<()> {
        let page = self.page.clone();
        let headers: Vec<Json> = headers
            .into_iter()
            .map(|(name, value)| json!({ "name": name, "value": value }))
            .collect();
        call(async move {
            let params = json!({ "headers": headers });
            send(
                &page,
                "page.setExtraHTTPHeaders",
                "setExtraHTTPHeaders",
                params,
            )
            .await
            .map(|_| ())
        })
    }

    fn goto(&self, url: &Value, wait_until: &str, timeout: &Value) -> Reply<()> {
        let params = json!({ "url": to_wire(url), "waitUntil": wait_until });
        self.timed("page.goto", "goto", params, timeout)
    }

    fn url(&self) -> String {
        self.frame.url()
    }

    fn title(&self) -> Reply<sb_js::JsString> {
        let answer = self.on_frame("page.title", "title", json!({}));
        call(async move {
            let value = answer.await?;
            let title = value
                .get("value")
                .and_then(Json::as_str)
                .unwrap_or_default();
            Ok(title.into())
        })
    }

    fn wait_for_load_state(&self, state: &str, timeout: &Value) -> Reply<()> {
        let frame = self.frame.clone();
        let state = match state {
            "networkidle" => WaitUntil::NetworkIdle,
            "domcontentloaded" => WaitUntil::DomContentLoaded,
            _ => WaitUntil::Load,
        };
        let limit = match timeout {
            Value::Number(n) => *n,
            _ => DEFAULT_TIMEOUT_MS,
        };
        let outcome: Reply<()> = Task::pending();
        // A timeout of 0 is none.
        let timer = (limit > 0.0).then(|| {
            let outcome = outcome.clone();
            set_timeout(limit, move || {
                outcome.settle(Err(AppError::new(format!(
                    "page.waitForLoadState: Timeout {limit}ms exceeded."
                ))));
            })
        });
        let settle = outcome.clone();
        start(async move {
            let waited = frame
                .wait_for_load_state(Some(state))
                .await
                .map_err(|e| api_error("page.waitForLoadState", e));
            if let Some(timer) = timer {
                timer.clear();
            }
            settle.settle(waited);
        });
        outcome
    }

    fn click(&self, selector: &Value) -> Reply<()> {
        self.action(
            "page.click",
            "click",
            json!({ "selector": to_wire(selector) }),
        )
    }

    fn type_text(&self, selector: &Value, text: &Value) -> Reply<()> {
        let params = json!({ "selector": to_wire(selector), "text": to_wire(text) });
        self.action("page.type", "type", params)
    }

    fn fill(&self, selector: &Value, value: &Value) -> Reply<()> {
        let params = json!({ "selector": to_wire(selector), "value": to_wire(value) });
        self.action("page.fill", "fill", params)
    }

    fn select_option(&self, selector: &Value, option: &Value) -> Reply<()> {
        let mut params = match select_values(option) {
            Ok(params) => params,
            Err(error) => return done(Err(error)),
        };
        if let Json::Object(object) = &mut params {
            object.insert("selector".to_owned(), to_wire(selector));
        }
        self.action("page.selectOption", "selectOption", params)
    }

    fn evaluate(&self, script: Script, arg: Value) -> Reply<JsValue> {
        let params = json!({
            "expression": script.source(),
            "isFunction": true,
            "arg": argument(&arg),
        });
        let answer = self.on_frame("page.evaluate", "evaluateExpression", params);
        call(async move {
            let answer = answer.await?;
            parse_value(answer.get("value").unwrap_or(&Json::Null))
        })
    }

    fn screenshot(&self, full_page: &Value) -> Reply<Rc<[u8]>> {
        let page = self.page.clone();
        let params = json!({
            "type": "png",
            "fullPage": to_wire(full_page),
            "timeout": DEFAULT_TIMEOUT_MS,
        });
        call(async move {
            let answer = send(&page, "page.screenshot", "screenshot", params).await?;
            let binary = answer
                .get("binary")
                .and_then(Json::as_str)
                .unwrap_or_default();
            let bytes = STANDARD
                .decode(binary)
                .map_err(|e| AppError::new(e.to_string()))?;
            Ok(Rc::from(bytes))
        })
    }

    fn content(&self) -> Reply<sb_js::JsString> {
        let answer = self.on_frame("page.content", "content", json!({}));
        call(async move {
            let value = answer.await?;
            let content = value
                .get("value")
                .and_then(Json::as_str)
                .unwrap_or_default();
            Ok(content.into())
        })
    }

    fn wait_for_selector(&self, selector: &Value, timeout: &Value) -> Reply<()> {
        let params = json!({ "selector": to_wire(selector) });
        self.timed("page.waitForSelector", "waitForSelector", params, timeout)
    }

    fn wait_for_timeout(&self, timeout: &Value) -> Reply<()> {
        let params = json!({ "waitTimeout": to_wire(timeout) });
        let answer = self.on_frame("page.waitForTimeout", "waitForTimeout", params);
        call(async move { answer.await.map(|_| ()) })
    }

    fn wait_for_download(&self) -> Reply<Rc<dyn Download>> {
        let downloads = self.downloads.clone();
        let outcome: Reply<Rc<dyn Download>> = Task::pending();
        let timer = {
            let outcome = outcome.clone();
            set_timeout(DEFAULT_TIMEOUT_MS, move || {
                outcome.settle(Err(AppError::new(
                    "page.waitForEvent: Timeout 30000ms exceeded while waiting for event \"download\"",
                )));
            })
        };
        let settle = outcome.clone();
        start(async move {
            let next = std::future::poll_fn(|cx| downloads.borrow_mut().poll_recv(cx)).await;
            timer.clear();
            if let Some(download) = next {
                let download: Rc<dyn Download> = Rc::new(DownloadHandle { download });
                settle.settle(Ok(download));
            }
        });
        outcome
    }

    fn close(&self) -> Reply<()> {
        let page = self.page.clone();
        call(async move { page.close().await.map_err(|e| api_error("page.close", e)) })
    }
}

struct DownloadHandle {
    download: LibDownload,
}

/// A downloaded file, read in pieces from the directory it was saved to.
struct SavedStream {
    file: RefCell<std::fs::File>,
    directory: std::path::PathBuf,
}

impl Drop for SavedStream {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

impl ByteStream for SavedStream {
    fn read(&self) -> Reply<Option<Vec<u8>>> {
        let mut chunk = vec![0; 64 * 1024];
        done(
            self.file
                .borrow_mut()
                .read(&mut chunk)
                .map(|read| {
                    chunk.truncate(read);
                    (read > 0).then_some(chunk)
                })
                .map_err(|e| AppError::new(e.to_string())),
        )
    }
}

impl Download for DownloadHandle {
    fn suggested_filename(&self) -> String {
        self.download.suggested_filename().to_owned()
    }

    fn create_read_stream(&self) -> Reply<Rc<dyn ByteStream>> {
        let download = self.download.clone();
        call(async move {
            let failed = |e: std::io::Error| AppError::new(e.to_string());
            let mut random = [0u8; 8];
            getrandom::fill(&mut random).map_err(|e| AppError::new(e.to_string()))?;
            let directory = std::env::temp_dir().join(format!(
                "strada-download-{:016x}",
                u64::from_le_bytes(random)
            ));
            std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
                .create(&directory)
                .map_err(failed)?;
            let saved = directory.join("download");
            let outcome = async {
                download
                    .save_as(&saved)
                    .await
                    .map_err(|e| api_error("download.createReadStream", e))?;
                std::fs::File::open(&saved).map_err(failed)
            }
            .await;
            match outcome {
                Ok(file) => {
                    let stream: Rc<dyn ByteStream> = Rc::new(SavedStream {
                        file: RefCell::new(file),
                        directory,
                    });
                    Ok(stream)
                }
                Err(error) => {
                    let _ = std::fs::remove_dir_all(&directory);
                    Err(error)
                }
            }
        })
    }
}
