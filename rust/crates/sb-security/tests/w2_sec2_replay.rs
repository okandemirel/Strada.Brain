//! Cases recorded from the original by `rust/fixtures/sb-security/W2-SEC2/record.ts`:
//! `cases.json` while the port was written, `heldout.json` with another seed afterwards.
//! `SB_SECURITY_W2_SEC2_FIXTURE` replays one more file, for a differential run over many seeds.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::channels::web::instance_access::{InstanceFacts, InstanceRole};
use sb_contracts::tasks::types::TaskCommand;
use sb_js::json::{self, Object, Value};
use sb_js::whatwg_url::parse_url;
use sb_js::{JsString, to_lower_case};
use sb_log::node_fs::symlink;
use sb_replay::{Case, Outcome, TempDir, object, to_number};
use sb_rt::{Task, start};
use sb_security::channels::web::instance_access::{
    AccessDecision, AccessRequest, CommandAuthorization, INSTANCE_CONTROL_PROXY_PATHS,
    InstanceActor, InstanceResource, InstanceSurface, SETUP_WRITE_PROXY_PATHS, command_privilege,
    decide_instance_access, describe_access_model, instance_role_of, owner_only_proxy_routes,
    owner_only_proxy_surface, surface_policy,
};
use sb_security::channels::web::instance_authorization::{
    self as gate, HeaderValue, IncomingHttpHeaders, InstanceAuthorization, InstanceIdentityState,
    InstanceIdentityStoreView, ViewerResolution,
};
use sb_security::channels::web::web_identity_store::{
    IdentitySource, WebIdentity, WebIdentityStore,
};
use sb_security::security::browser_security::{
    self as browser, BrowserRateLimiter, BrowserSecurityConfig, BrowserSessionManager,
    DispatchAgent, FetchBody, FetchRequest, FetchResponse, FetchWithPolicyOptions, LookupAnswer,
    LookupOptions, PinnedLookup, PinnedTransport, ResolvedAddress, ResolvedTarget, ResponseBody,
    ResponseHeaders, TargetResolver, TargetUrl,
};
use sb_security::security::host_validation as host;
use sb_security::security::origin_validation as origin;
use sb_sqlite::{Db, DbError};

// ── Values ─────────────────────────────────────────────────────────────────

static UNDEFINED: Value = Value::Undefined;

fn s(text: impl AsRef<str>) -> Value {
    Value::String(JsString::from(text.as_ref()))
}

fn list<T>(items: impl IntoIterator<Item = T>, each: impl Fn(T) -> Value) -> Value {
    Value::Array(items.into_iter().map(each).collect())
}

fn strings<T: AsRef<str>>(items: impl IntoIterator<Item = T>) -> Value {
    list(items, s)
}

fn or_null<T>(value: Option<T>, each: impl Fn(T) -> Value) -> Value {
    value.map_or(Value::Null, each)
}

fn num(n: impl Into<f64>) -> Value {
    Value::Number(n.into())
}

/// An object of what is there: an absent property is not written.
fn some<const N: usize>(properties: [(&str, Option<Value>); N]) -> Value {
    Value::Object(
        properties
            .into_iter()
            .filter_map(|(k, v)| Some((k, v?)))
            .collect::<Object>(),
    )
}

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value.get(key).unwrap_or(&UNDEFINED)
}

/// A field the recorder wrote with a value: not absent, `undefined` or `null`.
fn given<'a>(input: &'a Value, key: &str) -> Option<&'a Value> {
    Some(field(input, key)).filter(|v| {
        !matches!(v, Value::Undefined | Value::Null)
            && !matches!(v.get("$js"), Some(Value::String(t)) if *t == "undefined")
    })
}

fn text(value: &Value) -> String {
    match value {
        Value::String(t) => t.to_string_lossy(),
        other => panic!("not text: {:?}", json::stringify(other)),
    }
}

fn t(input: &Value, key: &str) -> String {
    text(field(input, key))
}

fn opt_text(input: &Value, key: &str) -> Option<String> {
    given(input, key).map(text)
}

fn n(input: &Value, key: &str) -> f64 {
    to_number(field(input, key))
}

fn opt_n(input: &Value, key: &str) -> Option<f64> {
    given(input, key).map(to_number)
}

fn flag(input: &Value, key: &str) -> bool {
    matches!(field(input, key), Value::Bool(true))
}

fn items(value: &Value) -> &[Value] {
    match value {
        Value::Array(items) => items,
        _ => &[],
    }
}

fn texts(value: &Value) -> Vec<String> {
    items(value).iter().map(text).collect()
}

fn record(value: &Value) -> Object {
    match value {
        Value::Object(o) => o.clone(),
        _ => Object::new(),
    }
}

fn entries(object: &Object) -> Value {
    list(object.iter(), |(k, v)| {
        Value::Array(vec![Value::String(k.clone()), v.clone()])
    })
}

fn on_spine<T: Clone + 'static>(future: impl Future<Output = T> + 'static) -> T {
    sb_rt::run(future).expect("a runtime")
}

fn settled<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

// ── Logs ───────────────────────────────────────────────────────────────────

const MARK: &str = "-- case --";

fn mark() {
    sb_log::get_logger()
        .expect("a logger")
        .error(MARK, None)
        .expect("a line");
}

fn logged() -> Value {
    let ring = sb_log::get_logger().expect("a logger").ring_buffer();
    let from = ring
        .iter()
        .rposition(|e| e.message == MARK)
        .expect("the mark is still kept");
    list(ring.iter().skip(from + 1), |e| {
        let meta = e.meta.clone().map_or(Value::Null, Value::Object);
        Value::Array(vec![
            s(e.level.name()),
            Value::String(e.message.clone()),
            meta,
        ])
    })
}

// ── URLs, addresses, hosts ─────────────────────────────────────────────────

fn url_properties(input: &str, base: Option<&str>) -> Value {
    or_null(parse_url(input, base), |u| {
        object([
            ("href", s(u.href)),
            ("protocol", s(u.protocol)),
            ("hostname", s(u.hostname)),
            ("port", s(u.port)),
            ("host", s(u.host)),
            ("origin", s(u.origin)),
        ])
    })
}

fn config(input: &Value) -> BrowserSecurityConfig {
    let mut config = BrowserSecurityConfig::default();
    let set = |key: &str, field: &mut bool| {
        if let Some(Value::Bool(b)) = given(input, key) {
            *field = *b;
        }
    };
    set("blockLocalhost", &mut config.block_localhost);
    set("blockFileProtocol", &mut config.block_file_protocol);
    set("blockDataProtocol", &mut config.block_data_protocol);
    set(
        "blockJavascriptProtocol",
        &mut config.block_javascript_protocol,
    );
    if let Some(patterns) = given(input, "blockedUrlPatterns") {
        config.blocked_url_patterns = texts(patterns);
    }
    if let Some(patterns) = given(input, "allowedUrlPatterns") {
        config.allowed_url_patterns = texts(patterns);
    }
    config
}

fn defaults() -> Value {
    let c = BrowserSecurityConfig::default();
    object([
        ("allowedUrlPatterns", strings(&c.allowed_url_patterns)),
        ("blockedUrlPatterns", strings(&c.blocked_url_patterns)),
        ("blockLocalhost", c.block_localhost.into()),
        ("blockFileProtocol", c.block_file_protocol.into()),
        ("blockDataProtocol", c.block_data_protocol.into()),
        (
            "blockJavascriptProtocol",
            c.block_javascript_protocol.into(),
        ),
        ("maxNavigationTimeMs", num(c.max_navigation_time_ms)),
        ("maxScreenshotSizeMb", num(c.max_screenshot_size_mb)),
        ("maxDownloadSizeMb", num(c.max_download_size_mb)),
        ("maxConcurrentSessions", num(c.max_concurrent_sessions)),
        ("maxOperationsPerMinute", num(c.max_operations_per_minute)),
    ])
}

struct Written {
    status: u16,
    head: Object,
    body: String,
}

impl host::HostRefusalResponse for Written {
    fn write_head(&mut self, status: u16, headers: Object) {
        (self.status, self.head) = (status, headers);
    }

    fn end(&mut self, body: String) {
        self.body = body;
    }
}

fn origin_options(input: &Value) -> origin::OriginCheckOptions {
    let ports = |key| items(field(input, key)).iter().map(to_number).collect();
    origin::OriginCheckOptions {
        self_port: n(input, "selfPort"),
        extra_ports: ports("extraPorts"),
        allowed_hosts: texts(field(input, "allowedHosts")),
        trusted_origins: texts(field(input, "trustedOrigins")),
    }
}

// ── The resolved target ────────────────────────────────────────────────────

type Trace = Rc<RefCell<Vec<Value>>>;

fn push(trace: &Trace, event: impl IntoIterator<Item = Value>) {
    trace
        .borrow_mut()
        .push(Value::Array(event.into_iter().collect()));
}

fn addresses(value: &Value) -> Vec<ResolvedAddress> {
    items(value)
        .iter()
        .map(|a| ResolvedAddress {
            address: t(a, "address"),
            family: n(a, "family") as u8,
        })
        .collect()
}

fn shown_addresses(all: &[ResolvedAddress]) -> Value {
    list(all, |a| {
        object([("address", s(&a.address)), ("family", num(a.family))])
    })
}

fn scripted_resolver(script: Value, trace: Trace) -> TargetResolver {
    Rc::new(move |hostname| {
        push(&trace, [s("resolve"), s(hostname)]);
        settled(match given(&script, "error") {
            Some(message) => Err(AppError::new(text(message))),
            None => Ok(addresses(field(&script, "addresses"))),
        })
    })
}

async fn assert_case(input: Value) -> Value {
    let trace = Trace::default();
    let url = t(&input, "url");
    let parsed = flag(&input, "parsed").then(|| parse_url(&url, None).expect("parses"));
    let options = browser::PublicTargetOptions {
        resolver: Some(scripted_resolver(
            field(&input, "script").clone(),
            trace.clone(),
        )),
    };
    let target = start(async move {
        let target = match &parsed {
            Some(parsed) => TargetUrl::Parsed(parsed),
            None => TargetUrl::Text(&url),
        };
        browser::assert_public_target(target, options).await
    })
    .await;
    let trace = Value::Array(trace.borrow().clone());
    match target {
        Ok(target) => object([
            ("trace", trace),
            (
                "target",
                object([
                    ("href", s(&target.url.href)),
                    ("hostname", s(&target.hostname)),
                    ("addresses", shown_addresses(&target.addresses)),
                ]),
            ),
        ]),
        Err(e) => object([
            ("trace", trace),
            (
                "error",
                object([
                    ("name", s(browser::ForbiddenTargetError::NAME)),
                    ("message", s(&e.message)),
                    ("code", s(browser::ForbiddenTargetError::CODE)),
                    ("url", s(&e.url)),
                    ("address", or_null(e.address, s)),
                ]),
            ),
        ]),
    }
}

fn lookup_case(input: &Value) -> Value {
    let hostname = t(input, "hostname");
    let lookup = PinnedLookup::new(&ResolvedTarget {
        url: parse_url(&format!("http://{hostname}/"), None).expect("a URL"),
        hostname,
        addresses: addresses(field(input, "addresses")),
    });
    let options = field(input, "options");
    let family = given(options, "family").and_then(|f| match f {
        Value::Number(n) if *n == 4.0 || *n == 6.0 => Some(*n as u8),
        Value::String(s) if *s == "IPv4" => Some(4),
        Value::String(s) if *s == "IPv6" => Some(6),
        _ => None,
    });
    let all = flag(options, "all");
    match lookup.lookup(&t(input, "asked"), LookupOptions { family, all }) {
        Ok(LookupAnswer::All(found)) => object([("all", shown_addresses(&found))]),
        Ok(LookupAnswer::One(one)) => {
            object([("address", s(one.address)), ("family", num(one.family))])
        }
        Err(e) => object([("message", s(e.message)), ("code", or_null(e.code, s))]),
    }
}

// ── fetchWithPolicy ────────────────────────────────────────────────────────

struct Agent {
    id: usize,
    script: Value,
    trace: Trace,
}

impl DispatchAgent for Agent {
    fn close(&self) -> Task<Result<(), AppError>> {
        push(&self.trace, [s("close"), num(self.id as u32)]);
        match opt_text(&self.script, "close").as_deref() {
            Some("hang") => Task::pending(),
            Some("fail") => settled(Err(AppError::new("close failed"))),
            _ => settled(Ok(())),
        }
    }

    fn destroy(&self) -> Task<Result<(), AppError>> {
        push(&self.trace, [s("destroy"), num(self.id as u32)]);
        match opt_text(&self.script, "destroy").as_deref() {
            Some("fail") => settled(Err(AppError::new("destroy failed"))),
            _ => settled(Ok(())),
        }
    }
}

struct Headers {
    all: Vec<(String, String)>,
    getter: bool,
}

impl ResponseHeaders for Headers {
    fn get(&self, name: &str) -> Option<String> {
        let found: Vec<&str> = self
            .all
            .iter()
            .filter(|(k, _)| to_lower_case(k) == name)
            .map(|(_, v)| v.as_str())
            .collect();
        (!found.is_empty()).then(|| found.join(", "))
    }

    fn get_set_cookie(&self) -> Option<Vec<String>> {
        self.getter.then(|| {
            self.all
                .iter()
                .filter(|(k, _)| to_lower_case(k) == "set-cookie")
                .map(|(_, v)| v.clone())
                .collect()
        })
    }
}

struct Body {
    at: usize,
    throws: bool,
    trace: Trace,
}

impl ResponseBody for Body {
    fn cancel(&self) -> Task<Result<(), AppError>> {
        push(&self.trace, [s("cancel"), num(self.at as u32)]);
        settled(if self.throws {
            Err(AppError::new("locked"))
        } else {
            Ok(())
        })
    }
}

struct Transport {
    script: Value,
    trace: Trace,
    lookups: RefCell<Vec<PinnedLookup>>,
    agents: Cell<usize>,
    /// Which agent each request went through, by the order of creation.
    dispatchers: RefCell<Vec<(*const u8, usize)>>,
    served: Cell<usize>,
}

impl PinnedTransport for Transport {
    fn agent(&self, lookup: PinnedLookup) -> Rc<dyn DispatchAgent> {
        self.lookups.borrow_mut().push(lookup);
        let id = self.agents.get();
        self.agents.set(id + 1);
        push(&self.trace, [s("agent"), num(id as u32)]);
        let agent = Rc::new(Agent {
            id,
            script: items(field(&self.script, "agents"))
                .get(id)
                .cloned()
                .unwrap_or(Value::Undefined),
            trace: self.trace.clone(),
        });
        self.dispatchers
            .borrow_mut()
            .push((Rc::as_ptr(&agent).cast(), id));
        agent
    }

    fn fetch(&self, url: &str, init: FetchRequest) -> Task<Result<FetchResponse, AppError>> {
        let at = self.served.get();
        self.served.set(at + 1);
        let dispatcher = Rc::as_ptr(&init.dispatcher).cast::<u8>();
        let agent = self
            .dispatchers
            .borrow()
            .iter()
            .find(|(p, _)| *p == dispatcher)
            .map_or(usize::MAX, |(_, id)| *id);
        let body = match &init.body {
            None => Value::Null,
            Some(FetchBody::Text(text)) => s(text),
            Some(FetchBody::Bytes(bytes)) => s(String::from_utf8_lossy(bytes)),
        };
        push(
            &self.trace,
            [
                s("fetch"),
                s(url),
                object([
                    ("method", s(&init.method)),
                    ("headers", entries(&init.headers)),
                    ("body", body),
                    ("redirect", s(init.redirect)),
                    ("agent", num(agent as u32)),
                ]),
            ],
        );
        let spec = items(field(&self.script, "responses"))
            .get(at)
            .cloned()
            .unwrap_or_else(|| {
                object([
                    ("status", num(302)),
                    (
                        "headers",
                        Value::Array(vec![strings(["location", "/again"])]),
                    ),
                    ("body", Value::Null),
                    ("getter", true.into()),
                ])
            });
        if let Some(fail) = given(&spec, "fail") {
            return settled(Err(AppError::new(text(fail))));
        }
        let headers = items(field(&spec, "headers"))
            .iter()
            .map(|pair| {
                let pair = texts(pair);
                (pair[0].clone(), pair[1].clone())
            })
            .collect();
        let response_body = opt_text(&spec, "body").map(|kind| {
            Rc::new(Body {
                at,
                throws: kind == "throws",
                trace: self.trace.clone(),
            }) as Rc<dyn ResponseBody>
        });
        settled(Ok(FetchResponse {
            status: n(&spec, "status"),
            headers: Rc::new(Headers {
                all: headers,
                getter: flag(&spec, "getter"),
            }),
            body: response_body,
            source: None,
        }))
    }
}

fn throwing(at: usize, throw_at: f64, message: &str) -> Result<(), AppError> {
    if at as f64 == throw_at {
        Err(AppError::new(message))
    } else {
        Ok(())
    }
}

async fn fetch_case(input: Value) -> Value {
    let trace = Trace::default();
    let transport = Rc::new(Transport {
        script: input.clone(),
        trace: trace.clone(),
        lookups: RefCell::default(),
        agents: Cell::new(0),
        dispatchers: RefCell::default(),
        served: Cell::new(0),
    });
    let given_options = field(&input, "options");
    let resolver: TargetResolver = {
        let trace = trace.clone();
        Rc::new(move |hostname| {
            push(&trace, [s("resolve"), s(hostname)]);
            let address = match hostname {
                "public.example" => Some("93.184.216.34"),
                "cdn.example" => Some("151.101.1.1"),
                "internal.corp" => Some("10.0.0.5"),
                _ => None,
            };
            settled(match address {
                Some(address) => Ok(vec![ResolvedAddress {
                    address: address.to_owned(),
                    family: 4,
                }]),
                None => Err(AppError::new(format!("ENOTFOUND {hostname}"))),
            })
        })
    };
    let mut options = FetchWithPolicyOptions {
        method: opt_text(given_options, "method"),
        headers: given(given_options, "headers").map(record),
        body: opt_text(given_options, "body").map(FetchBody::Text),
        max_redirects: opt_n(given_options, "maxRedirects"),
        resolver: Some(resolver),
        ..FetchWithPolicyOptions::default()
    };
    if let Some(spec) = given(&input, "onHop") {
        let (trace, throw_at, count) = (trace.clone(), n(spec, "throwAt"), Cell::new(0));
        options.on_hop = Some(Rc::new(move |url| {
            push(&trace, [s("onHop"), s(url)]);
            count.set(count.get() + 1);
            throwing(count.get() - 1, throw_at, "hop refused")
        }));
    }
    if let Some(spec) = given(&input, "hopHeaders") {
        let (trace, spec, count) = (trace.clone(), spec.clone(), Cell::new(0));
        options.hop_headers = Some(Rc::new(move |url, hop| {
            push(
                &trace,
                [
                    s("hopHeaders"),
                    s(url),
                    s(hop.method),
                    num(hop.redirect_count),
                ],
            );
            let at = count.get();
            count.set(at + 1);
            let answer = items(field(&spec, "answers"))
                .get(at)
                .filter(|a| matches!(a, Value::Object(_)))
                .map(record);
            settled(throwing(at, n(&spec, "throwAt"), "jar broke").map(|()| answer))
        }));
    }
    if let Some(spec) = given(&input, "onSetCookie") {
        let (trace, throw_at, count) = (trace.clone(), n(spec, "throwAt"), Cell::new(0));
        options.on_set_cookie = Some(Rc::new(move |url, cookies| {
            push(&trace, [s("onSetCookie"), s(url), strings(cookies)]);
            count.set(count.get() + 1);
            settled(throwing(count.get() - 1, throw_at, "jar full"))
        }));
    }

    let ticking = Rc::new(Cell::new(flag(&input, "ticks")));
    let ticker = {
        let (trace, ticking) = (trace.clone(), ticking.clone());
        async move {
            let mut i = 0_u32;
            while ticking.get() && i < 200 {
                push(&trace, [s("tick"), num(i)]);
                sb_rt::yield_now().await;
                i += 1;
            }
        }
    };
    start(ticker);
    let mut out = Object::new();
    let url = t(&input, "url");
    let fetched = start(browser::fetch_with_policy(transport, url, options)).await;
    let mut result = None;
    let mut error = None;
    match fetched {
        Ok(fetched) => {
            push(&trace, [s("fetched")]);
            result = Some((s(&fetched.final_url), num(fetched.response.status)));
            for _ in 0..n(&input, "dispose") as usize {
                start(fetched.dispose.clone().dispose()).await;
                push(&trace, [s("disposed")]);
            }
        }
        Err(e) => {
            push(&trace, [s("threw")]);
            let name = match &e {
                browser::FetchError::Forbidden(_) => browser::ForbiddenTargetError::NAME.to_owned(),
                browser::FetchError::Thrown(e) => e.name.clone(),
            };
            error = Some(object([("name", s(name)), ("message", s(e.to_string()))]));
        }
    }
    ticking.set(false);
    out.insert("trace", Value::Array(trace.borrow().clone()));
    if let Some((final_url, status)) = result {
        out.insert("finalUrl", final_url);
        out.insert("status", status);
    }
    if let Some(error) = error {
        out.insert("error", error);
    }
    Value::Object(out)
}

// ── Limits ─────────────────────────────────────────────────────────────────

/// Lets the virtual clock run `ms` on: one timer holds less than 2^31 ms.
async fn pass(ms: f64) {
    let mut left = ms;
    while left > 0.0 {
        let step = left.min(1e9);
        sb_rt::sleep(step).await;
        left -= step;
    }
}

async fn limiter_case(input: Value) -> Value {
    sb_rt::use_virtual_time();
    let mut limiter = BrowserRateLimiter::new(Some(n(&input, "max")));
    let mut out = Vec::new();
    for step in items(field(&input, "steps")) {
        pass(n(step, "wait")).await;
        let session = t(step, "session");
        out.push(match t(step, "op").as_str() {
            "check" => {
                let d = limiter.check_limit(&session);
                some([
                    ("allowed", Some(d.allowed.into())),
                    ("retryAfterMs", d.retry_after_ms.map(num)),
                ])
            }
            "count" => num(limiter.get_operation_count(&session) as u32),
            _ => {
                limiter.reset_session(&session);
                Value::Null
            }
        });
    }
    limiter.dispose();
    Value::Array(out)
}

fn sessions_case(input: &Value) -> Value {
    mark();
    let mut manager = BrowserSessionManager::new(Some(n(input, "max"))).expect("a logger");
    let mut out = Vec::new();
    for step in items(field(input, "steps")) {
        let session = t(step, "session");
        out.push(match t(step, "op").as_str() {
            "acquire" => manager.acquire_session(&session).expect("a logger").into(),
            "release" => {
                manager.release_session(&session);
                Value::Null
            }
            "active" => manager.is_active(&session).into(),
            _ => num(manager.get_active_count() as u32),
        });
    }
    object([("out", Value::Array(out)), ("logged", logged())])
}

// ── The model ──────────────────────────────────────────────────────────────

fn surface(name: &str) -> InstanceSurface {
    *InstanceSurface::ALL
        .iter()
        .find(|s| s.as_str() == name)
        .expect("a surface")
}

fn role(name: &str) -> InstanceRole {
    [
        InstanceRole::Owner,
        InstanceRole::Guest,
        InstanceRole::Unidentified,
    ]
    .into_iter()
    .find(|r| r.as_str() == name)
    .expect("a role")
}

fn facts(value: &Value) -> InstanceFacts {
    InstanceFacts {
        shared: flag(value, "shared"),
        owner_profile_id: opt_text(value, "ownerProfileId"),
    }
}

fn resource(value: &Value) -> InstanceResource {
    InstanceResource {
        profile_id: opt_text(value, "profileId"),
        chat_id: opt_text(value, "chatId"),
    }
}

fn decision(d: &AccessDecision) -> Value {
    object([
        ("allowed", d.allowed.into()),
        ("code", s(d.code.as_str())),
        ("surface", s(d.surface.as_str())),
        ("reason", s(&d.reason)),
    ])
}

fn decide_case(input: &Value) -> Value {
    let actor = field(input, "actor");
    let resource = given(input, "resource").map(resource);
    let what = opt_text(input, "what");
    decision(&decide_instance_access(&AccessRequest {
        surface: surface(&t(input, "surface")),
        actor: &InstanceActor {
            profile_id: opt_text(actor, "profileId"),
            chat_id: opt_text(actor, "chatId"),
            role: role(&t(actor, "role")),
        },
        resource: resource.as_ref(),
        instance: &facts(field(input, "instance")),
        what: what.as_deref(),
    }))
}

fn policy_table() -> Value {
    Value::Object(
        InstanceSurface::ALL
            .iter()
            .map(|&surface| {
                let p = surface_policy(surface);
                let row = some([
                    ("scope", Some(s(p.scope.as_str()))),
                    (
                        "unattributedIsPublic",
                        Some(p.unattributed_is_public.into()),
                    ),
                    (
                        "unattributedIsInstanceTraffic",
                        p.unattributed_is_instance_traffic.then_some(true.into()),
                    ),
                    ("verb", Some(s(p.verb))),
                    ("owner", Some(s(p.owner))),
                    ("guest", Some(s(p.guest))),
                ]);
                (surface.as_str(), row)
            })
            .collect::<Object>(),
    )
}

fn command(name: &str) -> TaskCommand {
    TaskCommand::ALL
        .iter()
        .copied()
        .find(|c| c.as_str() == name)
        .expect("a command")
}

fn privilege(verdict: CommandAuthorization) -> Value {
    match verdict {
        CommandAuthorization::Open => object([("kind", s("open"))]),
        CommandAuthorization::OwnerOnly { surface } => {
            object([("kind", s("owner-only")), ("surface", s(surface.as_str()))])
        }
        CommandAuthorization::Task { task_id } => {
            object([("kind", s("task")), ("taskId", s(task_id))])
        }
    }
}

// ── The identity store ─────────────────────────────────────────────────────

/// The recorder's `randomUUID` and `randomBytes`: one counter for both.
#[derive(Clone, Default)]
struct Counter(Rc<Cell<u32>>);

impl Counter {
    fn next(&self) -> u32 {
        self.0.set(self.0.get() + 1);
        self.0.get()
    }
}

impl IdentitySource for Counter {
    fn random_uuid(&self) -> Result<String, DbError> {
        Ok(format!("00000000-0000-4000-8000-{:012}", self.next()))
    }

    fn random_token_bytes(&self) -> Result<[u8; 32], DbError> {
        Ok([self.next() as u8; 32])
    }
}

fn open_store(
    db: &Db,
    path: &str,
    abandoned_after: Option<f64>,
    ids: &Counter,
) -> Result<WebIdentityStore, DbError> {
    WebIdentityStore::with_source(
        db.clone(),
        Some(path),
        abandoned_after,
        Box::new(ids.clone()),
    )
}

fn db_error(e: &DbError) -> Outcome {
    Outcome::error(e.name(), e.message())
}

fn identity(i: WebIdentity) -> Value {
    object([
        ("profileId", s(i.profile_id)),
        ("profileToken", s(i.profile_token)),
    ])
}

/// Every table, with times written from the case's own start.
fn dump(db: &Db, path: &str, began: f64) -> Result<Value, DbError> {
    let handle = db.open(path)?;
    let out = db.with(&handle, move |c| {
        let cell = |v: &Value| match v {
            Value::Number(n) if *n > 1e11 => s(format!("+{}", n - began)),
            Value::Object(buffer) => {
                let bytes = items(buffer.get("data").unwrap_or(&UNDEFINED));
                s(bytes
                    .iter()
                    .map(|b| format!("{:02x}", to_number(b) as u8))
                    .collect::<String>())
            }
            other => other.clone(),
        };
        let rows = |sql: &str| -> Result<Value, DbError> {
            Ok(list(sb_sqlite::all(c, sql, &[])?, |row| {
                Value::Object(
                    row.iter()
                        .map(|(k, v)| (k.clone(), cell(v)))
                        .collect::<Object>(),
                )
            }))
        };
        Ok(object([
            (
                "schema",
                rows("SELECT type, name, sql FROM sqlite_master ORDER BY name")?,
            ),
            (
                "identities",
                rows("SELECT rowid, * FROM web_identities ORDER BY rowid")?,
            ),
            (
                "meta",
                rows("SELECT * FROM web_instance_meta ORDER BY key")?,
            ),
            (
                "tombstones",
                rows("SELECT * FROM web_identity_tombstones ORDER BY profile_id")?,
            ),
            (
                "mode",
                list(sb_sqlite::pragma(c, "journal_mode")?, Value::Object),
            ),
        ]))
    })?;
    db.close(&handle)?;
    Ok(out)
}

async fn store_case(db: Db, input: Value, folder: String) -> Result<Value, DbError> {
    sb_rt::use_virtual_time();
    let began = sb_rt::date_now();
    mark();
    let ids = Counter::default();
    let in_memory = flag(&input, "inMemory");
    let path = if in_memory {
        ":memory:".to_owned()
    } else {
        format!("{folder}/sub/web-identities.db")
    };
    if flag(&input, "legacy") {
        fs::create_dir_all(format!("{folder}/sub")).expect("a folder");
        let raw = db.open(&path)?;
        db.with(&raw, |c| {
            sb_sqlite::exec(c, "CREATE TABLE web_identities (profile_id TEXT PRIMARY KEY, token_hash BLOB NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL)")?;
            for id in ["legacy-b", "legacy-a"] {
                let five = num(5);
                sb_sqlite::run_bound(
                    c,
                    "INSERT INTO web_identities VALUES (?, ?, ?, ?)",
                    &[
                        sb_sqlite::Param::Value(&s(id)),
                        sb_sqlite::Param::Blob(&[0; 32]),
                        sb_sqlite::Param::Value(&five),
                        sb_sqlite::Param::Value(&five),
                    ],
                )?;
            }
            Ok(())
        })?;
        db.close(&raw)?;
    }
    let after = opt_n(&input, "abandonedAfter");
    let mut store = open_store(&db, &path, after, &ids)?;
    let mut tokens = vec![String::new(), "wrong".to_owned()];
    let mut out = Vec::new();
    for step in items(field(&input, "steps")) {
        pass(n(step, "wait")).await;
        let p = t(step, "profile");
        let now = sb_rt::date_now();
        out.push(match t(step, "op").as_str() {
            op @ ("issue" | "issueAnon") => {
                let issued = store.issue((op == "issue").then_some(p.as_str()))?;
                tokens.push(issued.profile_token.clone());
                identity(issued)
            }
            "claim" => or_null(store.claim_owner(&p)?, s),
            "reassign" => or_null(store.reassign_owner(&p)?, s),
            "owner" => or_null(store.owner_profile_id()?, s),
            "isOwner" => Value::Array(vec![
                store.is_owner(Some(&p))?.into(),
                store.is_owner(None)?.into(),
            ]),
            "count" => num(store.count()?),
            "has" => store.has(&p)?.into(),
            "verify" => {
                let len = tokens.len();
                let token = &tokens[(len - 1 + len - n(step, "token") as usize % len) % len];
                Value::Array(vec![
                    store.verify(&p, token)?.into(),
                    store.verify(&p, &format!(" {token} "))?.into(),
                ])
            }
            "seen" => {
                store.mark_seen(&p, None)?;
                Value::Null
            }
            "seenAt" => {
                store.mark_seen(&p, Some(now - 5.0 * 86_400_000.0))?;
                Value::Null
            }
            "messaged" => {
                store.mark_messaged(&p)?;
                Value::Null
            }
            "prune" => num(store.prune_abandoned(None)?),
            "pruneAt" => num(store.prune_abandoned(Some(now + 40.0 * 86_400_000.0))?),
            _ if in_memory => Value::Null,
            _ => {
                store.close()?;
                store = open_store(&db, &path, after, &ids)?;
                s("reopened")
            }
        });
    }
    let tables = if in_memory {
        Value::Null
    } else {
        dump(&db, &path, began)?
    };
    store.close()?;
    store.close()?;
    Ok(object([
        ("out", Value::Array(out)),
        ("tables", tables),
        ("logged", logged()),
    ]))
}

fn closed_store_case(db: &Db, op: &str) -> Result<Value, DbError> {
    let store = WebIdentityStore::new(db.clone(), None, None)?;
    store.close()?;
    Ok(match op {
        "issue" => identity(store.issue(Some("a"))?),
        "claim" => or_null(store.claim_owner("a")?, s),
        "reassign" => or_null(store.reassign_owner("a")?, s),
        "owner" => or_null(store.owner_profile_id()?, s),
        "count" => num(store.count()?),
        "has" => store.has("a")?.into(),
        "verify" => store.verify("a", "b")?.into(),
        "seen" => store.mark_seen("a", None).map(|()| Value::Null)?,
        "messaged" => store.mark_messaged("a").map(|()| Value::Null)?,
        _ => num(store.prune_abandoned(None)?),
    })
}

fn masked(value: &Value, folder: &str) -> Value {
    let text = json::stringify(value).expect("JSON");
    if !cfg!(windows) {
        return json::parse(&text.replace(folder, "$D")).expect("JSON");
    }
    // As JSON writes it, each `\` twice; the recording's separator is `/`.
    let text = text.replace("\\\\", "/");
    json::parse(&text.replace(&folder.replace('\\', "/"), "$D")).expect("JSON")
}

fn broken_store_case(db: &Db, fault: &str, folder: &str) -> Value {
    let file = format!("{folder}/x.db");
    let path = match fault {
        "garbage" => {
            fs::write(&file, "this is not a sqlite database").expect("a file");
            file
        }
        "directory" => {
            fs::create_dir(&file).expect("a folder");
            file
        }
        "file-parent" | "file-grandparent" => {
            fs::write(format!("{folder}/f"), "").expect("a file");
            if fault == "file-parent" {
                format!("{folder}/f/x.db")
            } else {
                format!("{folder}/f/sub/x.db")
            }
        }
        _ => {
            let raw = db.open(&file).expect("a database");
            db.with(&raw, |c| {
                sb_sqlite::exec(c, "CREATE VIEW web_instance_meta AS SELECT 1 AS key")
            })
            .expect("a view");
            db.close(&raw).expect("closed");
            file
        }
    };
    let out = match WebIdentityStore::new(db.clone(), Some(&path), None) {
        Ok(store) => {
            store.close().expect("closed");
            object([("opened", true.into())])
        }
        Err(e) => object([("name", s(e.name())), ("message", s(e.message()))]),
    };
    masked(&out, folder)
}

// ── authorizeInstanceRequest ───────────────────────────────────────────────

struct Scripted {
    script: Value,
    trace: Trace,
}

impl Scripted {
    fn fail(&self, at: &str) -> Result<(), AppError> {
        if opt_text(&self.script, "fail").as_deref() != Some(at) {
            return Ok(());
        }
        let mut error = AppError::new(if at == "owner" { "gone" } else { "malformed" });
        if at == "owner" {
            error.name = "TypeError".to_owned();
        }
        Err(error)
    }
}

impl InstanceIdentityStoreView for Scripted {
    fn verify(&self, id: &str, token: &str) -> Result<bool, AppError> {
        push(&self.trace, [s("verify"), s(id), s(token)]);
        self.fail("verify")?;
        Ok(field(&self.script, "pairs").get(id).map(text).as_deref() == Some(token))
    }

    fn owner_profile_id(&self) -> Result<Option<String>, AppError> {
        push(&self.trace, [s("ownerProfileId")]);
        self.fail("owner")?;
        Ok(opt_text(&self.script, "owner"))
    }

    fn has(&self, id: &str) -> Result<bool, AppError> {
        push(&self.trace, [s("has"), s(id)]);
        self.fail("has")?;
        Ok(field(&self.script, "pairs").get(id).is_some())
    }

    fn count(&self) -> Result<f64, AppError> {
        push(&self.trace, [s("count")]);
        self.fail("count")?;
        Ok(n(&self.script, "count"))
    }
}

fn request_headers(request: &Value) -> Option<IncomingHttpHeaders> {
    let Some(Value::Object(headers)) = given(request, "headers") else {
        return None;
    };
    Some(
        headers
            .iter()
            .map(|(k, v)| {
                let value = match v {
                    Value::Array(all) => HeaderValue::Many(all.iter().map(text).collect()),
                    one => HeaderValue::One(text(one)),
                };
                (k.to_string_lossy(), value)
            })
            .collect::<HashMap<_, _>>(),
    )
}

fn authorize(request: &Value) -> Value {
    let headers = request_headers(request);
    let resource = given(request, "resource").map(resource);
    match gate::authorize_instance_request(
        headers.as_ref(),
        surface(&t(request, "surface")),
        &t(request, "what"),
        resource.as_ref(),
    ) {
        InstanceAuthorization::Decision(d) => {
            object([("kind", s("decision")), ("decision", decision(&d))])
        }
        InstanceAuthorization::Unavailable { why } => {
            object([("kind", s("unavailable")), ("why", s(why))])
        }
    }
}

fn viewer(request: &Value) -> Value {
    match gate::verified_request_viewer(request_headers(request).as_ref()) {
        ViewerResolution::Viewer { viewer } => {
            some([("kind", Some(s("viewer"))), ("viewer", viewer.map(s))])
        }
        ViewerResolution::Unavailable { why } => {
            object([("kind", s("unavailable")), ("why", s(why))])
        }
    }
}

fn injected_case(input: &Value) -> Value {
    let trace = Trace::default();
    mark();
    gate::set_instance_identity_store(Some(Rc::new(Scripted {
        script: field(input, "script").clone(),
        trace: trace.clone(),
    })));
    let request = field(input, "request");
    let verdict = authorize(request);
    let viewer = viewer(request);
    gate::set_instance_identity_store(None);
    let trace = Value::Array(trace.borrow().clone());
    object([
        ("verdict", verdict),
        ("viewer", viewer),
        ("trace", trace),
        ("logged", logged()),
    ])
}

fn state() -> Value {
    let (kind, why) = match gate::instance_identity_state() {
        InstanceIdentityState::Store(_) => ("store", None),
        InstanceIdentityState::None { why } => ("none", Some(why)),
        InstanceIdentityState::Unavailable { why } => ("unavailable", Some(why)),
    };
    object([("kind", s(kind)), ("why", or_null(why, s))])
}

fn file_case(db: &Db, input: &Value, folder: &str) -> Value {
    let set_memory = |path: Option<String>| {
        gate::hooks::HOOKS.with(|h| h.borrow_mut().memory_db_path = path);
    };
    gate::set_instance_identity_store(None);
    let ids = Counter::default();
    let file = format!("{folder}/web-identities.db");
    let seed = |count: u32| {
        let store = open_store(db, &file, None, &ids).expect("a store");
        store.issue(Some("alice")).expect("an identity");
        if count > 1 {
            store.issue(Some("bob")).expect("an identity");
        }
        store.close().expect("closed");
    };
    let world = t(input, "world");
    let mut memory = Some(folder.to_owned());
    match world.as_str() {
        "no-config" => memory = None,
        "seeded" | "corrupted-after" | "deleted-after" => seed(2),
        "one" => seed(1),
        "garbage" => fs::write(&file, "this is not a sqlite database").expect("a file"),
        "loop" => symlink(&file, &file).expect("a link"),
        "file-dir" => {
            fs::write(format!("{folder}/f"), "").expect("a file");
            memory = Some(format!("{folder}/f"));
        }
        "empty-config-path" => memory = Some(format!("{folder}/nothing/here/")),
        _ => {}
    }
    set_memory(memory);
    mark();
    let mut out = vec![state()];
    for request in items(field(input, "requests")) {
        out.push(object([
            ("verdict", authorize(request)),
            ("viewer", viewer(request)),
        ]));
    }
    if world == "corrupted-after" || world == "deleted-after" {
        for suffix in ["", "-wal", "-shm"] {
            let path = format!("{file}{suffix}");
            if world == "corrupted-after" {
                fs::write(path, "this is not a sqlite database").expect("a file");
            } else {
                let _ = fs::remove_file(path);
            }
        }
        out.push(state());
        out.push(state());
    }
    gate::set_instance_identity_store(None);
    set_memory(None);
    masked(
        &object([("out", Value::Array(out)), ("logged", logged())]),
        folder,
    )
}

// ── The run ────────────────────────────────────────────────────────────────

struct World {
    db: Db,
    root: TempDir,
    folders: u32,
}

impl World {
    fn folder(&mut self) -> String {
        self.folders += 1;
        let dir = self.root.join(&format!("d{}", self.folders));
        fs::create_dir(&dir).expect("a folder");
        dir
    }

    fn run(&mut self, case: &Case) -> Result<Value, Outcome> {
        let input = &case.input;
        Ok(match case.op.as_str() {
            "url" => url_properties(&t(input, "input"), opt_text(input, "base").as_deref()),
            "address" => {
                let ip = t(input, "input");
                object([
                    ("v4", or_null(browser::parse_ipv4_literal(&ip), s)),
                    ("norm", or_null(browser::normalize_ip_literal(&ip), s)),
                    (
                        "reason",
                        or_null(browser::classify_forbidden_address(&ip), s),
                    ),
                    ("forbidden", browser::is_forbidden_address(&ip).into()),
                ])
            }
            "redirectStatus" => browser::is_redirect_status(n(input, "status")).into(),
            "validate" => {
                mark();
                let result = browser::validate_url_with_config(
                    &t(input, "url"),
                    &config(field(input, "config")),
                )
                .expect("a logger");
                let result = some([
                    ("valid", Some(result.valid.into())),
                    ("reason", result.reason.map(s)),
                ]);
                object([("result", result), ("logged", logged())])
            }
            "defaults" => defaults(),
            "hostHeader" => {
                let options = host::HostCheckOptions {
                    allowed_hosts: texts(field(input, "allowedHosts")),
                    trusted_origins: texts(field(input, "trustedOrigins")),
                };
                host::is_allowed_host_header(opt_text(input, "header").as_deref(), &options).into()
            }
            "resolveHosts" => {
                let env = record(field(input, "env"));
                strings(host::resolve_allowed_hosts(|key| env.get(key).map(text)))
            }
            "rejectHost" => {
                let mut written = Written {
                    status: 0,
                    head: Object::new(),
                    body: String::new(),
                };
                host::reject_disallowed_host(&mut written, record(field(input, "headers")));
                object([
                    ("status", num(written.status)),
                    ("head", entries(&written.head)),
                    ("body", s(written.body)),
                ])
            }
            "origin" => origin::is_allowed_origin(
                opt_text(input, "origin").as_deref(),
                &origin_options(field(input, "options")),
            )
            .into(),
            "normalizeOrigin" => or_null(origin::normalize_origin(&t(input, "value")), s),
            "assert" => {
                let input = input.clone();
                on_spine(async move { Rc::new(assert_case(input).await) })
                    .as_ref()
                    .clone()
            }
            "lookup" => lookup_case(input),
            "fetch" => {
                let input = input.clone();
                on_spine(async move {
                    sb_rt::use_virtual_time();
                    Rc::new(fetch_case(input).await)
                })
                .as_ref()
                .clone()
            }
            "stripCredentialHeaders" => {
                let headers: Object = items(field(input, "headers"))
                    .iter()
                    .map(|pair| (text(&items(pair)[0]), items(pair)[1].clone()))
                    .collect();
                entries(&browser::strip_credential_headers(&headers))
            }
            "constants" => Value::Array(vec![
                num(browser::POLICY_MAX_REDIRECTS),
                num(browser::AGENT_CLOSE_GRACE_MS),
                strings(browser::CROSS_ORIGIN_STRIPPED_HEADERS),
                s(host::HTTP_ALLOWED_HOSTS_ENV),
            ]),
            "limiter" => {
                let input = input.clone();
                on_spine(async move { Rc::new(limiter_case(input).await) })
                    .as_ref()
                    .clone()
            }
            "sessions" => sessions_case(input),
            "decide" => decide_case(input),
            "roleOf" => {
                let mut asked = Vec::new();
                let role = instance_role_of(
                    opt_text(input, "profileId").as_deref(),
                    &facts(field(input, "facts")),
                    |candidate| {
                        asked.push(candidate.to_owned());
                        candidate != "stranger"
                    },
                );
                object([("role", s(role.as_str())), ("asked", strings(asked))])
            }
            "policy" => policy_table(),
            "model" => list(describe_access_model(), |row| {
                object([
                    ("surface", s(row.surface.as_str())),
                    ("scope", s(row.scope.as_str())),
                    ("owner", s(row.owner)),
                    ("guest", s(row.guest)),
                ])
            }),
            "lists" => object([
                ("setup", strings(SETUP_WRITE_PROXY_PATHS)),
                ("control", strings(INSTANCE_CONTROL_PROXY_PATHS)),
                (
                    "routes",
                    list(owner_only_proxy_routes(), |route| {
                        Value::Array(vec![
                            Value::String(JsString::from_units(route.pattern.source())),
                            s(route.surface.as_str()),
                        ])
                    }),
                ),
            ]),
            "command" => privilege(command_privilege(
                command(&t(input, "command")),
                &texts(field(input, "args")),
            )),
            "proxy" => or_null(owner_only_proxy_surface(&t(input, "path")), |found| {
                s(found.as_str())
            }),
            "store" => {
                let (db, input, folder) = (self.db.clone(), input.clone(), self.folder());
                on_spine(async move { Rc::new(store_case(db, input, folder).await) })
                    .as_ref()
                    .clone()
                    .map_err(|e| db_error(&e))?
            }
            "closedStore" => {
                closed_store_case(&self.db, &t(input, "op")).map_err(|e| db_error(&e))?
            }
            "brokenStore" => {
                let folder = self.folder();
                broken_store_case(&self.db, &t(input, "fault"), &folder)
            }
            "authorizeInjected" => injected_case(input),
            "authorizeFile" => {
                let folder = self.folder();
                file_case(&self.db, input, &folder)
            }
            other => panic!("unknown op {other}"),
        })
    }
}

fn replay(path: &Path) {
    let mut world = World {
        db: Db::spawn().expect("a database thread"),
        root: TempDir::new().expect("a temporary folder"),
        folders: 0,
    };
    let mut run = |case: &Case| match world.run(case) {
        Ok(value) => Outcome::Ok(value),
        Err(thrown) => thrown,
    };
    if !cfg!(windows) {
        sb_replay::assert_replay(path, run);
        return;
    }
    // Left out on Windows: the worlds that overwrite or delete the database while it is open,
    // which Windows allows neither. Listed in sb-proc/RECORD-W10-WIN1.md.
    let mut cases = sb_replay::load_here(path).expect("the fixture");
    // The recording's folder and separators, read as the actual side is: the operations that run
    // in a folder of their own.
    for case in cases
        .iter_mut()
        .filter(|case| ["brokenStore", "authorizeFile"].contains(&case.op.as_str()))
    {
        case.expect = match &case.expect {
            Outcome::Ok(value) => Outcome::Ok(masked(value, "\u{1}")),
            Outcome::Err { name, message } => {
                Outcome::error(name.clone(), message.replace('\\', "/"))
            }
        };
    }
    cases.retain(|case| {
        !matches!(
            case.input.get("world").map(text).as_deref(),
            Some("corrupted-after" | "deleted-after")
        )
    });
    let report = sb_replay::replay(&cases, &mut run);
    assert!(report.failed == 0, "{}: {report}", path.display());
}

#[test]
fn recorded_cases_of_w2_sec2_replay_equal() {
    let log = TempDir::new().expect("a temporary folder");
    sb_log::create_logger("debug", &log.join("sb-security.log")).expect("a logger");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-security/W2-SEC2");
    if let Some(one) = std::env::var_os("SB_SECURITY_W2_SEC2_FIXTURE") {
        replay(Path::new(&one));
        return;
    }
    replay(&fixtures.join("cases.json"));
    let heldout = fixtures.join("heldout.json");
    if sb_replay::exists(&heldout) {
        replay(&heldout);
    }
}
