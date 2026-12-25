//! `Browser`, `BrowserContext`, `Page`, `Request`, `Response` and `Download` of the JS client:
//! each method sends what the client's method of the same name sends, and names its error as
//! that client does.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::{Object, Value};
use sb_js::number::number_to_string;
use sb_rt::{Task, race, set_timeout, start};

use super::connection::{Answer, Connection, Node, TARGET_CLOSED, done, prefixed, reply};
use super::protocol::{
    all_headers, argument, bytes_at, name_values, object, parse_value, text_at, waiter_log,
};
use super::state::{BrowserState, ContextState, Emitter, Event, FrameState, PageState, State};
use super::stream::DownloadStream;
use crate::agents::tools::browser_automation::{
    Browser, BrowserContext, ByteStream, ContextOptions, Download, FrameListener, Headers, JsValue,
    Page, PageListener, PolicyContext, PolicyCookie, PolicyJarCookie, PolicyPage, PolicyRequest,
    PolicyResponse, Reply, ResponseListener, RouteHandler, Script, WebSocketHandler,
};

/// The client's default timeout.
const DEFAULT_TIMEOUT_MS: f64 = 30_000.0;

/// `timeoutSettings.timeout({ timeout })`: the default for what is not a number.
fn timeout_of(timeout: &Value) -> f64 {
    timeout.as_number().unwrap_or(DEFAULT_TIMEOUT_MS)
}

fn failed<T: Clone + 'static>(error: AppError) -> Reply<T> {
    let task = Task::pending();
    task.settle(Err(error));
    task
}

/// The object of a kind an answer names.
fn made(connection: &Connection, answer: &Value, name: &str) -> Result<Rc<Node>, AppError> {
    let guid = answer
        .get(name)
        .and_then(|channel| text_at(channel, "guid"));
    let guid = guid.unwrap_or_default();
    connection.node(&guid).ok_or_else(|| {
        AppError::new(format!(
            "Object with guid {guid} was not bound in the connection"
        ))
    })
}

pub(super) struct BrowserHandle {
    connection: Rc<Connection>,
    node: Rc<Node>,
}

impl BrowserHandle {
    /// The browser an answer of `launch` names.
    pub(super) fn launched(connection: &Rc<Connection>, answer: &Value) -> Result<Self, AppError> {
        Ok(Self {
            connection: connection.clone(),
            node: made(connection, answer, "browser")?,
        })
    }

    fn state(&self) -> Option<&BrowserState> {
        match &self.node.state {
            State::Browser(state) => Some(state),
            _ => None,
        }
    }
}

impl Browser for BrowserHandle {
    fn new_context(&self, options: ContextOptions) -> Reply<Rc<dyn BrowserContext>> {
        let none = matches!(options.viewport, Value::Null);
        let viewport = if none {
            Value::Undefined
        } else {
            options.viewport
        };
        let params = object([
            ("viewport", viewport),
            ("userAgent", options.user_agent.into()),
            ("serviceWorkers", options.service_workers.into()),
            ("noDefaultViewport", none.into()),
            ("acceptDownloads", "accept".into()),
        ]);
        let api = "browser.newContext";
        let answer = self.connection.call(&self.node, api, "newContext", params);
        let connection = self.connection.clone();
        reply(answer, move |answer| {
            let node = made(&connection, &answer, "context")?;
            let context: Rc<dyn BrowserContext> = Rc::new(ContextHandle { connection, node });
            Ok(context)
        })
    }

    fn close(&self) -> Reply<()> {
        let answer = self
            .connection
            .call(&self.node, "browser.close", "close", Object::new());
        let closed = self.state().map(|state| state.closed.clone());
        start(async move {
            match answer.await {
                Ok(_) => {}
                Err(error) if error.target_closed => return Ok(()),
                Err(error) => return Err(error.error),
            }
            if let Some(closed) = closed {
                closed.await;
            }
            Ok(())
        })
    }
}

struct ContextHandle {
    connection: Rc<Connection>,
    node: Rc<Node>,
}

impl ContextHandle {
    fn state(&self) -> Option<&ContextState> {
        match &self.node.state {
            State::Context(state) => Some(state),
            _ => None,
        }
    }

    fn call(&self, api: &'static str, method: &str, params: Object) -> Answer {
        self.connection.call(&self.node, api, method, params)
    }

    /// The patterns of the one handler the context has.
    fn intercept(&self, api: &'static str, method: &str, pattern: &str) -> Reply<()> {
        let patterns: Vec<Value> = vec![object([("glob", pattern.into())]).into()];
        done(self.call(api, method, object([("patterns", patterns.into())])))
    }
}

fn jar_cookie(cookie: &Value) -> PolicyJarCookie {
    let text = |name: &str| text_at(cookie, name);
    let flag = |name: &str| cookie.get(name).and_then(Value::as_bool);
    PolicyJarCookie {
        name: text("name").unwrap_or_default(),
        value: text("value").unwrap_or_default(),
        domain: text("domain"),
        path: text("path"),
        expires: cookie.get("expires").and_then(Value::as_number),
        http_only: flag("httpOnly"),
        secure: flag("secure"),
        same_site: text("sameSite"),
    }
}

fn wire_cookie(cookie: PolicyCookie) -> Value {
    fn or_undefined<T: Into<Value>>(value: Option<T>) -> Value {
        value.map_or(Value::Undefined, Into::into)
    }
    object([
        ("name", cookie.name.into()),
        ("value", cookie.value.into()),
        ("url", or_undefined(cookie.url)),
        ("domain", or_undefined(cookie.domain)),
        ("path", or_undefined(cookie.path)),
        ("expires", or_undefined(cookie.expires)),
        ("httpOnly", or_undefined(cookie.http_only)),
        ("secure", or_undefined(cookie.secure)),
        ("sameSite", or_undefined(cookie.same_site)),
    ])
    .into()
}

impl PolicyContext for ContextHandle {
    fn route(&self, pattern: &str, handler: RouteHandler) -> Reply<()> {
        if let Some(state) = self.state() {
            state.route.replace(Some(handler));
        }
        let method = "setNetworkInterceptionPatterns";
        self.intercept("browserContext.route", method, pattern)
    }

    fn cookies(&self, url: &str) -> Reply<Vec<PolicyJarCookie>> {
        let urls: Vec<Value> = vec![url.into()];
        let params = object([("urls", urls.into())]);
        let answer = self.call("browserContext.cookies", "cookies", params);
        reply(answer, |answer| {
            let cookies = answer.get("cookies").and_then(Value::as_array);
            Ok(cookies.unwrap_or_default().iter().map(jar_cookie).collect())
        })
    }

    fn add_cookies(&self, cookies: Vec<PolicyCookie>) -> Reply<()> {
        let cookies: Vec<Value> = cookies.into_iter().map(wire_cookie).collect();
        let params = object([("cookies", cookies.into())]);
        done(self.call("browserContext.addCookies", "addCookies", params))
    }

    fn route_web_socket(&self, pattern: &str, handler: WebSocketHandler) -> Reply<()> {
        if let Some(state) = self.state() {
            state.web_socket.replace(Some(handler));
        }
        let method = "setWebSocketInterceptionPatterns";
        self.intercept("browserContext.routeWebSocket", method, pattern)
    }

    fn on_response(&self, listener: ResponseListener) {
        let Some(state) = self.state() else { return };
        if state.responses.borrow().is_empty() {
            let params = object([("event", "response".into()), ("enabled", true.into())]);
            self.call("browserContext.on", "updateSubscription", params);
        }
        state.responses.borrow_mut().push(listener);
    }

    fn on_page(&self, listener: PageListener) {
        if let Some(state) = self.state() {
            state.pages.borrow_mut().push(listener);
        }
    }
}

impl BrowserContext for ContextHandle {
    fn new_page(&self) -> Reply<Rc<dyn Page>> {
        let answer = self.call("browserContext.newPage", "newPage", Object::new());
        let connection = self.connection.clone();
        reply(answer, move |answer| {
            let node = made(&connection, &answer, "page")?;
            let page = PageHandle::of(&connection, &node)
                .ok_or_else(|| AppError::new("page: expected channel Page"))?;
            let page: Rc<dyn Page> = Rc::new(page);
            Ok(page)
        })
    }

    fn close(&self) -> Reply<()> {
        let api = "browserContext.close";
        let closed = match self.state() {
            Some(state) if !state.closing.replace(true) => state.closed.clone(),
            _ => return start(async { Ok(()) }),
        };
        let (connection, node) = (self.connection.clone(), self.node.clone());
        start(async move {
            if let Some(requests) = connection.channel(&node.initializer, "requestContext") {
                let disposed = connection.call(&requests, api, "dispose", Object::new());
                match disposed.await {
                    Err(error) if !error.target_closed => return Err(error.error),
                    _ => {}
                }
            }
            connection.call(&node, api, "close", Object::new()).await?;
            closed.await;
            Ok(())
        })
    }
}

/// A `Request`.
#[derive(Clone)]
pub(super) struct RequestHandle {
    connection: Rc<Connection>,
    node: Rc<Node>,
}

impl RequestHandle {
    pub(super) fn new(connection: &Rc<Connection>, node: Rc<Node>) -> Self {
        Self {
            connection: connection.clone(),
            node,
        }
    }

    fn text(&self, name: &str) -> String {
        text_at(&self.node.initializer, name).unwrap_or_default()
    }

    /// `_safePage()`.
    pub(super) fn page(&self) -> Option<Rc<PageState>> {
        let frame = self.connection.channel(&self.node.initializer, "frame")?;
        match &frame.state {
            State::Frame(frame) => frame.page.borrow().upgrade(),
            _ => None,
        }
    }
}

impl PolicyRequest for RequestHandle {
    fn url(&self) -> String {
        self.text("url")
    }

    fn is_navigation_request(&self) -> bool {
        let held = self.node.initializer.get("isNavigationRequest");
        held.and_then(Value::as_bool) == Some(true)
    }

    fn resource_type(&self) -> String {
        self.text("resourceType")
    }

    fn method(&self) -> String {
        self.text("method")
    }

    fn all_headers(&self) -> Reply<Headers> {
        let answer = self.connection.call(
            &self.node,
            "request.allHeaders",
            "rawRequestHeaders",
            Object::new(),
        );
        reply(answer, |answer| {
            let headers = answer.get("headers").and_then(Value::as_array);
            Ok(all_headers(headers.unwrap_or_default()))
        })
    }

    fn post_data_buffer(&self) -> Option<Rc<[u8]>> {
        self.node.initializer.get("postData")?;
        let bytes = bytes_at(&self.node.initializer, "postData").ok()?;
        Some(bytes.into())
    }

    fn redirected_from(&self) -> Option<Rc<dyn PolicyRequest>> {
        let node = self
            .connection
            .channel(&self.node.initializer, "redirectedFrom")?;
        Some(Rc::new(Self::new(&self.connection, node)))
    }
}

pub(super) struct ResponseHandle {
    pub(super) url: String,
    pub(super) request: RequestHandle,
}

impl PolicyResponse for ResponseHandle {
    fn url(&self) -> String {
        self.url.clone()
    }

    fn request(&self) -> Rc<dyn PolicyRequest> {
        Rc::new(self.request.clone())
    }
}

pub(super) struct PageHandle {
    connection: Rc<Connection>,
    node: Rc<Node>,
    page: Rc<PageState>,
    frame: Rc<Node>,
}

impl PageHandle {
    pub(super) fn of(connection: &Rc<Connection>, node: &Rc<Node>) -> Option<Self> {
        let State::Page(page) = &node.state else {
            return None;
        };
        Some(Self {
            connection: connection.clone(),
            node: node.clone(),
            page: page.clone(),
            frame: page.main_frame.node.upgrade()?,
        })
    }

    /// A call on the main frame.
    fn on_frame(&self, api: &'static str, method: &str, params: Object) -> Answer {
        self.connection.call(&self.frame, api, method, params)
    }

    fn timed(&self, api: &'static str, method: &str, params: Object, timeout: &Value) -> Reply<()> {
        let limit = timeout_of(timeout).into();
        let connection = &self.connection;
        done(connection.timed_call(&self.frame, api, method, params, limit))
    }

    /// A call on the main frame with the client's default timeout.
    fn action(&self, api: &'static str, method: &str, params: Object) -> Reply<()> {
        self.timed(api, method, params, &Value::Undefined)
    }

    /// A call whose answer is `{ value }`, a text.
    fn text(&self, api: &'static str, method: &str) -> Reply<sb_js::JsString> {
        reply(self.on_frame(api, method, Object::new()), |answer| {
            let value = answer.get("value").and_then(Value::as_str);
            Ok(value.cloned().unwrap_or_default())
        })
    }
}

impl PolicyPage for PageHandle {
    fn on_frame_navigated(&self, listener: FrameListener) {
        self.page.navigated.borrow_mut().push(listener);
    }
}

/// `convertSelectOptionValues`.
fn select_values(option: &Value) -> Result<Object, AppError> {
    let values: Vec<&Value> = match option {
        Value::Array(items) => items.iter().collect(),
        Value::Null => return Ok(Object::new()),
        one => vec![one],
    };
    if let Some(at) = values.iter().position(|v| matches!(v, Value::Null)) {
        return Err(AppError::new(format!(
            "page.selectOption: options[{at}]: expected object, got null"
        )));
    }
    Ok(match values.first() {
        None => Object::new(),
        Some(Value::String(_)) => {
            let options: Vec<Value> = values
                .iter()
                .map(|v| object([("valueOrLabel", (*v).clone())]).into())
                .collect();
            object([("options", options.into())])
        }
        Some(_) => {
            let options: Vec<Value> = values.into_iter().cloned().collect();
            object([("options", options.into())])
        }
    })
}

/// `Waiter`: one event of an emitter, given up when the page ends or the time is over.
struct Waiter {
    api: &'static str,
    page: Rc<PageState>,
    limit: f64,
    /// What follows `Timeout <limit>ms exceeded`.
    timed_out: &'static str,
    crashed: &'static str,
    log: Vec<String>,
}

impl Waiter {
    fn thrown(&self, message: &str) -> AppError {
        AppError::new(prefixed(self.api, message) + &waiter_log(&self.log))
    }

    /// Waits until `take` finds its event.
    async fn wait<T>(
        mut self,
        emitter: &Emitter,
        mut take: impl FnMut(Event, &mut Vec<String>) -> Option<T>,
    ) -> Result<T, AppError> {
        let timed_out = Task::pending();
        // 0 is no limit.
        let timer = (self.limit != 0.0 && !self.limit.is_nan()).then(|| {
            let timed_out = timed_out.clone();
            set_timeout(self.limit, move || timed_out.settle(Event::TimedOut))
        });
        let page = self.page.clone();
        let ended = page.ended.once();
        let outcome = loop {
            let next = emitter.once();
            let events = vec![next.event.clone(), ended.event.clone(), timed_out.clone()];
            match race(events).await.value {
                Event::PageClosed => break Err(self.thrown(TARGET_CLOSED)),
                Event::PageCrashed => break Err(self.thrown(self.crashed)),
                Event::TimedOut => {
                    let limit = number_to_string(self.limit);
                    let text = format!("Timeout {limit}ms exceeded{}", self.timed_out);
                    let mut error = self.thrown(&text);
                    error.name = "TimeoutError".to_owned();
                    break Err(error);
                }
                event => {
                    if let Some(taken) = take(event, &mut self.log) {
                        break Ok(taken);
                    }
                }
            }
        };
        if let Some(timer) = timer {
            timer.clear();
        }
        outcome
    }
}

impl Page for PageHandle {
    fn set_extra_http_headers(&self, headers: Headers) -> Reply<()> {
        let params = object([("headers", name_values(headers))]);
        let api = "page.setExtraHTTPHeaders";
        done(
            self.connection
                .call(&self.node, api, "setExtraHTTPHeaders", params),
        )
    }

    fn goto(&self, url: &Value, wait_until: &str, timeout: &Value) -> Reply<()> {
        let params = object([("url", url.clone()), ("waitUntil", wait_until.into())]);
        self.timed("page.goto", "goto", params, timeout)
    }

    fn url(&self) -> String {
        self.page.main_frame.url.borrow().clone()
    }

    fn title(&self) -> Reply<sb_js::JsString> {
        self.text("page.title", "title")
    }

    fn wait_for_load_state(&self, state: &str, timeout: &Value) -> Reply<()> {
        let waiter = Waiter {
            api: "page.waitForLoadState",
            page: self.page.clone(),
            limit: timeout_of(timeout),
            timed_out: ".",
            crashed: "Navigation failed because page crashed!",
            log: Vec::new(),
        };
        let (frame, state): (Rc<FrameState>, _) = (self.page.main_frame.clone(), state.to_owned());
        start(async move {
            if frame.load_states.borrow().contains(&state) {
                return Ok(());
            }
            if waiter.page.closed.get() {
                return Err(waiter.thrown(TARGET_CLOSED));
            }
            waiter
                .wait(&frame.loaded, |event, log| match event {
                    Event::LoadState(fired) => {
                        log.push(format!("  \"{fired}\" event fired"));
                        (fired == state).then_some(())
                    }
                    _ => None,
                })
                .await
        })
    }

    fn click(&self, selector: &Value) -> Reply<()> {
        let params = object([("selector", selector.clone())]);
        self.action("page.click", "click", params)
    }

    fn type_text(&self, selector: &Value, text: &Value) -> Reply<()> {
        let params = object([("selector", selector.clone()), ("text", text.clone())]);
        self.action("page.type", "type", params)
    }

    fn fill(&self, selector: &Value, value: &Value) -> Reply<()> {
        let params = object([("selector", selector.clone()), ("value", value.clone())]);
        self.action("page.fill", "fill", params)
    }

    fn select_option(&self, selector: &Value, option: &Value) -> Reply<()> {
        let mut params = match select_values(option) {
            Ok(params) => params,
            Err(error) => return failed(error),
        };
        params.insert("selector", selector.clone());
        self.action("page.selectOption", "selectOption", params)
    }

    fn evaluate(&self, script: Script, arg: Value) -> Reply<JsValue> {
        let params = object([
            ("expression", script.source().into()),
            ("isFunction", true.into()),
            ("arg", argument(&arg)),
        ]);
        let answer = self.on_frame("page.evaluate", "evaluateExpression", params);
        reply(answer, |answer| {
            parse_value(answer.get("value").unwrap_or(&Value::Undefined))
        })
    }

    fn screenshot(&self, full_page: &Value) -> Reply<Rc<[u8]>> {
        let params = object([("type", "png".into()), ("fullPage", full_page.clone())]);
        let answer = self.connection.timed_call(
            &self.node,
            "page.screenshot",
            "screenshot",
            params,
            DEFAULT_TIMEOUT_MS.into(),
        );
        reply(answer, |answer| Ok(bytes_at(&answer, "binary")?.into()))
    }

    fn content(&self) -> Reply<sb_js::JsString> {
        self.text("page.content", "content")
    }

    fn wait_for_selector(&self, selector: &Value, timeout: &Value) -> Reply<()> {
        let params = object([("selector", selector.clone())]);
        self.timed("page.waitForSelector", "waitForSelector", params, timeout)
    }

    fn wait_for_timeout(&self, timeout: &Value) -> Reply<()> {
        let params = object([("waitTimeout", timeout.clone())]);
        done(self.on_frame("page.waitForTimeout", "waitForTimeout", params))
    }

    fn wait_for_download(&self) -> Reply<Rc<dyn Download>> {
        let waiter = Waiter {
            api: "page.waitForEvent",
            page: self.page.clone(),
            limit: DEFAULT_TIMEOUT_MS,
            timed_out: " while waiting for event \"download\"",
            crashed: "Page crashed",
            log: vec!["waiting for event \"download\"".to_owned()],
        };
        let page = self.page.clone();
        start(async move {
            waiter
                .wait(&page.downloads, |event, _| match event {
                    Event::Download(download) => Some(download),
                    _ => None,
                })
                .await
        })
    }

    fn close(&self) -> Reply<()> {
        self.page.close_was_called.set(true);
        let answer = self
            .connection
            .call(&self.node, "page.close", "close", Object::new());
        start(async move {
            match answer.await {
                Err(error) if !error.target_closed => Err(error.error),
                _ => Ok(()),
            }
        })
    }
}

pub(super) struct DownloadHandle {
    pub(super) connection: Rc<Connection>,
    pub(super) artifact: Rc<Node>,
    pub(super) suggested_filename: String,
}

impl Download for DownloadHandle {
    fn suggested_filename(&self) -> String {
        self.suggested_filename.clone()
    }

    fn create_read_stream(&self) -> Reply<Rc<dyn ByteStream>> {
        let connection = self.connection.clone();
        let api = "download.createReadStream";
        let answer = connection.call(&self.artifact, api, "stream", Object::new());
        reply(answer, move |answer| {
            let node = made(&connection, &answer, "stream")?;
            let stream: Rc<dyn ByteStream> = Rc::new(DownloadStream::new(connection, node));
            Ok(stream)
        })
    }
}
