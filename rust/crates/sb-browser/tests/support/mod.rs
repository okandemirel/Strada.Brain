//! The fakes of `browser-automation.test.ts` and `browser-automation.context.test.ts`: the
//! resolver (`node:dns/promises`), the pinned transport (`undici`) and the Playwright context,
//! page, request and route.

// Each test binary that includes this uses a part of it.
#![allow(dead_code)]

pub mod browser;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::future::Future;
use std::rc::Rc;
use std::sync::OnceLock;

use sb_browser::agents::tools::browser_automation::*;
use sb_contracts::AppError;
use sb_js::json::{Object, Value};
use sb_net::net::{BodyStream, Response, Thrown};
use sb_replay::TempDir;
use sb_rt::{Task, set_immediate};
use sb_security::security::browser_security::{
    DispatchAgent, FetchBody, FetchRequest, FetchResponse, LookupAnswer, LookupOptions,
    PinnedLookup, PinnedTransport, ResolvedAddress, ResponseBody, ResponseHeaders, TargetResolver,
};

pub const PUBLIC_V4: &str = "93.184.216.34";

/// Runs one test on a runtime, with the process's logger made.
pub fn on_rt(test: impl Future<Output = ()> + 'static) {
    static LOGS: OnceLock<TempDir> = OnceLock::new();
    let logs = LOGS.get_or_init(|| TempDir::new().expect("a temporary folder"));
    sb_log::logger::create_logger("error", &logs.join("strada-test.log")).expect("a logger");
    sb_rt::run(test).expect("a runtime");
}

pub fn ready<T: Clone + 'static>(value: Result<T, AppError>) -> Reply<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

/// Lets everything queued run.
pub async fn tick() {
    for _ in 0..200 {
        set_immediate().await;
    }
}

/// `vi.waitFor`.
pub async fn wait_until(what: &str, holds: impl Fn() -> bool) {
    for _ in 0..1000 {
        if holds() {
            return;
        }
        set_immediate().await;
    }
    panic!("never happened: {what}");
}

pub fn record(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

pub fn pairs(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

fn object_record(object: &Object) -> BTreeMap<String, String> {
    object
        .iter()
        .map(|(k, v)| {
            let value = match v {
                Value::String(s) => s.to_string_lossy(),
                other => panic!("a header that is no string: {other:?}"),
            };
            (k.to_string_lossy(), value)
        })
        .collect()
}

// ── The resolver ────────────────────────────────────────────────────────────

pub struct Dns {
    table: RefCell<HashMap<String, Vec<ResolvedAddress>>>,
    /// Every hostname looked up, in order.
    pub calls: RefCell<Vec<String>>,
    /// What a host that is not in the table answers; `None` for `ENOTFOUND`.
    unknown: Option<&'static str>,
}

fn address(address: &str) -> ResolvedAddress {
    ResolvedAddress {
        address: address.to_owned(),
        family: if address.contains(':') { 6 } else { 4 },
    }
}

impl Dns {
    fn new(unknown: Option<&'static str>, entries: &[(&str, &str)]) -> Rc<Self> {
        let dns = Rc::new(Self {
            table: RefCell::default(),
            calls: RefCell::default(),
            unknown,
        });
        for (host, at) in entries {
            dns.set(host, at);
        }
        dns
    }

    /// The `resolver` of the policy tests: a host it was not told of does not resolve.
    pub fn strict(entries: &[(&str, &str)]) -> Rc<Self> {
        Self::new(None, entries)
    }

    /// `mockLookup` of the tool tests: a host it was not told of is public.
    pub fn open() -> Rc<Self> {
        Self::new(Some(PUBLIC_V4), &[])
    }

    pub fn set(&self, host: &str, at: &str) {
        self.table
            .borrow_mut()
            .insert(host.to_owned(), vec![address(at)]);
    }

    pub fn looked_up(&self, host: &str) -> bool {
        self.calls.borrow().iter().any(|h| h == host)
    }

    pub fn resolver(self: &Rc<Self>) -> TargetResolver {
        let dns = self.clone();
        Rc::new(move |host: &str| {
            dns.calls.borrow_mut().push(host.to_owned());
            let hit = dns.table.borrow().get(host).cloned();
            let answer = hit.or_else(|| dns.unknown.map(|at| vec![address(at)]));
            ready(answer.ok_or_else(|| AppError::new(format!("ENOTFOUND {host}"))))
        })
    }
}

// ── The transport ───────────────────────────────────────────────────────────

#[derive(Clone)]
enum Content {
    Text(String),
    /// `total` bytes, made 4 MiB at a time as they are read.
    Streamed(u64),
}

/// A response queued with `mockResolvedValueOnce`.
#[derive(Clone)]
pub struct Answer {
    status: f64,
    headers: Vec<(String, String)>,
    content: Content,
    /// The body is `{ cancel }` alone: reading it throws.
    unreadable: bool,
    /// How often the body was cancelled.
    pub cancels: Rc<Cell<u32>>,
}

impl Answer {
    fn new(status: f64, headers: Vec<(String, String)>, content: Content) -> Self {
        Self {
            status,
            headers,
            content,
            unreadable: false,
            cancels: Rc::default(),
        }
    }

    pub fn redirect(status: u16, location: &str) -> Self {
        Self::new(
            f64::from(status),
            pairs(&[("location", location)]),
            Content::Text(String::new()),
        )
    }

    /// `okResponse(text)`: 200, `content-type: text/html`.
    pub fn ok(text: &str) -> Self {
        Self::new(
            200.0,
            pairs(&[("content-type", "text/html")]),
            Content::Text(text.to_owned()),
        )
    }

    /// `streamedResponse(totalBytes)`: 200, `video/mp4`, its length declared.
    pub fn streamed(total: u64) -> Self {
        let answer = Self::new(
            200.0,
            pairs(&[("content-type", "video/mp4")]),
            Content::Streamed(total),
        );
        answer.header("content-length", &total.to_string())
    }

    /// Sets a header, replacing one of the same name.
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.retain(|(n, _)| n != name);
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    /// One more header of a name that may repeat (`set-cookie`).
    pub fn also(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    /// `body: { cancel }`: a body that can only be cancelled.
    pub fn cancel_only(mut self) -> Self {
        self.unreadable = true;
        self
    }

    pub fn status(mut self, status: u16) -> Self {
        self.status = f64::from(status);
        self
    }
}

struct Stream {
    unreadable: bool,
    chunk: RefCell<VecDeque<Vec<u8>>>,
    left: Cell<u64>,
    cancels: Rc<Cell<u32>>,
}

struct SharedStream(Rc<Stream>);

impl BodyStream for SharedStream {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        if self.0.unreadable {
            let task = Task::pending();
            task.settle(Err(Thrown::from(AppError::new(
                "body.getReader is not a function",
            ))));
            return task;
        }
        let next = self.0.chunk.borrow_mut().pop_front().or_else(|| {
            let left = self.0.left.get();
            let size = left.min(4 * 1024 * 1024);
            self.0.left.set(left - size);
            (size > 0).then(|| vec![0x41; usize::try_from(size).expect("a chunk size")])
        });
        let task = Task::pending();
        task.settle(Ok(next));
        task
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        self.0.cancels.set(self.0.cancels.get() + 1);
        let task = Task::pending();
        task.settle(Ok(()));
        task
    }
}

impl ResponseBody for SharedStream {
    fn cancel(&self) -> Task<Result<(), AppError>> {
        self.0.cancels.set(self.0.cancels.get() + 1);
        ready(Ok(()))
    }
}

struct AnswerHeaders(Vec<(String, String)>);

impl ResponseHeaders for AnswerHeaders {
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

/// One `new Agent(...)`.
pub struct Agent {
    pub lookup: PinnedLookup,
    pub closed: Cell<bool>,
    pub destroyed: Cell<bool>,
}

impl Agent {
    /// `options.connect.lookup(host, { all: true })`.
    pub fn pinned(&self, host: &str) -> Vec<ResolvedAddress> {
        let options = LookupOptions {
            family: None,
            all: true,
        };
        match self.lookup.lookup(host, options) {
            Ok(LookupAnswer::All(all)) => all,
            other => panic!("no pinned addresses: {other:?}"),
        }
    }
}

struct AgentHandle(Rc<Agent>);

impl DispatchAgent for AgentHandle {
    fn close(&self) -> Task<Result<(), AppError>> {
        self.0.closed.set(true);
        ready(Ok(()))
    }

    fn destroy(&self) -> Task<Result<(), AppError>> {
        self.0.destroyed.set(true);
        ready(Ok(()))
    }
}

/// One call of `fetch`.
#[derive(Clone)]
pub struct Sent {
    pub url: String,
    pub method: String,
    pub headers: BTreeMap<String, String>,
    pub redirect: &'static str,
    pub body: Option<FetchBody>,
    /// The Agent given as `dispatcher`.
    pub agent: Rc<Agent>,
}

type Dispatchers = Vec<(Rc<dyn DispatchAgent>, Rc<Agent>)>;

#[derive(Default)]
pub struct Net {
    queue: RefCell<VecDeque<Answer>>,
    pub calls: RefCell<Vec<Sent>>,
    pub agents: RefCell<Vec<Rc<Agent>>>,
    /// The dispatchers handed out, to tell which Agent a fetch was given.
    handles: RefCell<Dispatchers>,
}

impl Net {
    pub fn new() -> Rc<Self> {
        Rc::default()
    }

    /// `mockResolvedValueOnce`.
    pub fn answer(&self, answer: Answer) {
        self.queue.borrow_mut().push_back(answer);
    }

    pub fn fetches(&self) -> usize {
        self.calls.borrow().len()
    }

    pub fn sent(&self, at: usize) -> Sent {
        self.calls.borrow().get(at).cloned().expect("that fetch")
    }

    /// The headers hop `at` went out with.
    pub fn headers(&self, at: usize) -> BTreeMap<String, String> {
        self.sent(at).headers
    }

    pub fn urls(&self) -> Vec<String> {
        self.calls.borrow().iter().map(|c| c.url.clone()).collect()
    }

    pub fn all_closed(&self) -> bool {
        self.agents.borrow().iter().all(|a| a.closed.get())
    }

    pub fn transport(self: &Rc<Self>) -> Rc<dyn PinnedTransport> {
        Rc::new(Transport(self.clone()))
    }
}

struct Transport(Rc<Net>);

impl PinnedTransport for Transport {
    fn agent(&self, lookup: PinnedLookup) -> Rc<dyn DispatchAgent> {
        let agent = Rc::new(Agent {
            lookup,
            closed: Cell::new(false),
            destroyed: Cell::new(false),
        });
        self.0.agents.borrow_mut().push(agent.clone());
        let handle: Rc<dyn DispatchAgent> = Rc::new(AgentHandle(agent.clone()));
        self.0.handles.borrow_mut().push((handle.clone(), agent));
        handle
    }

    fn fetch(&self, url: &str, request: FetchRequest) -> Task<Result<FetchResponse, AppError>> {
        let agent = self
            .0
            .handles
            .borrow()
            .iter()
            .find(|(handle, _)| Rc::ptr_eq(handle, &request.dispatcher))
            .map(|(_, agent)| agent.clone())
            .expect("a dispatcher this transport made");
        self.0.calls.borrow_mut().push(Sent {
            url: url.to_owned(),
            method: request.method.clone(),
            headers: object_record(&request.headers),
            redirect: request.redirect,
            body: request.body.clone(),
            agent,
        });
        let Some(answer) = self.0.queue.borrow_mut().pop_front() else {
            return ready(Err(AppError::new("no response was queued")));
        };
        let (chunk, left) = match answer.content {
            Content::Text(text) if text.is_empty() => (VecDeque::new(), 0),
            Content::Text(text) => (VecDeque::from([text.into_bytes()]), 0),
            Content::Streamed(total) => (VecDeque::new(), total),
        };
        let stream = Rc::new(Stream {
            unreadable: answer.unreadable,
            chunk: RefCell::new(chunk),
            left: Cell::new(left),
            cancels: answer.cancels,
        });
        let mut own = sb_net::net::Headers::new();
        for (name, value) in &answer.headers {
            own.push(name.clone(), value.clone());
        }
        let source = Response::new(
            answer.status,
            own,
            Some(Rc::new(SharedStream(stream.clone()))),
        );
        ready(Ok(FetchResponse {
            status: answer.status,
            headers: Rc::new(AnswerHeaders(answer.headers)),
            body: Some(Rc::new(SharedStream(stream))),
            source: Some(Rc::new(source)),
        }))
    }
}

// ── The context and its page ────────────────────────────────────────────────

type CookieFilter = Rc<dyn Fn(&str) -> Vec<PolicyJarCookie>>;

/// A cookie of the jar, as the tests write one.
pub fn cookie(name: &str, value: &str, domain: &str, path: &str) -> PolicyJarCookie {
    PolicyJarCookie {
        name: name.to_owned(),
        value: value.to_owned(),
        domain: Some(domain.to_owned()),
        path: Some(path.to_owned()),
        ..PolicyJarCookie::default()
    }
}

pub trait CookieExt {
    fn same_site(self, mode: &str) -> Self;
    fn secure(self) -> Self;
}

impl CookieExt for PolicyJarCookie {
    fn same_site(mut self, mode: &str) -> Self {
        self.same_site = Some(mode.to_owned());
        self
    }

    fn secure(mut self) -> Self {
        self.secure = Some(true);
        self
    }
}

pub fn jar_cookie(cookie: &PolicyCookie) -> PolicyJarCookie {
    PolicyJarCookie {
        name: cookie.name.clone(),
        value: cookie.value.clone(),
        domain: cookie.domain.clone(),
        path: cookie.path.clone(),
        expires: cookie.expires,
        http_only: cookie.http_only,
        secure: cookie.secure,
        same_site: cookie.same_site.clone(),
    }
}

#[derive(Default)]
pub struct FakeContext {
    pub jar: RefCell<Vec<PolicyJarCookie>>,
    /// Replaces the jar's answer to `cookies(url)`.
    filter: RefCell<Option<CookieFilter>>,
    pub cookie_calls: RefCell<Vec<String>>,
    pub add_calls: RefCell<Vec<Vec<PolicyCookie>>>,
    /// The pattern of every `route` call.
    pub routes: RefCell<Vec<String>>,
    route: RefCell<Option<RouteHandler>>,
    pub web_socket_routes: RefCell<Vec<String>>,
    web_socket: RefCell<Option<WebSocketHandler>>,
    /// `on("response", ...)`.
    pub response_listeners: RefCell<Vec<ResponseListener>>,
    /// `on("page", ...)`.
    pub page_listeners: RefCell<Vec<PageListener>>,
}

impl FakeContext {
    pub fn new() -> Rc<Self> {
        Rc::default()
    }

    /// `cookies.mockImplementation`.
    pub fn answer_cookies(&self, filter: impl Fn(&str) -> Vec<PolicyJarCookie> + 'static) {
        *self.filter.borrow_mut() = Some(Rc::new(filter));
    }

    /// `await ctx.routeHandler!(route)`.
    pub async fn handle(&self, route: &Rc<FakeRoute>) {
        let handler = self.route.borrow().clone().expect("a route handler");
        handler(route.clone()).await.expect("the handler");
    }

    pub async fn web_socket(&self, socket: Rc<FakeWebSocket>) {
        let handler = self.web_socket.borrow().clone().expect("a handler");
        handler(socket).await.expect("the handler");
    }

    /// `listener({ url, request })` of the first response listener.
    pub fn respond(&self, url: &str, request: Rc<FakeRequest>) {
        let listener = self.response_listeners.borrow().first().cloned();
        listener.expect("a response listener")(Rc::new(FakeResponse {
            url: url.to_owned(),
            request,
        }));
    }

    /// The context opens a page: a popup.
    pub fn open(&self, page: &Rc<FakePage>) {
        let listeners = self.page_listeners.borrow().clone();
        for listener in listeners {
            listener(page.clone());
        }
    }
}

impl PolicyContext for FakeContext {
    fn route(&self, pattern: &str, handler: RouteHandler) -> Reply<()> {
        self.routes.borrow_mut().push(pattern.to_owned());
        *self.route.borrow_mut() = Some(handler);
        ready(Ok(()))
    }

    fn cookies(&self, url: &str) -> Reply<Vec<PolicyJarCookie>> {
        self.cookie_calls.borrow_mut().push(url.to_owned());
        let filter = self.filter.borrow().clone();
        ready(Ok(match filter {
            Some(filter) => filter(url),
            None => self.jar.borrow().clone(),
        }))
    }

    fn add_cookies(&self, cookies: Vec<PolicyCookie>) -> Reply<()> {
        self.jar.borrow_mut().extend(cookies.iter().map(jar_cookie));
        self.add_calls.borrow_mut().push(cookies);
        ready(Ok(()))
    }

    fn route_web_socket(&self, pattern: &str, handler: WebSocketHandler) -> Reply<()> {
        self.web_socket_routes.borrow_mut().push(pattern.to_owned());
        *self.web_socket.borrow_mut() = Some(handler);
        ready(Ok(()))
    }

    fn on_response(&self, listener: ResponseListener) {
        self.response_listeners.borrow_mut().push(listener);
    }

    fn on_page(&self, listener: PageListener) {
        self.page_listeners.borrow_mut().push(listener);
    }
}

#[derive(Default)]
pub struct FakePage {
    /// `on("framenavigated", ...)`.
    pub listeners: RefCell<Vec<FrameListener>>,
}

impl FakePage {
    pub fn new() -> Rc<Self> {
        Rc::default()
    }

    /// The first `framenavigated` listener, called with a frame at `url`.
    pub fn navigated(&self, url: &str) {
        let listener = self.listeners.borrow().first().cloned();
        listener.expect("a framenavigated listener")(url.to_owned());
    }
}

impl PolicyPage for FakePage {
    fn on_frame_navigated(&self, listener: FrameListener) {
        self.listeners.borrow_mut().push(listener);
    }
}

// ── Requests, responses, routes ─────────────────────────────────────────────

#[derive(Clone)]
pub struct FakeRequest {
    pub url: String,
    pub navigation: bool,
    pub resource_type: String,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub post: Option<String>,
    pub redirected_from: Option<Rc<FakeRequest>>,
    pub header_reads: Rc<Cell<u32>>,
}

impl FakeRequest {
    pub fn new(url: &str) -> Self {
        Self {
            url: url.to_owned(),
            navigation: false,
            resource_type: "other".to_owned(),
            method: "GET".to_owned(),
            headers: Vec::new(),
            post: None,
            redirected_from: None,
            header_reads: Rc::default(),
        }
    }

    /// A document (navigation) request.
    pub fn document(url: &str) -> Self {
        let mut request = Self::new(url);
        request.navigation = true;
        request.resource_type = "document".to_owned();
        request
    }

    pub fn kind(mut self, resource_type: &str) -> Self {
        self.resource_type = resource_type.to_owned();
        self
    }

    pub fn headers(mut self, headers: &[(&str, &str)]) -> Self {
        self.headers = pairs(headers);
        self
    }

    pub fn post(mut self, body: &str) -> Self {
        self.method = "POST".to_owned();
        self.post = Some(body.to_owned());
        self
    }

    pub fn after(mut self, previous: &Rc<FakeRequest>) -> Self {
        self.redirected_from = Some(previous.clone());
        self
    }

    pub fn route(self) -> Rc<FakeRoute> {
        Rc::new(FakeRoute {
            request: Rc::new(self),
            continued: Cell::new(0),
            aborted: RefCell::default(),
            fulfilled: RefCell::default(),
            on_fulfill: RefCell::default(),
        })
    }
}

impl PolicyRequest for FakeRequest {
    fn url(&self) -> String {
        self.url.clone()
    }

    fn is_navigation_request(&self) -> bool {
        self.navigation
    }

    fn resource_type(&self) -> String {
        self.resource_type.clone()
    }

    fn method(&self) -> String {
        self.method.clone()
    }

    fn all_headers(&self) -> Reply<Vec<(String, String)>> {
        self.header_reads.set(self.header_reads.get() + 1);
        ready(Ok(self.headers.clone()))
    }

    fn post_data_buffer(&self) -> Option<Rc<[u8]>> {
        self.post.as_ref().map(|p| Rc::from(p.as_bytes()))
    }

    fn redirected_from(&self) -> Option<Rc<dyn PolicyRequest>> {
        let previous = self.redirected_from.clone()?;
        Some(previous)
    }
}

struct FakeResponse {
    url: String,
    request: Rc<FakeRequest>,
}

impl PolicyResponse for FakeResponse {
    fn url(&self) -> String {
        self.url.clone()
    }

    fn request(&self) -> Rc<dyn PolicyRequest> {
        self.request.clone()
    }
}

type OnFulfill = Rc<dyn Fn(&Fulfillment)>;

pub struct FakeRoute {
    pub request: Rc<FakeRequest>,
    /// `continue` takes no overrides here, so only the calls are counted.
    pub continued: Cell<u32>,
    pub aborted: RefCell<Vec<String>>,
    pub fulfilled: RefCell<Vec<Fulfillment>>,
    pub on_fulfill: RefCell<Option<OnFulfill>>,
}

impl FakeRoute {
    pub fn fulfillment(&self) -> Fulfillment {
        self.fulfilled
            .borrow()
            .first()
            .cloned()
            .expect("a fulfilled route")
    }

    /// The body of the first fulfilment, as text.
    pub fn body(&self) -> String {
        let body = self.fulfillment().body.expect("a body");
        String::from_utf8_lossy(&body).into_owned()
    }

    pub fn fulfilled_headers(&self) -> BTreeMap<String, String> {
        self.fulfillment().headers.into_iter().collect()
    }
}

impl PolicyRoute for FakeRoute {
    fn request(&self) -> Rc<dyn PolicyRequest> {
        self.request.clone()
    }

    fn continue_(&self) -> Reply<()> {
        self.continued.set(self.continued.get() + 1);
        ready(Ok(()))
    }

    fn abort(&self, error_code: &str) -> Reply<()> {
        self.aborted.borrow_mut().push(error_code.to_owned());
        ready(Ok(()))
    }

    fn fulfill(&self, response: Fulfillment) -> Reply<()> {
        let hook = self.on_fulfill.borrow().clone();
        if let Some(hook) = hook {
            hook(&response);
        }
        self.fulfilled.borrow_mut().push(response);
        ready(Ok(()))
    }
}

pub struct FakeWebSocket {
    pub url: String,
    /// The `(code, reason)` of every `close`.
    pub closed: RefCell<Vec<(f64, String)>>,
}

impl PolicyWebSocketRoute for FakeWebSocket {
    fn url(&self) -> String {
        self.url.clone()
    }

    fn close(&self, code: f64, reason: &str) -> Reply<()> {
        self.closed.borrow_mut().push((code, reason.to_owned()));
        ready(Ok(()))
    }
}

// ── The installed policy ────────────────────────────────────────────────────

pub type Calls<T> = Rc<RefCell<Vec<T>>>;

/// `installNetworkPolicy` on fakes; what its callbacks were given.
pub struct Installed {
    pub ctx: Rc<FakeContext>,
    pub page: Rc<FakePage>,
    pub net: Rc<Net>,
    pub dns: Rc<Dns>,
    pub forbidden_navigations: Calls<(String, String)>,
    /// `(url, reason)` of every blocked request.
    pub blocked: Calls<(String, String)>,
}

impl Installed {
    pub fn blocked_urls(&self) -> Vec<String> {
        self.blocked.borrow().iter().map(|b| b.0.clone()).collect()
    }

    pub fn reasons(&self) -> String {
        let reasons: Vec<String> = self.blocked.borrow().iter().map(|b| b.1.clone()).collect();
        reasons.join(" ")
    }
}

/// A callback that records its two strings.
pub fn forbidden(into: &Calls<(String, String)>) -> OnForbidden {
    let into = into.clone();
    Rc::new(move |url, reason| {
        into.borrow_mut().push((url, reason));
        ready(Ok(()))
    })
}

pub async fn install(dns: Rc<Dns>, more: impl FnOnce(&mut NetworkPolicyOptions)) -> Installed {
    let ctx = FakeContext::new();
    let page = FakePage::new();
    let net = Net::new();
    let forbidden_navigations: Calls<(String, String)> = Rc::default();
    let blocked: Calls<(String, String)> = Rc::default();
    let mut options = NetworkPolicyOptions::new(net.transport(), forbidden(&forbidden_navigations));
    options.resolver = Some(dns.resolver());
    let into = blocked.clone();
    options.on_blocked_request = Some(Rc::new(move |url, reason| {
        into.borrow_mut().push((url.to_owned(), reason.to_owned()));
    }));
    more(&mut options);
    install_network_policy(ctx.clone(), page.clone(), options)
        .await
        .expect("the policy");
    Installed {
        ctx,
        page,
        net,
        dns,
        forbidden_navigations,
        blocked,
    }
}

/// The options' `originCredentials`.
pub fn with_credentials(
    credentials: Option<OriginCredentials>,
) -> impl FnOnce(&mut NetworkPolicyOptions) {
    move |options| {
        options.origin_credentials = Some(Rc::new(move || credentials.clone()));
    }
}

pub fn credentials(origin: &str, name: &str, value: &str) -> OriginCredentials {
    let mut headers = Object::new();
    headers.insert(name, Value::String(value.into()));
    OriginCredentials {
        origin: origin.to_owned(),
        headers,
    }
}
