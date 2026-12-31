//! Cases recorded from the original by `rust/fixtures/sb-net/record.ts`: `cases.json` while the
//! port was written, `heldout.json` with another seed afterwards. `SB_NET_W2_NET_FIXTURE`
//! replays one more file, for a differential run over many seeds.
//!
//! One test: the logger is the process's.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::types::index::ImageSource;
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_log::{Logger, Meta, create_logger};
use sb_net::common::env_proxy::{self as proxy, EnvProxySetup};
use sb_net::common::fetch_with_retry::{self as retry, BackoffInfo, FetchWithRetryOptions};
use sb_net::net::{Body, BodyStream, ErrorInfo, Fetch, Headers, RequestInit, Response, Thrown};
use sb_net::utils::media_processor as media;
use sb_replay::{Case, Outcome, TempDir, object, to_number};
use sb_rt::{
    AbortController, AbortReason, AbortSignal, CancelReason, ScopeLevel, Task, TokenResource,
    VerdictCause, date_now, race, run, set_immediate, set_timeout, start, use_virtual_time,
};
use sb_security::security::browser_security::{
    DispatchAgent, FetchRequest, FetchResponse, PinnedLookup, PinnedTransport, ResolvedAddress,
    ResponseBody, TargetResolver,
};

// ── Values ─────────────────────────────────────────────────────────────────

static UNDEFINED: Value = Value::Undefined;

fn s(text: impl AsRef<str>) -> Value {
    Value::String(JsString::from(text.as_ref()))
}

fn num(n: f64) -> Value {
    Value::Number(n)
}

fn array(items: Vec<Value>) -> Value {
    Value::Array(items)
}

fn or_null<T>(value: Option<T>, each: impl Fn(T) -> Value) -> Value {
    value.map_or(Value::Null, each)
}

fn is_undefined(value: &Value) -> bool {
    matches!(value, Value::Undefined)
        || value
            .get("$js")
            .and_then(Value::as_str)
            .is_some_and(|k| *k == "undefined")
}

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .get(key)
        .filter(|v| !is_undefined(v))
        .unwrap_or(&UNDEFINED)
}

fn opt_text(value: &Value, key: &str) -> Option<String> {
    field(value, key).as_str().map(JsString::to_string_lossy)
}

fn text(value: &Value, key: &str) -> String {
    opt_text(value, key).unwrap_or_default()
}

fn opt_num(value: &Value, key: &str) -> Option<f64> {
    let v = field(value, key);
    (!matches!(v, Value::Undefined | Value::Null)).then(|| to_number(v))
}

fn flag(value: &Value, key: &str) -> bool {
    matches!(field(value, key), Value::Bool(true))
}

fn items(value: &Value) -> Vec<Value> {
    match value {
        Value::Array(items) => items.to_vec(),
        _ => Vec::new(),
    }
}

fn entries(value: &Value) -> Vec<(String, Value)> {
    match value {
        Value::Object(o) => o
            .iter()
            .map(|(k, v)| (k.to_string_lossy(), v.clone()))
            .collect(),
        _ => Vec::new(),
    }
}

fn pairs(value: &Value) -> Vec<(String, String)> {
    items(value)
        .iter()
        .map(|pair| {
            let pair = items(pair);
            let part = |i: usize| pair[i].as_str().unwrap().to_string_lossy();
            (part(0), part(1))
        })
        .collect()
}

fn bytes(value: &Value) -> Vec<u8> {
    items(value).iter().map(|b| to_number(b) as u8).collect()
}

/// `$js` objects back into the values they stand for.
fn revive(value: &Value) -> Value {
    if is_undefined(value) {
        return Value::Undefined;
    }
    match value {
        Value::Array(list) => array(list.iter().map(revive).collect()),
        Value::Object(_) if value.get("$js").is_some() => num(to_number(value)),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), revive(v)))
                .collect::<Object>(),
        ),
        other => other.clone(),
    }
}

// ── Thrown values ──────────────────────────────────────────────────────────

fn make_error(spec: &Value) -> Thrown {
    if text(spec, "kind") == "value" {
        let value = field(spec, "value");
        return if is_undefined(value) {
            Thrown::Undefined
        } else {
            Thrown::Value(revive(value))
        };
    }
    let code = field(spec, "code");
    Thrown::Error(Box::new(ErrorInfo {
        name: text(spec, "name"),
        message: field(spec, "message").as_str().cloned().unwrap_or_default(),
        code: (!is_undefined(code)).then(|| code.clone()),
        errno: opt_num(spec, "errno"),
        syscall: field(spec, "syscall").as_str().cloned(),
        hostname: field(spec, "hostname").as_str().cloned(),
        cause: (!is_undefined(field(spec, "cause"))).then(|| make_error(field(spec, "cause"))),
        dom: false,
    }))
}

// ── The log ────────────────────────────────────────────────────────────────

struct Log {
    logger: &'static Logger,
    marks: Cell<u32>,
}

impl Log {
    fn mark(&self) -> String {
        self.marks.set(self.marks.get() + 1);
        let line = format!("--- case {}", self.marks.get());
        self.logger.error(line.clone(), None).unwrap();
        line
    }

    fn since(&self, mark: &str) -> Value {
        let ring = self.logger.ring_buffer();
        let at = ring
            .iter()
            .position(|e| e.message.to_string_lossy() == mark)
            .expect("the mark is still in the ring");
        array(
            ring[at + 1..]
                .iter()
                .map(|e| {
                    array(vec![
                        s(e.level.name()),
                        Value::String(e.message.clone()),
                        e.meta.clone().map_or(Value::Null, Value::Object),
                    ])
                })
                .collect(),
        )
    }
}

// ── The retry loop ─────────────────────────────────────────────────────────

type Events = Rc<RefCell<Vec<Value>>>;
/// `Math.random` as the last `send` set it.
type Randoms = Rc<RefCell<Rc<RefCell<VecDeque<f64>>>>>;

struct Chunks {
    chunks: RefCell<VecDeque<Vec<u8>>>,
    fails: bool,
    errored: Cell<bool>,
    cancelled: Cell<bool>,
}

fn settled<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

impl BodyStream for Chunks {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        if self.cancelled.get() {
            return settled(Ok(None));
        }
        settled(match self.chunks.borrow_mut().pop_front() {
            Some(chunk) => Ok(Some(chunk)),
            None if self.fails => {
                self.errored.set(true);
                Err(Thrown::type_error("terminated"))
            }
            None => Ok(None),
        })
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        // The stubbed stream has pulled once already: with nothing left to queue, a failing one
        // is errored before anyone reads.
        let failed = self.fails && self.chunks.borrow().is_empty() && !self.cancelled.get();
        self.cancelled.set(true);
        settled(if self.errored.get() || failed {
            Err(Thrown::type_error("terminated"))
        } else {
            Ok(())
        })
    }
}

fn response(spec: &Value) -> Response {
    let chunks = field(spec, "chunks");
    let body: Option<Rc<dyn BodyStream>> = (!matches!(chunks, Value::Null)).then(|| {
        Rc::new(Chunks {
            chunks: RefCell::new(
                items(chunks)
                    .iter()
                    .map(|c| c.as_str().unwrap().to_string_lossy().into_bytes())
                    .collect(),
            ),
            fails: flag(spec, "bodyError"),
            errored: Cell::new(false),
            cancelled: Cell::new(false),
        }) as Rc<dyn BodyStream>
    });
    let headers = Headers::from_init(&pairs(field(spec, "headers"))).unwrap();
    Response::new(opt_num(spec, "status").unwrap(), headers, body)
}

fn thrown_of(error: &Thrown) -> Vec<Value> {
    if error.is_error() {
        let (provider, after) = match error {
            Thrown::Quota(q) => (s(&q.provider), num(q.retry_after_ms)),
            _ => (Value::Null, Value::Null),
        };
        vec![
            s(error.name()),
            Value::String(error.message_js()),
            provider,
            after,
        ]
    } else {
        let value = match error {
            Thrown::Value(v) => v.clone(),
            _ => Value::Null,
        };
        vec![s("value"), value, Value::Null, Value::Null]
    }
}

struct Sender {
    events: Events,
    id: usize,
    t0: f64,
    outcomes: RefCell<VecDeque<Value>>,
    randoms: Rc<RefCell<VecDeque<f64>>>,
    current: Randoms,
    attempts: Cell<u32>,
}

fn event(events: &Events, t0: f64, id: usize, what: &str, more: Vec<Value>) {
    let mut line = vec![num(date_now() - t0), num(id as f64), s(what)];
    line.extend(more);
    events.borrow_mut().push(array(line));
}

impl Fetch for Sender {
    fn fetch(&self, _url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        self.attempts.set(self.attempts.get() + 1);
        let aborted = or_null(init.signal.as_ref(), |sig| Value::Bool(sig.aborted()));
        let attempt = num(f64::from(self.attempts.get()));
        event(
            &self.events,
            self.t0,
            self.id,
            "send",
            vec![attempt, aborted],
        );
        let next = self.outcomes.borrow_mut().pop_front().unwrap_or_else(|| {
            json::parse(r#"{"kind":"response","status":200,"headers":[],"chunks":["z"],"delay":0}"#)
                .unwrap()
        });
        *self.current.borrow_mut() = self.randoms.clone();
        let task = Task::pending();
        let answer = {
            let (task, next) = (task.clone(), next.clone());
            move || {
                task.settle(if text(&next, "kind") == "reject" {
                    Err(make_error(field(&next, "error")))
                } else {
                    Ok(response(&next))
                });
            }
        };
        match opt_num(&next, "delay") {
            Some(delay) if delay != 0.0 => {
                set_timeout(delay, answer);
            }
            _ => answer(),
        }
        task
    }

    fn random(&self) -> f64 {
        let list = self.current.borrow().clone();
        let next = list.borrow_mut().pop_front();
        next.unwrap_or(0.5)
    }
}

fn abort_reason(reason: &Value) -> AbortReason {
    match reason {
        Value::Null | Value::Undefined => AbortReason::Aborted,
        Value::String(text) => AbortReason::Other(text.to_string_lossy().into()),
        other => AbortReason::Cancelled(Rc::new(match text(other, "kind").as_str() {
            "user-cancel" => CancelReason::UserCancel,
            "hard-timeout" => CancelReason::HardTimeout {
                scope: ScopeLevel::Task,
            },
            "provider-stall" => CancelReason::ProviderStall {
                scope: ScopeLevel::Call,
            },
            "budget-exhausted" => CancelReason::BudgetExhausted {
                resource: TokenResource::Cost,
            },
            "verdict-stop" => CancelReason::VerdictStop {
                cause: VerdictCause::Health,
            },
            "parent-cancelled" => CancelReason::ParentCancelled {
                root_cause: Rc::new(CancelReason::UserCancel),
            },
            kind => panic!("no cancel reason {kind}"),
        })),
    }
}

async fn scenario(log: Rc<Log>, spec: Value) -> Value {
    retry::reset_provider_concurrency();
    let t0 = date_now();
    if let Some(cap) = opt_num(&spec, "cap") {
        retry::configure_provider_concurrency(cap);
    }
    let mark = log.mark();
    let events: Events = Rc::default();
    let current: Randoms = Rc::default();
    let open = Rc::new(Cell::new(0u32));
    let all_done: Task<()> = Task::pending();
    let calls = items(field(&spec, "calls"));
    let started = Rc::new(Cell::new(false));
    let held: Rc<RefCell<Vec<Response>>> = Rc::default();

    for (id, call) in calls.into_iter().enumerate() {
        let controller = AbortController::new();
        let sender = Rc::new(Sender {
            events: events.clone(),
            id,
            t0,
            outcomes: RefCell::new(items(field(&call, "outcomes")).into()),
            randoms: Rc::new(RefCell::new(
                items(field(&call, "random"))
                    .iter()
                    .map(to_number)
                    .collect(),
            )),
            current: current.clone(),
            attempts: Cell::new(0),
        });
        let given = field(&call, "opts");
        let mut opts = FetchWithRetryOptions {
            max_retries: opt_num(given, "maxRetries"),
            network_max_retries: opt_num(given, "networkMaxRetries"),
            network_max_delay_ms: opt_num(given, "networkMaxDelayMs"),
            base_delay_ms: opt_num(given, "baseDelayMs"),
            max_delay_ms: opt_num(given, "maxDelayMs"),
            return_final_response: flag(given, "returnFinalResponse"),
            caller_name: Some(text(&call, "provider")),
            ..FetchWithRetryOptions::default()
        };
        {
            let events = events.clone();
            opts.on_backoff = Some(Rc::new(move |info: BackoffInfo| {
                let limit = or_null(info.rate_limit, |limit| {
                    let mut headers = Object::new();
                    for (name, value) in &limit.headers {
                        headers.insert(name.as_str(), value.as_str());
                    }
                    object([
                        ("headers", Value::Object(headers)),
                        ("body", Value::String(limit.body.clone())),
                    ])
                });
                let more = vec![num(info.status), num(info.delay_ms), limit];
                event(&events, t0, id, "backoff", more);
            }));
        }
        if !is_undefined(field(&call, "retryOn")) {
            let wanted: Vec<f64> = items(field(&call, "retryOn"))
                .iter()
                .map(to_number)
                .collect();
            let events = events.clone();
            opts.is_retryable_status = Some(Rc::new(move |status, headers: &Headers| {
                let after = or_null(headers.get("retry-after"), s);
                event(&events, t0, id, "ask", vec![num(status), after]);
                wanted.contains(&status)
            }));
        }
        let mut init = RequestInit::default();
        let signal: AbortSignal = controller.signal().clone();
        match text(&call, "signalIn").as_str() {
            "opts" => opts.signal = Some(signal),
            "init" => init.signal = Some(signal),
            _ => {}
        }
        let abort = field(&call, "abort");
        if !is_undefined(abort) {
            let reason = abort_reason(field(abort, "reason"));
            let at = opt_num(abort, "at").unwrap();
            if at == 0.0 {
                controller.abort(reason);
            } else {
                let (events, controller) = (events.clone(), controller.clone());
                set_timeout(at, move || {
                    event(&events, t0, id, "abort", vec![]);
                    controller.abort(reason.clone());
                });
            }
        }

        open.set(open.get() + 1);
        let finish = {
            let (open, all_done, started) = (open.clone(), all_done.clone(), started.clone());
            move || {
                open.set(open.get() - 1);
                if open.get() == 0 && started.get() {
                    all_done.settle(());
                }
            }
        };
        let consume = text(&call, "consume");
        let consume_after = opt_num(&call, "consumeAfter").unwrap_or(0.0);
        let attempts_only = flag(&call, "attemptsOnly");
        let begin = {
            let (events, held) = (events.clone(), held.clone());
            move || {
                let url = "https://p.test/v1".to_owned();
                let send: Rc<dyn Fetch> = sender;
                let result = if attempts_only {
                    retry::retry_http_attempts(url, init, send, opts)
                } else {
                    start(retry::fetch_with_retry(send, url, init, opts))
                };
                start(async move {
                    match result.await {
                        Ok(res) => {
                            let more = vec![
                                num(res.status),
                                Value::Bool(res.ok()),
                                Value::Bool(res.body.is_some()),
                            ];
                            event(&events, t0, id, "resolved", more);
                            let eat = async move {
                                let done: Result<(), Thrown> = async {
                                    match consume.as_str() {
                                        "text" => {
                                            let got = res.text().await?;
                                            event(&events, t0, id, "text", vec![s(got)]);
                                        }
                                        "cancel" => {
                                            if let Some(body) = &res.body {
                                                body.cancel().await?;
                                            }
                                        }
                                        "one" => {
                                            let body = res.body.clone().ok_or_else(|| {
                                                Thrown::type_error(
                                                    "Cannot read properties of null (reading \
                                                     'getReader')",
                                                )
                                            })?;
                                            let read = body.read().await?;
                                            let more = vec![
                                                Value::Bool(read.is_none()),
                                                // `new TextDecoder().decode` cuts a byte order mark.
                                                or_null(read, |b| {
                                                    let b = b
                                                        .strip_prefix(b"\xef\xbb\xbf")
                                                        .unwrap_or(&b);
                                                    s(String::from_utf8_lossy(b))
                                                }),
                                            ];
                                            event(&events, t0, id, "chunk", more);
                                            held.borrow_mut().push(res.clone());
                                        }
                                        _ => held.borrow_mut().push(res.clone()),
                                    }
                                    event(&events, t0, id, "consumed", vec![]);
                                    Ok(())
                                }
                                .await;
                                if let Err(error) = done {
                                    event(&events, t0, id, "consume-failed", thrown_of(&error));
                                }
                                finish();
                            };
                            if consume_after != 0.0 {
                                set_timeout(consume_after, move || {
                                    start(eat);
                                });
                            } else {
                                eat.await;
                            }
                        }
                        Err(error) => {
                            event(&events, t0, id, "rejected", thrown_of(&error));
                            finish();
                        }
                    }
                });
            }
        };
        match opt_num(&call, "startAt") {
            Some(at) if at != 0.0 => {
                set_timeout(at, begin);
            }
            _ => begin(),
        }
        set_immediate().await;
    }
    started.set(true);
    if open.get() == 0 {
        all_done.settle(());
    }
    race(vec![all_done, start(async { sb_rt::idle().await })]).await;
    // As the recorder orders them: by time, then call.
    let mut events = events.borrow().clone();
    events.sort_by_key(|line| {
        let line = items(line);
        (to_number(&line[0]) as i64, to_number(&line[1]) as i64)
    });
    object([("events", array(events)), ("logs", log.since(&mark))])
}

// ── The proxy environment ──────────────────────────────────────────────────

fn route_fields(o: &mut Object, route: &proxy::EnvProxyRoute) {
    if let Some(v) = &route.https_proxy {
        o.insert("httpsProxy", v.as_str());
    }
    if let Some(v) = &route.http_proxy {
        o.insert("httpProxy", v.as_str());
    }
    o.insert("noProxy", route.no_proxy.as_str());
}

fn setup_value(setup: &EnvProxySetup) -> Value {
    let (kind, route, refused, reason) = match setup {
        EnvProxySetup::None => ("none", None, None, None),
        EnvProxySetup::Node => ("node", None, None, None),
        EnvProxySetup::Installed { route, refused } => {
            ("installed", Some(route), refused.as_ref(), None)
        }
        EnvProxySetup::Unrouted { route, refused } => {
            ("unrouted", Some(route), refused.as_ref(), None)
        }
        EnvProxySetup::Invalid { route, reason } => ("invalid", Some(route), None, Some(reason)),
    };
    // `{ ...route, kind }`: a route that set one aside names its kind last.
    let mut o = Object::new();
    if refused.is_none() {
        o.insert("kind", kind);
    }
    if let Some(route) = route {
        route_fields(&mut o, route);
    }
    if let Some(r) = refused {
        o.insert(
            "refused",
            object([
                ("variable", s(r.variable)),
                ("proxy", s(&r.proxy)),
                ("reason", s(&r.reason)),
            ]),
        );
    }
    if refused.is_some() {
        o.insert("kind", kind);
    }
    if let Some(reason) = reason {
        o.insert("reason", reason.as_str());
    }
    Value::Object(o)
}

fn setup_of(v: &Value) -> EnvProxySetup {
    let route = proxy::EnvProxyRoute {
        https_proxy: opt_text(v, "httpsProxy"),
        http_proxy: opt_text(v, "httpProxy"),
        no_proxy: text(v, "noProxy"),
    };
    let refused = field(v, "refused");
    let refused = (!is_undefined(refused)).then(|| proxy::RefusedProxy {
        variable: if text(refused, "variable") == "HTTP_PROXY" {
            "HTTP_PROXY"
        } else {
            "HTTPS_PROXY"
        },
        proxy: text(refused, "proxy"),
        reason: text(refused, "reason"),
    });
    match text(v, "kind").as_str() {
        "none" => EnvProxySetup::None,
        "node" => EnvProxySetup::Node,
        "installed" => EnvProxySetup::Installed { route, refused },
        "unrouted" => EnvProxySetup::Unrouted { route, refused },
        _ => EnvProxySetup::Invalid {
            route,
            reason: text(v, "reason"),
        },
    }
}

#[derive(Default)]
struct Lines(RefCell<Vec<Value>>);

impl Lines {
    fn push(&self, level: &str, message: &str, meta: Meta) {
        // The logger's own shape of the fields, read back from its ring.
        let logger = sb_log::get_logger().unwrap();
        logger.info(message, Some(meta)).unwrap();
        let entry = logger.ring_buffer().pop().unwrap();
        let meta = entry.meta.map_or(Value::Null, Value::Object);
        self.0
            .borrow_mut()
            .push(array(vec![s(level), s(message), meta]));
    }
}

impl proxy::ProxyLogger for Lines {
    fn info(&self, message: &str, meta: Meta) {
        self.push("info", message, meta);
    }

    fn warn(&self, message: &str, meta: Meta) {
        self.push("warn", message, meta);
    }
}

fn report(setup: &EnvProxySetup) -> Value {
    let lines = Lines::default();
    proxy::report_env_proxy(setup, &lines);
    array(lines.0.into_inner())
}

fn environment(spec: &Value) -> Value {
    let env: HashMap<String, String> = entries(field(spec, "env"))
        .into_iter()
        .map(|(k, v)| (k, v.as_str().unwrap().to_string_lossy()))
        .collect();
    let read = |name: &str| env.get(name).cloned();
    let settings = proxy::env_proxy_settings(&read);
    let installed = proxy::install_env_proxy(&read);
    proxy::reset_global_dispatcher();
    object([
        ("settings", setup_value(&settings)),
        ("installed", setup_value(&installed)),
        ("report", report(&installed)),
        (
            "agent",
            Value::Bool(proxy::env_proxy_agent(&read).is_some()),
        ),
    ])
}

// ── Media ──────────────────────────────────────────────────────────────────

type Trace = Rc<RefCell<Vec<Value>>>;

struct Agent(Trace);

impl DispatchAgent for Agent {
    fn close(&self) -> Task<Result<(), AppError>> {
        self.0.borrow_mut().push(array(vec![s("close")]));
        settled(Ok(()))
    }

    fn destroy(&self) -> Task<Result<(), AppError>> {
        self.0.borrow_mut().push(array(vec![s("destroy")]));
        settled(Ok(()))
    }
}

type Read = Result<Option<Vec<u8>>, Thrown>;

/// The stubbed response's stream; the request's signal errors it.
struct Stream {
    chunks: RefCell<VecDeque<Vec<u8>>>,
    error: Option<String>,
    stall: bool,
    broken: RefCell<Option<Thrown>>,
    waiting: RefCell<Option<Task<Read>>>,
}

impl BodyStream for Stream {
    fn read(&self) -> Task<Read> {
        if let Some(broken) = self.broken.borrow().clone() {
            return settled(Err(broken));
        }
        if let Some(chunk) = self.chunks.borrow_mut().pop_front() {
            return settled(Ok(Some(chunk)));
        }
        if let Some(error) = &self.error {
            return settled(Err(Thrown::type_error(error.as_str())));
        }
        if !self.stall {
            return settled(Ok(None));
        }
        let task = Task::pending();
        *self.waiting.borrow_mut() = Some(task.clone());
        task
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        self.chunks.borrow_mut().clear();
        settled(Ok(()))
    }
}

struct Transport {
    reply: Value,
    trace: Trace,
    t0: f64,
}

struct Unread(Body);

impl ResponseBody for Unread {
    fn cancel(&self) -> Task<Result<(), AppError>> {
        let cancelling = self.0.cancel();
        start(async move { cancelling.await.map_err(AppError::from) })
    }
}

impl PinnedTransport for Transport {
    fn agent(&self, _lookup: PinnedLookup) -> Rc<dyn DispatchAgent> {
        Rc::new(Agent(self.trace.clone()))
    }

    fn fetch(&self, url: &str, request: FetchRequest) -> Task<Result<FetchResponse, AppError>> {
        self.trace.borrow_mut().push(array(vec![
            s("fetch"),
            s(url),
            s(&request.method),
            Value::Object(request.headers.clone()),
            s(request.redirect),
            num(date_now() - self.t0),
        ]));
        let rejected = field(&self.reply, "reject");
        if !is_undefined(rejected) {
            return settled(Err(AppError::from(make_error(rejected))));
        }
        let signal = request.signal.unwrap();
        if flag(&self.reply, "hang") {
            let task: Task<Result<FetchResponse, AppError>> = Task::pending();
            let failing = task.clone();
            signal.add_listener(move |reason| {
                failing.settle(Err(AppError::from(Thrown::from_reason(reason))));
                Ok(())
            });
            return task;
        }
        let source = field(&self.reply, "body");
        let repeat = field(source, "repeat");
        let chunks: Option<VecDeque<Vec<u8>>> = if !is_undefined(repeat) {
            let size = opt_num(repeat, "size").unwrap() as usize;
            let times = opt_num(repeat, "times").unwrap() as usize;
            Some((0..times).map(|_| vec![0; size]).collect())
        } else if matches!(field(source, "chunks"), Value::Null) {
            None
        } else {
            Some(items(field(source, "chunks")).iter().map(bytes).collect())
        };
        let body: Option<Rc<dyn BodyStream>> = chunks.map(|chunks| {
            let stream = Rc::new(Stream {
                chunks: RefCell::new(chunks),
                error: opt_text(source, "error"),
                stall: flag(source, "stall"),
                broken: RefCell::default(),
                waiting: RefCell::default(),
            });
            let listening = Rc::downgrade(&stream);
            signal.add_listener(move |reason| {
                if let Some(stream) = listening.upgrade() {
                    let error = Thrown::from_reason(reason);
                    *stream.broken.borrow_mut() = Some(error.clone());
                    if let Some(waiting) = stream.waiting.borrow_mut().take() {
                        waiting.settle(Err(error));
                    }
                }
                Ok(())
            });
            stream as Rc<dyn BodyStream>
        });
        let headers = Headers::from_init(&pairs(field(&self.reply, "headers"))).unwrap();
        let response = Response::new(opt_num(&self.reply, "status").unwrap(), headers, body);
        let unread = response
            .body
            .clone()
            .map(|body| Rc::new(Unread(body)) as Rc<dyn ResponseBody>);
        settled(Ok(FetchResponse {
            status: response.status,
            headers: Rc::new(response.headers.clone()),
            body: unread,
            source: Some(Rc::new(response)),
        }))
    }
}

async fn download(log: Rc<Log>, spec: Value) -> Outcome {
    let t0 = date_now();
    let trace: Trace = Rc::default();
    let mark = log.mark();
    let dns: HashMap<String, Value> = entries(field(&spec, "dns")).into_iter().collect();
    let resolver: TargetResolver = {
        let trace = trace.clone();
        Rc::new(move |host: &str| {
            trace.borrow_mut().push(array(vec![s("lookup"), s(host)]));
            let failed = |code: &str| {
                let mut error = AppError::new(format!("getaddrinfo {code} {host}"));
                error.code = Some(code.to_owned());
                Err(error)
            };
            settled(match dns.get(host) {
                None => failed("ENOTFOUND"),
                Some(Value::Array(found)) => Ok(found
                    .iter()
                    .map(|a| ResolvedAddress {
                        address: text(a, "address"),
                        family: opt_num(a, "family").unwrap() as u8,
                    })
                    .collect()),
                Some(other) => failed(&text(other, "code")),
            })
        })
    };
    let net = media::MediaNet {
        transport: Rc::new(Transport {
            reply: field(&spec, "reply").clone(),
            trace: trace.clone(),
            t0,
        }),
        resolver: Some(resolver),
    };
    let given = field(&spec, "headers");
    let headers = (!is_undefined(given)).then(|| {
        entries(given)
            .into_iter()
            .map(|(k, v)| (k, v.as_str().unwrap().to_string_lossy()))
            .collect()
    });
    let got = start(media::download_media(net, text(&spec, "url"), headers)).await;
    match got {
        Err(error) => Outcome::error(error.name(), error.to_string()),
        Ok(got) => {
            let result = or_null(got, |m| {
                let data = if m.size < 32.0 {
                    array(m.data.iter().map(|b| num(f64::from(*b))).collect())
                } else {
                    Value::Null
                };
                array(vec![s(&m.mime_type), num(m.size), data])
            });
            Outcome::Ok(object([
                ("result", result),
                ("at", num(date_now() - t0)),
                ("trace", array(trace.borrow().clone())),
                ("logs", log.since(&mark)),
            ]))
        }
    }
}

// ── The cases ──────────────────────────────────────────────────────────────

fn isolated<T: Clone + 'static>(work: impl std::future::Future<Output = T> + 'static) -> T {
    run(async move {
        use_virtual_time();
        work.await
    })
    .unwrap()
}

fn run_case(log: &Rc<Log>, case: &Case) -> Outcome {
    let input = &case.input;
    let ok = Outcome::Ok;
    match case.op.as_str() {
        "format" => ok(s(retry::format_reset_duration(to_number(field(
            input, "ms",
        ))))),
        "parse_reset" => {
            ok(retry::parse_reset_duration_ms(&text(input, "text")).map_or(Value::Undefined, num))
        }
        "describe" => ok(Value::String(retry::describe_thrown(&make_error(input)))),
        "retry" => ok(isolated(scenario(log.clone(), input.clone()))),
        "env" => ok(environment(input)),
        "describe_proxy" => ok(s(proxy::describe_proxy(&text(input, "url")))),
        "report" => ok(report(&setup_of(field(input, "setup")))),
        "validate" => {
            let verdict = media::validate_media_attachment(
                opt_text(input, "mimeType").as_deref(),
                opt_num(input, "size"),
                &text(input, "type"),
            );
            let mut o = Object::new();
            o.insert("valid", verdict.valid);
            if let Some(reason) = verdict.reason {
                o.insert("reason", reason.as_str());
            }
            ok(Value::Object(o))
        }
        "magic" => {
            match media::validate_magic_bytes(&bytes(field(input, "data")), &text(input, "mime")) {
                Ok(valid) => ok(Value::Bool(valid)),
                Err(error) => Outcome::error(error.name(), error.to_string()),
            }
        }
        "mime" => {
            let mime = text(input, "mime");
            let source = media::to_base64_image_source(&[1, 2, 255, 0], &mime);
            ok(object([
                (
                    "normalized",
                    or_null(media::normalize_mime_type(Some(&mime)), s),
                ),
                ("vision", Value::Bool(media::is_vision_compatible(&mime))),
                ("kind", s(media::mime_to_attachment_type(Some(&mime)))),
                ("source", source_value(&source)),
            ]))
        }
        "safe" => ok(Value::Bool(media::is_url_safe_to_fetch(&text(
            input, "url",
        )))),
        "download" => isolated(download(log.clone(), input.clone())),
        other => panic!("no operation {other}"),
    }
}

fn source_value(source: &ImageSource) -> Value {
    match source {
        ImageSource::Base64 { media_type, data } => object([
            ("type", s("base64")),
            ("media_type", s(media_type)),
            ("data", s(data)),
        ]),
        ImageSource::Url { url } => object([("type", s("url")), ("url", s(url))]),
    }
}

#[test]
fn replays_the_recorded_cases() {
    let dir = TempDir::new().unwrap();
    let log_file = format!("{}/sb-net.log", dir.path());
    let logger = create_logger("debug", &log_file).unwrap();
    let log = Rc::new(Log {
        logger,
        marks: Cell::new(0),
    });
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-net");
    let mut files = vec![fixtures.join("cases.json"), fixtures.join("heldout.json")];
    if let Some(extra) = std::env::var_os("SB_NET_W2_NET_FIXTURE") {
        files.push(extra.into());
    }
    for file in files {
        if !sb_replay::exists(&file) {
            continue;
        }
        sb_replay::assert_replay(&file, |case| run_case(&log, case));
    }
}
