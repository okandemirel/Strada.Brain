//! The world of `rust/fixtures/sb-browser/W6-BRW/world.ts`: the browser, the network and the
//! resolver a scenario runs in, writing every call made on them to a trace.

// Each test binary that includes this uses a part of it.
#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::{Rc, Weak};

use sb_browser::agents::tools::browser_automation::*;
use sb_contracts::AppError;
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_net::net::{BodyStream, Response, Thrown};
use sb_replay::object;
use sb_rt::{Task, set_immediate, start};
use sb_security::security::browser_security::{
    DispatchAgent, FetchBody, FetchRequest, FetchResponse, LookupOptions, PinnedLookup,
    PinnedTransport, ResolvedAddress, ResponseBody, ResponseHeaders, TargetResolver,
};

pub fn text(value: impl Into<JsString>) -> Value {
    Value::String(value.into())
}

pub fn done<T: Clone + 'static>(value: Result<T, AppError>) -> Reply<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

async fn tick() {
    for _ in 0..50 {
        set_immediate().await;
    }
}

fn entries(value: Option<&Value>) -> Vec<(String, Value)> {
    match value {
        Some(Value::Object(o)) => o
            .iter()
            .map(|(k, v)| (k.to_string_lossy(), v.clone()))
            .collect(),
        _ => Vec::new(),
    }
}

fn items(value: Option<&Value>) -> Vec<Value> {
    match value {
        Some(Value::Array(a)) => a.clone(),
        _ => Vec::new(),
    }
}

fn string(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    }
}

fn number(value: Option<&Value>) -> Option<f64> {
    match value {
        Some(Value::Number(n)) => Some(*n),
        _ => None,
    }
}

pub fn describe(bytes: &[u8]) -> Value {
    let all = JsString::from(String::from_utf8_lossy(bytes).as_ref());
    if all.len() <= 200 {
        return Value::String(all);
    }
    let mut out = JsString::from(format!("{} bytes ", bytes.len()));
    out.push(&all.slice(0, Some(8)));
    out.push_str("..");
    out.push(&all.slice(-8, None));
    Value::String(out)
}

/// The calls of a scenario, in order.
#[derive(Clone, Default)]
pub struct Trace(pub Rc<RefCell<Vec<Value>>>);

impl Trace {
    pub fn note<const N: usize>(&self, name: &str, entry: [Value; N]) {
        let mut all = vec![text(name)];
        all.extend(entry);
        self.0.borrow_mut().push(Value::Array(all));
    }
}

pub struct World {
    pub scenario: Value,
    pub trace: Trace,
    hits: RefCell<HashMap<String, usize>>,
    lookups: RefCell<HashMap<usize, PinnedLookup>>,
    contexts: Cell<u32>,
}

impl World {
    pub fn new(scenario: Value) -> Rc<Self> {
        Rc::new(Self {
            scenario,
            trace: Trace::default(),
            hits: RefCell::default(),
            lookups: RefCell::default(),
            contexts: Cell::new(0),
        })
    }

    fn at(&self, key: &str) -> Option<&Value> {
        self.scenario.get(key)
    }

    fn failure(&self, name: &str) -> Option<String> {
        string(self.at("fail").and_then(|f| f.get(name)))
    }

    fn gate(&self, name: &str) -> Result<(), AppError> {
        match self.failure(name) {
            Some(message) => Err(AppError::new(message)),
            None => Ok(()),
        }
    }

    fn gated<T: Clone + 'static>(&self, name: &str, value: T) -> Reply<T> {
        done(self.gate(name).map(|()| value))
    }

    fn jar(&self) -> Vec<Value> {
        items(self.at("jar"))
    }

    pub fn deps(self: &Rc<Self>) -> BrowserToolDeps {
        let world = self.clone();
        let resolver: TargetResolver = Rc::new(move |hostname: &str| {
            world.trace.note("dns", [text(hostname)]);
            let answers = match world.at("dns").and_then(|d| d.get(hostname)) {
                Some(Value::Null) => None,
                Some(list) => Some(items(Some(list))),
                None => Some(vec![text("93.184.216.34")]),
            };
            done(match answers {
                None => {
                    let mut error = AppError::new(format!("getaddrinfo ENOTFOUND {hostname}"));
                    error.code = Some("ENOTFOUND".to_owned());
                    Err(error)
                }
                Some(list) => Ok(list
                    .iter()
                    .map(|a| {
                        let address = string(Some(a)).unwrap_or_default();
                        let family = if address.contains(':') { 6 } else { 4 };
                        ResolvedAddress { address, family }
                    })
                    .collect()),
            })
        });
        BrowserToolDeps {
            chromium: Rc::new(Chromium(self.clone())),
            transport: Rc::new(Transport(self.clone())),
            resolver: Some(resolver),
        }
    }
}

// ── The network ─────────────────────────────────────────────────────────────

struct Transport(Rc<World>);

struct FakeAgent(Rc<World>);

impl DispatchAgent for FakeAgent {
    fn close(&self) -> Task<Result<(), AppError>> {
        self.0.trace.note("agent.close", []);
        done(Ok(()))
    }

    fn destroy(&self) -> Task<Result<(), AppError>> {
        self.0.trace.note("agent.destroy", []);
        done(Ok(()))
    }
}

struct Stream {
    world: Rc<World>,
    url: String,
    chunks: RefCell<VecDeque<Vec<u8>>>,
    closed: Cell<bool>,
}

impl Stream {
    fn cancel_once(&self) {
        if !self.closed.replace(true) {
            self.world
                .trace
                .note("body.cancel", [text(self.url.as_str())]);
        }
    }
}

struct Shared(Rc<Stream>);

impl BodyStream for Shared {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        let next = self.0.chunks.borrow_mut().pop_front();
        if next.is_none() {
            self.0.closed.set(true);
        }
        let task = Task::pending();
        task.settle(Ok(next));
        task
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        self.0.cancel_once();
        let task = Task::pending();
        task.settle(Ok(()));
        task
    }
}

impl ResponseBody for Shared {
    fn cancel(&self) -> Task<Result<(), AppError>> {
        self.0.cancel_once();
        done(Ok(()))
    }
}

struct FakeHeaders(Vec<(String, String)>);

impl ResponseHeaders for FakeHeaders {
    fn get(&self, name: &str) -> Option<String> {
        let found: Vec<&str> = self
            .0
            .iter()
            .filter(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .collect();
        (!found.is_empty()).then(|| found.join(", "))
    }

    fn get_set_cookie(&self) -> Option<Vec<String>> {
        Some(
            self.0
                .iter()
                .filter(|(n, _)| n == "set-cookie")
                .map(|(_, v)| v.clone())
                .collect(),
        )
    }
}

impl PinnedTransport for Transport {
    fn agent(&self, lookup: PinnedLookup) -> Rc<dyn DispatchAgent> {
        self.0.trace.note("agent", []);
        let agent: Rc<dyn DispatchAgent> = Rc::new(FakeAgent(self.0.clone()));
        let key = Rc::as_ptr(&agent).cast::<()>() as usize;
        self.0.lookups.borrow_mut().insert(key, lookup);
        agent
    }

    fn fetch(&self, url: &str, request: FetchRequest) -> Task<Result<FetchResponse, AppError>> {
        let world = self.0.clone();
        let key = Rc::as_ptr(&request.dispatcher).cast::<()>() as usize;
        let hostname = sb_js::whatwg_url::parse_url(url, None)
            .map(|u| u.hostname)
            .unwrap_or_default();
        let pinned = world.lookups.borrow().get(&key).and_then(|lookup| {
            let options = LookupOptions {
                family: None,
                all: true,
            };
            match lookup.lookup(&hostname, options) {
                Ok(sb_security::security::browser_security::LookupAnswer::All(a)) => Some(a),
                _ => None,
            }
        });
        let pinned = pinned.map_or(Value::Null, |list| {
            Value::Array(
                list.into_iter()
                    .map(|a| {
                        object([
                            ("address", text(a.address)),
                            ("family", Value::Number(f64::from(a.family))),
                        ])
                    })
                    .collect(),
            )
        });
        let body = match &request.body {
            None => Value::Null,
            Some(FetchBody::Bytes(b)) => text(String::from_utf8_lossy(b).into_owned()),
            Some(FetchBody::Text(t)) => text(t.as_str()),
        };
        world.trace.note(
            "fetch",
            [
                text(url),
                text(request.method.as_str()),
                Value::Object(request.headers.clone()),
                body,
                text(request.redirect),
                pinned,
            ],
        );
        let replies = match world.at("net").and_then(|n| n.get(url)) {
            Some(list) => items(Some(list)),
            None => vec![object([
                ("status", Value::Number(404.0)),
                ("body", text("no such page")),
            ])],
        };
        let at = {
            let mut hits = world.hits.borrow_mut();
            let hit = hits.entry(url.to_owned()).or_default();
            *hit += 1;
            *hit - 1
        };
        let reply = replies
            .get(at.min(replies.len().saturating_sub(1)))
            .cloned()
            .unwrap_or_default();
        if let Some(message) = string(reply.get("fail")) {
            return done(Err(AppError::new(message)));
        }
        let mut headers: Vec<(String, String)> = Vec::new();
        for pair in items(reply.get("headers")) {
            let pair = items(Some(&pair));
            let name = string(pair.first()).unwrap_or_default();
            headers.push((
                sb_js::to_lower_case(&name),
                string(pair.get(1)).unwrap_or_default(),
            ));
        }
        for cookie in items(reply.get("setCookie")) {
            headers.push((
                "set-cookie".to_owned(),
                string(Some(&cookie)).unwrap_or_default(),
            ));
        }
        let status = number(reply.get("status")).unwrap_or(200.0);
        let repeat = number(reply.get("repeat")).unwrap_or(1.0) as usize;
        let bytes = string(reply.get("body")).unwrap_or_default().repeat(repeat);
        let chunks: VecDeque<Vec<u8>> = if bytes.is_empty() {
            VecDeque::new()
        } else {
            VecDeque::from([bytes.into_bytes()])
        };
        let stream = (![204.0, 205.0, 304.0].contains(&status)).then(|| {
            Rc::new(Stream {
                world: world.clone(),
                url: url.to_owned(),
                chunks: RefCell::new(chunks),
                closed: Cell::new(false),
            })
        });
        let mut own = sb_net::net::Headers::new();
        for (name, value) in &headers {
            own.push(name.clone(), value.clone());
        }
        let source = Response::new(
            status,
            own,
            stream
                .clone()
                .map(|s| Rc::new(Shared(s)) as Rc<dyn BodyStream>),
        );
        done(Ok(FetchResponse {
            status,
            headers: Rc::new(FakeHeaders(headers)),
            body: stream.map(|s| Rc::new(Shared(s)) as Rc<dyn ResponseBody>),
            source: Some(Rc::new(source)),
        }))
    }
}

// ── The browser ─────────────────────────────────────────────────────────────

struct Chromium(Rc<World>);

impl BrowserType for Chromium {
    fn launch(&self, headless: bool) -> Reply<Rc<dyn Browser>> {
        let options = object([("headless", Value::Bool(headless))]);
        self.0.trace.note("chromium.launch", [options]);
        let browser: Rc<dyn Browser> = Rc::new(FakeBrowser(self.0.clone()));
        self.0.gated("launch", browser)
    }
}

struct FakeBrowser(Rc<World>);

impl Browser for FakeBrowser {
    fn new_context(&self, options: ContextOptions) -> Reply<Rc<dyn BrowserContext>> {
        let options = object([
            ("viewport", options.viewport),
            ("userAgent", text(options.user_agent)),
            ("serviceWorkers", text(options.service_workers)),
        ]);
        self.0.trace.note("browser.newContext", [options]);
        self.0.contexts.set(self.0.contexts.get() + 1);
        let context: Rc<dyn BrowserContext> = Rc::new(Context(Rc::new(ContextState {
            world: self.0.clone(),
            id: self.0.contexts.get(),
            route: RefCell::default(),
            socket: RefCell::default(),
            responses: RefCell::default(),
            pages: RefCell::default(),
        })));
        self.0.gated("newContext", context)
    }

    fn close(&self) -> Reply<()> {
        self.0.trace.note("browser.close", []);
        self.0.gated("browser.close", ())
    }
}

struct ContextState {
    world: Rc<World>,
    id: u32,
    route: RefCell<Option<RouteHandler>>,
    socket: RefCell<Option<WebSocketHandler>>,
    responses: RefCell<Vec<ResponseListener>>,
    pages: RefCell<Vec<PageListener>>,
}

#[derive(Clone)]
struct FakeRequest {
    world: Rc<World>,
    url: String,
    kind: String,
    sub: Value,
    headers: Vec<(String, String)>,
}

impl PolicyRequest for FakeRequest {
    fn url(&self) -> String {
        self.url.clone()
    }

    fn is_navigation_request(&self) -> bool {
        self.kind == "document"
    }

    fn resource_type(&self) -> String {
        self.kind.clone()
    }

    fn method(&self) -> String {
        string(self.sub.get("method")).unwrap_or_else(|| "GET".to_owned())
    }

    fn all_headers(&self) -> Reply<Vec<(String, String)>> {
        self.world
            .trace
            .note("request.allHeaders", [text(self.url.as_str())]);
        self.world.gated("allHeaders", self.headers.clone())
    }

    fn post_data_buffer(&self) -> Option<Rc<[u8]>> {
        string(self.sub.get("post")).map(|p| Rc::from(p.into_bytes()))
    }

    fn redirected_from(&self) -> Option<Rc<dyn PolicyRequest>> {
        None
    }
}

#[derive(Clone)]
enum Decision {
    Continued,
    Aborted(String),
    Fulfilled,
}

struct FakeRoute {
    request: FakeRequest,
    decided: Rc<RefCell<Option<Decision>>>,
}

impl PolicyRoute for FakeRoute {
    fn request(&self) -> Rc<dyn PolicyRequest> {
        Rc::new(self.request.clone())
    }

    fn continue_(&self) -> Reply<()> {
        let world = &self.request.world;
        world
            .trace
            .note("route.continue", [text(self.request.url.as_str())]);
        let outcome = world.gate("route.continue");
        if outcome.is_ok() {
            *self.decided.borrow_mut() = Some(Decision::Continued);
        }
        done(outcome)
    }

    fn abort(&self, code: &str) -> Reply<()> {
        let url = text(self.request.url.as_str());
        self.request
            .world
            .trace
            .note("route.abort", [url, text(code)]);
        *self.decided.borrow_mut() = Some(Decision::Aborted(code.to_owned()));
        done(Ok(()))
    }

    fn fulfill(&self, response: Fulfillment) -> Reply<()> {
        let world = &self.request.world;
        let headers = response
            .headers
            .iter()
            .map(|(k, v)| Value::Array(vec![text(k.as_str()), text(v.as_str())]))
            .collect();
        let mut out = Object::new();
        out.insert("status", Value::Number(response.status));
        out.insert("headers", Value::Array(headers));
        if let Some(body) = &response.body {
            out.insert("body", describe(body));
        }
        if let Some(path) = &response.path {
            out.insert("file", describe(&std::fs::read(path).unwrap_or_default()));
        }
        if let Some(content_type) = &response.content_type {
            out.insert("contentType", text(content_type.as_str()));
        }
        world.trace.note(
            "route.fulfill",
            [text(self.request.url.as_str()), Value::Object(out)],
        );
        let outcome = world.gate("route.fulfill");
        if outcome.is_ok() {
            *self.decided.borrow_mut() = Some(Decision::Fulfilled);
        }
        done(outcome)
    }
}

struct FakeResponse(FakeRequest);

impl PolicyResponse for FakeResponse {
    fn url(&self) -> String {
        self.0.url.clone()
    }

    fn request(&self) -> Rc<dyn PolicyRequest> {
        Rc::new(self.0.clone())
    }
}

struct Socket {
    world: Rc<World>,
    url: String,
}

impl PolicyWebSocketRoute for Socket {
    fn url(&self) -> String {
        self.url.clone()
    }

    fn close(&self, code: f64, reason: &str) -> Reply<()> {
        let options = object([("code", Value::Number(code)), ("reason", text(reason))]);
        self.world
            .trace
            .note("webSocket.close", [text(self.url.as_str()), options]);
        done(Ok(()))
    }
}

impl ContextState {
    fn request(&self, url: &str, kind: &str, sub: Value) -> FakeRequest {
        let mut headers = vec![
            ("accept".to_owned(), "*/*".to_owned()),
            ("user-agent".to_owned(), "ua".to_owned()),
        ];
        if let Some(referer) = string(sub.get("referer")).filter(|r| !r.is_empty()) {
            headers.push(("referer".to_owned(), referer));
        }
        let matching: Vec<String> = self
            .world
            .jar()
            .iter()
            .filter(|c| {
                let domain = string(c.get("domain")).unwrap_or_default();
                url.contains(domain.strip_prefix('.').unwrap_or(&domain))
            })
            .map(|c| {
                format!(
                    "{}={}",
                    string(c.get("name")).unwrap_or_default(),
                    string(c.get("value")).unwrap_or_default()
                )
            })
            .collect();
        if !matching.is_empty() {
            headers.push(("cookie".to_owned(), matching.join("; ")));
        }
        FakeRequest {
            world: self.world.clone(),
            url: url.to_owned(),
            kind: kind.to_owned(),
            sub,
            headers,
        }
    }

    async fn intercept(&self, made: &FakeRequest) -> Result<Option<Decision>, AppError> {
        let Some(handler) = self.route.borrow().clone() else {
            return Ok(Some(Decision::Continued));
        };
        let decided: Rc<RefCell<Option<Decision>>> = Rc::default();
        handler(Rc::new(FakeRoute {
            request: made.clone(),
            decided: decided.clone(),
        }))
        .await?;
        let decided = decided.borrow().clone();
        let how = match decided {
            Some(Decision::Continued) => text("continued"),
            Some(Decision::Aborted(_)) => text("aborted"),
            Some(Decision::Fulfilled) => text("fulfilled"),
            None => Value::Null,
        };
        self.world
            .trace
            .note("route.done", [text(made.url.as_str()), how]);
        Ok(decided)
    }

    fn emit(&self, request: &FakeRequest) {
        let listeners = self.responses.borrow().clone();
        for listener in listeners {
            listener(Rc::new(FakeResponse(request.clone())));
        }
    }
}

struct Context(Rc<ContextState>);

impl PolicyContext for Context {
    fn route(&self, pattern: &str, handler: RouteHandler) -> Reply<()> {
        let id = Value::Number(f64::from(self.0.id));
        self.0
            .world
            .trace
            .note("context.route", [text(pattern), id]);
        *self.0.route.borrow_mut() = Some(handler);
        done(Ok(()))
    }

    fn cookies(&self, url: &str) -> Reply<Vec<PolicyJarCookie>> {
        self.0.world.trace.note("context.cookies", [text(url)]);
        let jar = self
            .0
            .world
            .jar()
            .iter()
            .map(|c| PolicyJarCookie {
                name: string(c.get("name")).unwrap_or_default(),
                value: string(c.get("value")).unwrap_or_default(),
                domain: string(c.get("domain")),
                path: string(c.get("path")),
                expires: number(c.get("expires")),
                http_only: None,
                secure: matches!(c.get("secure"), Some(Value::Bool(true))).then_some(true),
                same_site: string(c.get("sameSite")),
            })
            .collect();
        self.0.world.gated("context.cookies", jar)
    }

    fn add_cookies(&self, cookies: Vec<PolicyCookie>) -> Reply<()> {
        let now = sb_rt::date_now() / 1000.0;
        let list = cookies
            .iter()
            .map(|c| {
                let mut out = Object::new();
                out.insert("name", text(c.name.as_str()));
                out.insert("value", text(c.value.as_str()));
                let mut put = |key: &str, value: Option<Value>| {
                    if let Some(value) = value {
                        out.insert(key, value);
                    }
                };
                put("url", c.url.as_deref().map(text));
                put("domain", c.domain.as_deref().map(text));
                put("path", c.path.as_deref().map(text));
                put("secure", c.secure.map(Value::Bool));
                put("httpOnly", c.http_only.map(Value::Bool));
                put("sameSite", c.same_site.as_deref().map(text));
                put(
                    "expires",
                    c.expires.map(|expires| {
                        let after = expires - now;
                        if after.abs() < 1e6 {
                            let rounded = (after / 10.0 + 0.5).floor() * 10.0;
                            text(format!("now+{}", rounded as i64))
                        } else {
                            Value::Number(expires)
                        }
                    }),
                );
                Value::Object(out)
            })
            .collect();
        self.0
            .world
            .trace
            .note("context.addCookies", [Value::Array(list)]);
        self.0.world.gated("context.addCookies", ())
    }

    fn route_web_socket(&self, pattern: &str, handler: WebSocketHandler) -> Reply<()> {
        self.0
            .world
            .trace
            .note("context.routeWebSocket", [text(pattern)]);
        *self.0.socket.borrow_mut() = Some(handler);
        done(Ok(()))
    }

    fn on_response(&self, listener: ResponseListener) {
        self.0.responses.borrow_mut().push(listener);
    }

    fn on_page(&self, listener: PageListener) {
        self.0.pages.borrow_mut().push(listener);
    }
}

impl BrowserContext for Context {
    fn new_page(&self) -> Reply<Rc<dyn Page>> {
        self.0.world.trace.note("context.newPage", []);
        let page: Rc<dyn Page> = FakePage::new(self.0.clone());
        self.0.world.gated("newPage", page)
    }

    fn close(&self) -> Reply<()> {
        self.0.world.trace.note("context.close", []);
        self.0.world.gated("context.close", ())
    }
}

struct FakePage {
    context: Rc<ContextState>,
    this: Weak<FakePage>,
    current: RefCell<String>,
    frames: RefCell<Vec<FrameListener>>,
    waiting: RefCell<Option<Reply<Rc<dyn Download>>>>,
}

impl FakePage {
    fn new(context: Rc<ContextState>) -> Rc<Self> {
        Rc::new_cyclic(|this| Self {
            context,
            this: this.clone(),
            current: RefCell::new("about:blank".to_owned()),
            frames: RefCell::default(),
            waiting: RefCell::default(),
        })
    }

    fn world(&self) -> &Rc<World> {
        &self.context.world
    }

    async fn navigate(self: Rc<Self>, url: String, api: &'static str) -> Result<(), AppError> {
        let made = self.context.request(&url, "document", Value::Null);
        if let Some(Decision::Aborted(code)) = self.context.intercept(&made).await? {
            let code = if code == "blockedbyclient" {
                "ERR_BLOCKED_BY_CLIENT"
            } else {
                "ERR_FAILED"
            };
            tick().await;
            return Err(AppError::new(format!("{api}: net::{code} at {url}")));
        }
        self.current.replace(url.clone());
        self.context.emit(&made);
        let listeners = self.frames.borrow().clone();
        for listener in listeners {
            listener(url.clone());
        }
        tick().await;
        self.load(url).await
    }

    async fn load(self: Rc<Self>, url: String) -> Result<(), AppError> {
        let Some(spec) = self.world().at("pages").and_then(|p| p.get(&url)).cloned() else {
            return Ok(());
        };
        for sub in items(spec.get("sub")) {
            let sub_url = string(sub.get("url")).unwrap_or_default();
            let kind = string(sub.get("type")).unwrap_or_default();
            let made = self.context.request(&sub_url, &kind, sub.clone());
            if !matches!(
                self.context.intercept(&made).await?,
                Some(Decision::Aborted(_))
            ) {
                self.context.emit(&made);
            }
            tick().await;
        }
        let socket = self.context.socket.borrow().clone();
        if let (Some(url), Some(handler)) = (string(spec.get("socket")), socket) {
            handler(Rc::new(Socket {
                world: self.world().clone(),
                url,
            }))
            .await?;
            tick().await;
        }
        if spec.get("popup").is_some() {
            let popup: Rc<dyn PolicyPage> = FakePage::new(self.context.clone());
            let listeners = self.context.pages.borrow().clone();
            for listener in listeners {
                listener(popup.clone());
            }
            tick().await;
        }
        if let Some(then) = string(spec.get("then")) {
            self.clone().follow(then).await;
        }
        Ok(())
    }

    /// A navigation the page starts itself.
    fn follow(self: Rc<Self>, url: String) -> Task<()> {
        start(async move {
            let world = self.world().clone();
            if let Err(e) = start(self.navigate(url, "page")).await {
                world
                    .trace
                    .note("page.navigation.failed", [text(e.message)]);
            }
        })
    }

    fn action(&self, name: &'static str, selector: &Value, value: Option<&Value>) -> Reply<()> {
        let call = format!("page.{name}");
        let value = value.cloned().unwrap_or(Value::Null);
        self.world().trace.note(&call, [selector.clone(), value]);
        let gate = self.world().gate(&call);
        let to = match selector {
            Value::String(s) => string(
                self.world()
                    .at("clicks")
                    .and_then(|c| c.get(&s.to_string_lossy())),
            ),
            _ => None,
        };
        let page = self.this.upgrade();
        match (gate, to, page) {
            (Ok(()), Some(to), Some(page)) if name == "click" => start(async move {
                page.follow(to).await;
                Ok(())
            }),
            (gate, ..) => done(gate),
        }
    }
}

impl PolicyPage for FakePage {
    fn on_frame_navigated(&self, listener: FrameListener) {
        self.frames.borrow_mut().push(listener);
    }
}

impl Page for FakePage {
    fn set_extra_http_headers(&self, headers: Vec<(String, String)>) -> Reply<()> {
        let headers: Object = headers
            .into_iter()
            .map(|(k, v)| (k.as_str().into(), text(v)))
            .collect::<Vec<(JsString, Value)>>()
            .into_iter()
            .collect();
        self.world()
            .trace
            .note("page.setExtraHTTPHeaders", [Value::Object(headers)]);
        done(Ok(()))
    }

    fn goto(&self, url: &Value, wait_until: &str, timeout: &Value) -> Reply<()> {
        let options = object([
            ("waitUntil", text(wait_until)),
            ("timeout", timeout.clone()),
        ]);
        self.world().trace.note("page.goto", [url.clone(), options]);
        if let Err(e) = self.world().gate("page.goto") {
            return done(Err(e));
        }
        let url = match url {
            Value::String(s) => s.to_string_lossy(),
            other => json::stringify(other).unwrap_or_default(),
        };
        match self.this.upgrade() {
            Some(page) => start(page.navigate(url, "page.goto")),
            None => done(Ok(())),
        }
    }

    fn url(&self) -> String {
        self.current.borrow().clone()
    }

    fn title(&self) -> Reply<JsString> {
        self.world().trace.note("page.title", []);
        let title = string(
            self.world()
                .at("pages")
                .and_then(|p| p.get(&self.current.borrow()))
                .and_then(|s| s.get("title")),
        );
        self.world().gated(
            "page.title",
            title.unwrap_or_else(|| "Untitled".to_owned()).into(),
        )
    }

    fn wait_for_load_state(&self, state: &str, timeout: &Value) -> Reply<()> {
        let options = object([("timeout", timeout.clone())]);
        self.world()
            .trace
            .note("page.waitForLoadState", [text(state), options]);
        self.world().gated("page.waitForLoadState", ())
    }

    fn click(&self, selector: &Value) -> Reply<()> {
        self.action("click", selector, None)
    }

    fn type_text(&self, selector: &Value, value: &Value) -> Reply<()> {
        self.action("type", selector, Some(value))
    }

    fn fill(&self, selector: &Value, value: &Value) -> Reply<()> {
        self.action("fill", selector, Some(value))
    }

    fn select_option(&self, selector: &Value, option: &Value) -> Reply<()> {
        self.action("selectOption", selector, Some(option))
    }

    fn evaluate(&self, script: Script, arg: Value) -> Reply<JsValue> {
        let kind = match script {
            Script::ScrollBy => "scroll",
            Script::InnerText => "innerText",
            Script::UserScript => "script",
            Script::ClickDownloadAnchor => "anchor",
        };
        let noted = match &arg {
            Value::Undefined => Value::Null,
            other => other.clone(),
        };
        self.world()
            .trace
            .note("page.evaluate", [text(kind), noted]);
        if let Err(e) = self.world().gate(&format!("evaluate.{kind}")) {
            return done(Err(e));
        }
        let value = match script {
            Script::InnerText => parsed(self.world().at("content").unwrap_or(&text(""))),
            Script::UserScript => self.world().at("result").map_or(JsValue::Undefined, parsed),
            Script::ScrollBy => JsValue::Undefined,
            Script::ClickDownloadAnchor => {
                let spec = self.world().at("download").cloned();
                if let (Some(spec), Some(waiting)) = (spec, self.waiting.borrow().clone()) {
                    waiting.settle(Ok(Rc::new(FakeDownload {
                        world: self.world().clone(),
                        spec,
                    })));
                }
                JsValue::Undefined
            }
        };
        done(Ok(value))
    }

    fn screenshot(&self, full_page: &Value) -> Reply<Rc<[u8]>> {
        let options = object([("fullPage", full_page.clone()), ("type", text("png"))]);
        self.world().trace.note("page.screenshot", [options]);
        self.world()
            .gated("page.screenshot", Rc::from(&b"PNGPNGPNG"[..]))
    }

    fn content(&self) -> Reply<JsString> {
        self.world().trace.note("page.content", []);
        let content = match self.world().at("content") {
            Some(Value::String(s)) => s.clone(),
            _ => "<html></html>".into(),
        };
        self.world().gated("page.content", content)
    }

    fn wait_for_selector(&self, selector: &Value, timeout: &Value) -> Reply<()> {
        let options = object([("timeout", timeout.clone())]);
        self.world()
            .trace
            .note("page.waitForSelector", [selector.clone(), options]);
        self.world().gated("page.waitForSelector", ())
    }

    fn wait_for_timeout(&self, timeout: &Value) -> Reply<()> {
        self.world()
            .trace
            .note("page.waitForTimeout", [timeout.clone()]);
        self.world().gated("page.waitForTimeout", ())
    }

    fn wait_for_download(&self) -> Reply<Rc<dyn Download>> {
        self.world()
            .trace
            .note("page.waitForEvent", [text("download")]);
        let task = Task::pending();
        match self.world().failure("waitForEvent") {
            Some(message) => {
                let task = task.clone();
                start(async move {
                    set_immediate().await;
                    task.settle(Err(AppError::new(message)));
                });
            }
            None => {
                self.waiting.replace(Some(task.clone()));
            }
        }
        task
    }

    fn close(&self) -> Reply<()> {
        self.world().trace.note("page.close", []);
        done(Ok(()))
    }
}

struct FakeDownload {
    world: Rc<World>,
    spec: Value,
}

struct FakeStream {
    chunks: RefCell<VecDeque<Value>>,
    error: Option<String>,
}

impl ByteStream for FakeStream {
    fn read(&self) -> Reply<Option<Vec<u8>>> {
        let next = self.chunks.borrow_mut().pop_front();
        done(match (next, &self.error) {
            (Some(chunk), _) => Ok(Some(string(Some(&chunk)).unwrap_or_default().into_bytes())),
            (None, Some(message)) => Err(AppError::new(message.clone())),
            (None, None) => Ok(None),
        })
    }
}

impl Download for FakeDownload {
    fn suggested_filename(&self) -> String {
        string(self.spec.get("name")).unwrap_or_default()
    }

    fn create_read_stream(&self) -> Reply<Rc<dyn ByteStream>> {
        self.world.trace.note("download.createReadStream", []);
        let stream: Rc<dyn ByteStream> = Rc::new(FakeStream {
            chunks: RefCell::new(items(self.spec.get("chunks")).into()),
            error: string(self.spec.get("error")),
        });
        done(Ok(stream))
    }
}

/// What `page.evaluate` parses a recorded result into.
fn parsed(value: &Value) -> JsValue {
    match value {
        Value::Undefined => JsValue::Undefined,
        Value::Null => JsValue::Null,
        Value::Bool(b) => JsValue::Bool(*b),
        Value::Number(n) => JsValue::Number(*n),
        Value::String(s) => JsValue::String(s.clone()),
        Value::Array(items) => JsValue::Array(items.iter().map(parsed).collect()),
        Value::Object(o) => {
            JsValue::Object(o.iter().map(|(k, v)| (k.clone(), parsed(v))).collect())
        }
    }
}

/// The files under a scenario's project folder.
pub fn files(root: &std::path::Path, at: &str) -> Vec<Value> {
    let mut names: Vec<String> = std::fs::read_dir(root.join(at))
        .map(|dir| {
            dir.filter_map(Result::ok)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    let mut out = Vec::new();
    for name in names {
        let path = if at.is_empty() {
            name
        } else {
            format!("{at}/{name}")
        };
        if root.join(&path).is_dir() {
            out.push(Value::Array(vec![text(format!("{path}/"))]));
            out.extend(files(root, &path));
        } else {
            let bytes = std::fs::read(root.join(&path)).unwrap_or_default();
            out.push(Value::Array(vec![text(path), describe(&bytes)]));
        }
    }
    out
}

pub fn entry_list(value: Option<&Value>) -> Vec<(String, Value)> {
    entries(value)
}
