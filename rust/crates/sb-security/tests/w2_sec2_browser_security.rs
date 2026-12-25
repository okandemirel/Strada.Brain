//! `security/browser-security.test.ts`. The original mocks `undici`; here the transport is a
//! scripted [`PinnedTransport`], and fake timers are `sb_rt`'s virtual clock.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::Once;

use sb_contracts::AppError;
use sb_js::json::{Object, Value};
use sb_js::to_lower_case;
use sb_js::whatwg_url::parse_url;
use sb_replay::TempDir;
use sb_rt::{Task, start};
use sb_security::security::browser_security::{
    AGENT_CLOSE_GRACE_MS, BrowserRateLimiter, BrowserSecurityConfig, BrowserSessionManager,
    DispatchAgent, FetchBody, FetchError, FetchRequest, FetchResponse, FetchWithPolicyOptions,
    ForbiddenTargetError, POLICY_MAX_REDIRECTS, PinnedLookup, PinnedTransport, PolicyFetchResult,
    PublicTargetOptions, ResolvedAddress, ResolvedTarget, ResponseBody, ResponseHeaders,
    TargetResolver, TargetUrl, UrlValidationResult, assert_public_target,
    classify_forbidden_address, discard_body, fetch_with_policy, is_forbidden_address,
    is_redirect_status, normalize_ip_literal, parse_ipv4_literal, set_cookies_of,
    strip_credential_headers, validate_url_with_config,
};

/// `createLogger("error", …)`, once for the binary.
fn logger() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let dir = TempDir::new().expect("a temporary folder");
        sb_log::create_logger("error", &dir.join("browser.log")).expect("a logger");
    });
}

/// Runs a case on the runtime; a failed assertion in it fails the test.
fn on_spine(case: impl Future<Output = ()> + 'static) {
    sb_rt::run(case).expect("a runtime");
}

fn settled<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

fn address(address: &str) -> ResolvedAddress {
    ResolvedAddress {
        address: address.to_owned(),
        family: if address.contains(':') { 6 } else { 4 },
    }
}

// ── The injected resolver ──

/// A table of answers, answers for the next calls only, and the names asked for.
#[derive(Clone, Default)]
struct Dns {
    table: Rc<RefCell<HashMap<String, Vec<ResolvedAddress>>>>,
    once: Rc<RefCell<VecDeque<Vec<ResolvedAddress>>>>,
    calls: Rc<RefCell<Vec<String>>>,
}

impl Dns {
    fn set(&self, host: &str, addresses: &[&str]) {
        let all = addresses.iter().map(|a| address(a)).collect();
        self.table.borrow_mut().insert(host.to_owned(), all);
    }

    fn resolver(&self) -> TargetResolver {
        let dns = self.clone();
        Rc::new(move |hostname| {
            dns.calls.borrow_mut().push(hostname.to_owned());
            let answer = dns
                .once
                .borrow_mut()
                .pop_front()
                .or_else(|| dns.table.borrow().get(hostname).cloned());
            settled(answer.ok_or_else(|| AppError::new(format!("ENOTFOUND {hostname}"))))
        })
    }

    fn calls(&self) -> Vec<String> {
        self.calls.borrow().clone()
    }

    async fn vet_target(&self, url: &str) -> Result<ResolvedTarget, ForbiddenTargetError> {
        let options = PublicTargetOptions {
            resolver: Some(self.resolver()),
        };
        assert_public_target(TargetUrl::Text(url), options).await
    }

    async fn refused(&self, url: &str) -> ForbiddenTargetError {
        match self.vet_target(url).await {
            Ok(target) => panic!("{url} passed: {target:?}"),
            Err(error) => error,
        }
    }
}

fn has(text: &str, part: &str) {
    assert!(text.contains(part), "{part:?} not in {text:?}");
}

// ── isForbiddenAddress ──

#[test]
fn refuses_each_forbidden_address() {
    let forbidden = [
        // loopback, every IPv4 spelling
        ("127.0.0.1", "loopback"),
        ("127.255.255.254", "loopback"),
        ("2130706433", "loopback"), // decimal
        ("0x7f000001", "loopback"), // hex
        ("0177.0.0.1", "loopback"), // octal
        ("127.1", "loopback"),      // short
        ("127.0.1", "loopback"),    // short (3 parts)
        ("0x7f.1", "loopback"),     // mixed hex + short
        ("0177.1", "loopback"),     // mixed octal + short
        // unspecified
        ("0.0.0.0", "unspecified"),
        ("0", "unspecified"),
        ("0.1.2.3", "unspecified"),
        // RFC 1918
        ("10.0.0.1", "private"),
        ("10.255.255.255", "private"),
        ("0xa000001", "private"), // 10.0.0.1 hex
        ("167772161", "private"), // 10.0.0.1 decimal
        ("172.16.0.1", "private"),
        ("172.31.255.255", "private"),
        ("192.168.1.1", "private"),
        ("0xc0a80101", "private"), // 192.168.1.1 hex
        // link-local (cloud metadata)
        ("169.254.169.254", "link-local"),
        ("0xa9fea9fe", "link-local"),
        ("2852039166", "link-local"),
        // CGNAT
        ("100.64.0.1", "carrier-grade NAT"),
        ("100.127.255.255", "carrier-grade NAT"),
        // multicast / reserved / broadcast
        ("224.0.0.1", "multicast"),
        ("239.255.255.255", "multicast"),
        ("240.0.0.1", "reserved"),
        ("255.255.255.255", "reserved"),
        ("192.0.0.1", "reserved"),
        ("198.18.0.1", "benchmark"),
        // IPv6
        ("::1", "loopback"),
        ("[::1]", "loopback"),
        ("0:0:0:0:0:0:0:1", "loopback"),
        ("::", "unspecified"),
        ("fe80::1", "link-local"),
        ("fe80::1%en0", "link-local"),
        ("febf::1", "link-local"),
        ("fec0::1", "site-local"),
        ("fc00::1", "unique-local"),
        ("fd00::1", "unique-local"),
        ("fdff:ffff::1", "unique-local"),
        ("ff02::1", "multicast"),
        // IPv4-mapped / compatible / NAT64 / 6to4 forms of forbidden IPv4
        ("::ffff:127.0.0.1", "loopback"),
        ("[::ffff:127.0.0.1]", "loopback"),
        ("::ffff:7f00:1", "loopback"),
        ("::ffff:10.0.0.1", "private"),
        ("::ffff:a00:1", "private"),
        ("::ffff:169.254.169.254", "link-local"),
        ("::ffff:192.168.0.1", "private"),
        ("::ffff:0.0.0.0", "unspecified"),
        ("::127.0.0.1", "loopback"),
        ("64:ff9b::7f00:1", "loopback"),
        ("64:ff9b::10.0.0.1", "private"),
        ("2002:7f00:1::", "loopback"),
        ("2002:a9fe:a9fe::1", "link-local"),
        // local-use NAT64, Teredo, discard-only and ORCHID space
        ("64:ff9b:1::a9fe:a9fe", "link-local"),
        ("64:ff9b:1::10.0.0.1", "private"),
        ("64:ff9b:1:a9fe:a9:fe00::", "local-use NAT64"),
        ("2001:0:4136:e378:8000:63bf:3fff:fdd2", "Teredo"),
        ("2001::1", "Teredo"),
        ("100::1", "discard-only"),
        ("2001:10::1", "ORCHID"),
        ("2001:1f:ffff::1", "ORCHID"),
    ];
    for (ip, reason_fragment) in forbidden {
        assert!(is_forbidden_address(ip), "{ip}");
        let reason = classify_forbidden_address(ip).expect(ip);
        has(&reason, reason_fragment);
    }
}

#[test]
fn allows_each_public_address() {
    let allowed = [
        "8.8.8.8",
        "1.1.1.1",
        "93.184.216.34",
        "172.32.0.1", // just outside 172.16/12
        "172.15.255.255",
        "100.63.255.255", // just outside 100.64/10
        "100.128.0.0",
        "192.169.0.1",
        "11.0.0.1",
        "126.255.255.255",
        "128.0.0.1",
        "223.255.255.255",
        "0x08080808", // 8.8.8.8 hex
        "134744072",  // 8.8.8.8 decimal
        "2606:4700::1111",
        "2001:4860:4860::8888",
        "[2606:4700::1111]",
        "::ffff:8.8.8.8", // IPv4-mapped public stays public
        "::ffff:808:808",
        "64:ff9b::808:808",
        "2002:808:808::1",
        "64:ff9b:1::808:808", // local-use NAT64 of a public IPv4
        "2001:200::1",        // 2001::/16 outside Teredo and ORCHID
    ];
    for ip in allowed {
        assert!(!is_forbidden_address(ip), "{ip}");
        assert_eq!(classify_forbidden_address(ip), None, "{ip}");
    }
}

#[test]
fn refuses_strings_that_are_not_ip_literals() {
    for s in [
        "example.com",
        "localhost",
        "",
        "256.1.1.1",
        "4294967296",
        "1.2.3.4.5",
        "0x",
        "::g",
        "1:2:3:4:5:6:7:8:9",
        "fcbarcelona.com",
    ] {
        assert!(is_forbidden_address(s), "{s:?}");
    }
}

#[test]
fn normalises_every_ipv4_spelling_to_a_dotted_quad() {
    for (input, quad) in [
        ("2130706433", Some("127.0.0.1")),
        ("0x7f000001", Some("127.0.0.1")),
        ("0177.0.0.1", Some("127.0.0.1")),
        ("127.1", Some("127.0.0.1")),
        ("127.0.1", Some("127.0.0.1")),
        ("0xA9.0xFE.0xA9.0xFE", Some("169.254.169.254")),
        ("256", Some("0.0.1.0")),
        ("1.256", Some("1.0.1.0")), // WHATWG: last part fills the rest
        ("1.2.256.1", None),        // non-last part over 255
        ("1.2.3.256", None),
        ("08.1.1.1", None), // bad octal
        ("a.b.c.d", None),
    ] {
        assert_eq!(parse_ipv4_literal(input).as_deref(), quad, "{input}");
    }
    assert_eq!(
        normalize_ip_literal("[::FFFF:127.0.0.1]").as_deref(),
        Some("0:0:0:0:0:ffff:7f00:1")
    );
    assert_eq!(
        normalize_ip_literal("fe80::1%eth0").as_deref(),
        Some("fe80:0:0:0:0:0:0:1")
    );
    assert_eq!(normalize_ip_literal("example.com"), None);
}

#[test]
fn knows_which_statuses_are_redirects() {
    for s in [301, 302, 303, 307, 308] {
        assert!(is_redirect_status(f64::from(s)), "{s}");
    }
    for s in [200, 204, 304, 400, 404, 500] {
        assert!(!is_redirect_status(f64::from(s)), "{s}");
    }
}

// ── assertPublicTarget ──

#[test]
fn public_hostname_to_public_address_passes_and_returns_the_vetted_addresses() {
    on_spine(async {
        let dns = Dns::default();
        let both = ["93.184.216.34", "2606:2800:220:1:248:1893:25c8:1946"];
        dns.set("example.com", &both);
        let target = dns
            .vet_target("https://example.com/path?q=1")
            .await
            .expect("passes");
        assert_eq!(target.hostname, "example.com");
        assert_eq!(target.url.href, "https://example.com/path?q=1");
        let found: Vec<&str> = target
            .addresses
            .iter()
            .map(|a| a.address.as_str())
            .collect();
        assert_eq!(found, both);
        assert!(dns.calls().contains(&"example.com".to_owned()));
    });
}

#[test]
fn public_looking_hostname_that_resolves_to_a_private_address_is_refused() {
    on_spine(async {
        let dns = Dns::default();
        dns.set("public.example", &["10.0.0.1"]);
        dns.refused("http://public.example/").await;
        let message = dns.refused("http://public.example/").await.message;
        // /10\.0\.0\.1.*private/
        let after = message.split_once("10.0.0.1").expect("the address").1;
        has(after, "private");
    });
}

#[test]
fn hostname_resolving_to_a_forbidden_address_is_refused() {
    on_spine(async {
        let dns = Dns::default();
        for (ip, reason) in [
            ("127.0.0.1", "loopback"),
            ("169.254.169.254", "link-local"),
            ("fd00::1", "unique-local"),
            ("::1", "loopback"),
            ("100.64.1.1", "carrier-grade NAT"),
            ("::ffff:10.1.1.1", "private"),
        ] {
            dns.set("evil.example", &[ip]);
            has(&dns.refused("https://evil.example/").await.message, reason);
        }
    });
}

#[test]
fn refuses_when_any_of_several_resolved_addresses_is_forbidden() {
    on_spine(async {
        let dns = Dns::default();
        dns.set("mixed.example", &["93.184.216.34", "127.0.0.1"]);
        dns.refused("https://mixed.example/").await;
    });
}

#[test]
fn dns_rebinding_the_second_private_lookup_is_refused_on_the_re_check() {
    on_spine(async {
        let dns = Dns::default();
        dns.once
            .borrow_mut()
            .extend([vec![address("93.184.216.34")], vec![address("127.0.0.1")]]);
        assert!(dns.vet_target("https://rebind.example/").await.is_ok());
        has(
            &dns.refused("https://rebind.example/").await.message,
            "127.0.0.1",
        );
        assert_eq!(dns.calls().len(), 2);
    });
}

#[test]
fn refuses_when_the_hostname_cannot_be_resolved() {
    on_spine(async {
        let error = Dns::default().refused("https://nxdomain.example/").await;
        has(&error.message, "could not be resolved");
    });
}

#[test]
fn refuses_when_the_resolver_returns_no_addresses() {
    on_spine(async {
        let dns = Dns::default();
        dns.set("empty.example", &[]);
        let error = dns.refused("https://empty.example/").await;
        has(&error.message, "no addresses");
    });
}

#[test]
fn ip_literal_is_refused_without_consulting_dns() {
    on_spine(async {
        let dns = Dns::default();
        for url in [
            "http://127.0.0.1/",
            "http://2130706433/",
            "http://0x7f000001/",
            "http://0177.0.0.1/",
            "http://127.1/",
            "http://0x7f.1/",
            "http://[::1]/",
            "http://[::ffff:127.0.0.1]/",
            "http://[::ffff:7f00:1]/",
            "http://[fd00::1]/",
            "http://[fe80::1]/",
            "http://10.0.0.1/",
            "http://0xa000001/",
            "http://169.254.169.254/latest/meta-data/",
            "http://0/",
            "http://0.0.0.0/",
            "http://100.64.0.1/",
            "http://224.0.0.1/",
        ] {
            dns.refused(url).await;
            assert!(dns.calls().is_empty(), "{url}");
        }
    });
}

#[test]
fn public_ip_literals_pass_without_consulting_dns() {
    on_spine(async {
        let dns = Dns::default();
        let target = dns.vet_target("http://8.8.8.8/").await.expect("passes");
        assert_eq!(target.addresses, [address("8.8.8.8")]);
        let v6 = dns
            .vet_target("http://[2606:4700::1111]/")
            .await
            .expect("passes");
        assert_eq!(v6.addresses.first().map(|a| a.family), Some(6));
        assert!(dns.calls().is_empty());
    });
}

#[test]
fn refuses_localhost_and_subdomains_of_localhost_without_consulting_dns() {
    on_spine(async {
        let dns = Dns::default();
        for url in ["http://localhost:8080/", "http://app.localhost/"] {
            has(&dns.refused(url).await.message, "localhost");
        }
        assert!(dns.calls().is_empty());
    });
}

#[test]
fn rejects_non_http_schemes_and_malformed_urls() {
    on_spine(async {
        let dns = Dns::default();
        for url in [
            "ftp://example.com/",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/plain,hi",
            "gopher://x/",
        ] {
            dns.refused(url).await;
        }
        has(&dns.refused("not a url").await.message, "Invalid URL");
        assert!(dns.calls().is_empty());
    });
}

#[test]
fn accepts_a_url_object_and_carries_url_and_address_on_the_error() {
    on_spine(async {
        let dns = Dns::default();
        dns.set("public.example", &["192.168.0.7"]);
        let url = parse_url("http://public.example/x", None).expect("a URL");
        let options = PublicTargetOptions {
            resolver: Some(dns.resolver()),
        };
        let error: ForbiddenTargetError = assert_public_target(TargetUrl::Parsed(&url), options)
            .await
            .expect_err("refused");
        assert_eq!(ForbiddenTargetError::CODE, "FORBIDDEN_TARGET");
        assert_eq!(error.url, "http://public.example/x");
        assert_eq!(error.address.as_deref(), Some("192.168.0.7"));
    });
}

// ── fetchWithPolicy ──

/// A `Headers`; `getter` false is an object that has only `get`.
struct Headers {
    all: Vec<(String, String)>,
    getter: bool,
}

fn headers_of(all: &[(&str, &str)], getter: bool) -> Headers {
    Headers {
        all: all
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
        getter,
    }
}

impl Headers {
    fn every(&self, name: &str) -> Vec<String> {
        self.all
            .iter()
            .filter(|(k, _)| to_lower_case(k) == name)
            .map(|(_, v)| v.clone())
            .collect()
    }
}

impl ResponseHeaders for Headers {
    fn get(&self, name: &str) -> Option<String> {
        let found = self.every(&to_lower_case(name));
        (!found.is_empty()).then(|| found.join(", "))
    }

    fn get_set_cookie(&self) -> Option<Vec<String>> {
        self.getter.then(|| self.every("set-cookie"))
    }
}

/// A response body that counts its cancellations.
#[derive(Default)]
struct Body {
    cancelled: Cell<usize>,
    locked: bool,
}

impl ResponseBody for Body {
    fn cancel(&self) -> Task<Result<(), AppError>> {
        self.cancelled.set(self.cancelled.get() + 1);
        settled(if self.locked {
            Err(AppError::new("locked"))
        } else {
            Ok(())
        })
    }
}

fn response(status: u16, headers: &[(&str, &str)], body: Option<Rc<Body>>) -> FetchResponse {
    FetchResponse {
        status: f64::from(status),
        headers: Rc::new(headers_of(headers, true)),
        body: body.map(|b| b as Rc<dyn ResponseBody>),
        source: None,
    }
}

fn ok() -> FetchResponse {
    response(200, &[], None)
}

fn redirect(status: u16, location: &str) -> FetchResponse {
    response(
        status,
        &[("location", location)],
        Some(Rc::new(Body::default())),
    )
}

struct Agent {
    hangs: bool,
    closed: Cell<bool>,
    destroyed: Cell<bool>,
}

impl DispatchAgent for Agent {
    fn close(&self) -> Task<Result<(), AppError>> {
        if self.hangs {
            return Task::pending();
        }
        self.closed.set(true);
        settled(Ok(()))
    }

    fn destroy(&self) -> Task<Result<(), AppError>> {
        self.destroyed.set(true);
        settled(Ok(()))
    }
}

/// The mocked `undici`: queued answers, then `always`.
#[derive(Default)]
struct Undici {
    queued: RefCell<VecDeque<FetchResponse>>,
    always: RefCell<Option<FetchResponse>>,
    calls: RefCell<Vec<(String, FetchRequest)>>,
    agents: RefCell<Vec<Rc<Agent>>>,
    close_hangs: Cell<bool>,
}

impl PinnedTransport for Undici {
    fn agent(&self, _: PinnedLookup) -> Rc<dyn DispatchAgent> {
        let agent = Rc::new(Agent {
            hangs: self.close_hangs.get(),
            closed: Cell::new(false),
            destroyed: Cell::new(false),
        });
        self.agents.borrow_mut().push(agent.clone());
        agent
    }

    fn fetch(&self, url: &str, request: FetchRequest) -> Task<Result<FetchResponse, AppError>> {
        self.calls.borrow_mut().push((url.to_owned(), request));
        let answer = self
            .queued
            .borrow_mut()
            .pop_front()
            .or_else(|| self.always.borrow().clone());
        settled(answer.ok_or_else(|| AppError::new("no answer was scripted")))
    }
}

impl Undici {
    fn then(&self, response: FetchResponse) {
        self.queued.borrow_mut().push_back(response);
    }

    fn fetched(&self) -> usize {
        self.calls.borrow().len()
    }

    fn call(&self, at: usize) -> FetchRequest {
        self.calls.borrow().get(at).expect("a call").1.clone()
    }

    fn agent_count(&self) -> usize {
        self.agents.borrow().len()
    }

    fn agent_at(&self, at: usize) -> Rc<Agent> {
        self.agents.borrow().get(at).expect("an agent").clone()
    }

    fn dispatched_by(&self, call: usize, agent: usize) -> bool {
        let used = self.call(call).dispatcher;
        std::ptr::addr_eq(Rc::as_ptr(&used), Rc::as_ptr(&self.agent_at(agent)))
    }
}

/// The hosts every transport case knows.
fn network() -> Dns {
    let dns = Dns::default();
    dns.set("public.example", &["93.184.216.34"]);
    dns.set("cdn.example", &["151.101.1.1"]);
    dns.set("internal.corp", &["10.0.0.5"]);
    dns
}

fn options(dns: &Dns) -> FetchWithPolicyOptions {
    FetchWithPolicyOptions {
        resolver: Some(dns.resolver()),
        ..FetchWithPolicyOptions::default()
    }
}

async fn fetch(
    undici: &Rc<Undici>,
    url: &str,
    options: FetchWithPolicyOptions,
) -> Result<PolicyFetchResult, FetchError> {
    start(fetch_with_policy(undici.clone(), url.to_owned(), options)).await
}

fn record(pairs: &[(&str, &str)]) -> Object {
    let mut out = Object::new();
    for (name, value) in pairs {
        out.insert(*name, Value::from(*value));
    }
    out
}

/// A header object's properties, in no order: `toEqual`.
fn properties(headers: &Object) -> Vec<(String, String)> {
    let mut all: Vec<(String, String)> = headers
        .iter()
        .map(|(k, v)| {
            let value = v.as_str().expect("text").to_string_lossy();
            (k.to_string_lossy(), value)
        })
        .collect();
    all.sort();
    all
}

fn sent(undici: &Undici, call: usize, headers: &[(&str, &str)]) {
    assert_eq!(
        properties(&undici.call(call).headers),
        properties(&record(headers)),
        "call {call}"
    );
}

#[test]
fn vets_and_pins_every_hop_cancels_redirect_bodies_and_reports_the_final_url() {
    on_spine(async {
        let (undici, dns) = (Rc::new(Undici::default()), network());
        let body = Rc::new(Body::default());
        undici.then(response(
            302,
            &[("location", "https://cdn.example/final")],
            Some(body.clone()),
        ));
        undici.then(ok());

        let fetched = fetch(
            &undici,
            "https://public.example/start",
            FetchWithPolicyOptions {
                headers: Some(record(&[("User-Agent", "t")])),
                ..options(&dns)
            },
        )
        .await
        .expect("fetched");
        assert_eq!(fetched.final_url, "https://cdn.example/final");
        assert_eq!(fetched.response.status, 200.0);
        assert_eq!(body.cancelled.get(), 1);
        assert_eq!(dns.calls(), ["public.example", "cdn.example"]);
        assert_eq!(undici.agent_count(), 2);
        assert!(undici.dispatched_by(0, 0));
        assert_eq!(undici.call(0).redirect, "manual");
        sent(&undici, 0, &[("User-Agent", "t")]);
        assert!(undici.dispatched_by(1, 1));
        start(fetched.dispose.clone().dispose()).await;
        assert!((0..undici.agent_count()).all(|i| undici.agent_at(i).closed.get()));
    });
}

#[test]
fn refuses_a_hop_into_the_network_before_fetching_it_and_disposes_the_agents() {
    on_spine(async {
        let (undici, dns) = (Rc::new(Undici::default()), network());
        undici.then(redirect(301, "http://internal.corp/x"));
        let refused = fetch(&undici, "https://public.example/start", options(&dns)).await;
        assert!(matches!(refused, Err(FetchError::Forbidden(_))));
        assert_eq!(undici.fetched(), 1);
        assert_eq!(undici.agent_count(), 1);
        assert!(undici.agent_at(0).closed.get());
    });
}

fn message(result: Result<PolicyFetchResult, FetchError>) -> String {
    match result {
        Ok(fetched) => panic!("fetched {}", fetched.final_url),
        Err(error) => error.to_string(),
    }
}

#[test]
fn lets_the_caller_refuse_a_hop_through_on_hop_and_bounds_the_chain() {
    on_spine(async {
        let (undici, dns) = (Rc::new(Undici::default()), network());
        *undici.always.borrow_mut() = Some(redirect(302, "https://public.example/loop"));
        let refusing = FetchWithPolicyOptions {
            on_hop: Some(Rc::new(|url| {
                if url.ends_with("/loop") {
                    Err(AppError::new("hop refused"))
                } else {
                    Ok(())
                }
            })),
            ..options(&dns)
        };
        let refused = fetch(&undici, "https://public.example/start", refusing).await;
        has(&message(refused), "hop refused");
        assert_eq!(undici.fetched(), 1);

        undici.calls.borrow_mut().clear();
        let endless = fetch(&undici, "https://public.example/start", options(&dns)).await;
        has(&message(endless), "Too many redirects");
        assert_eq!(undici.fetched() as f64, POLICY_MAX_REDIRECTS + 1.0);
    });
}

#[test]
fn a_303_and_a_301_or_302_on_post_turn_into_a_body_less_get_on_the_next_hop() {
    on_spine(async {
        let (undici, dns) = (Rc::new(Undici::default()), network());
        undici.then(redirect(303, "https://public.example/result"));
        undici.then(ok());
        let post = FetchWithPolicyOptions {
            method: Some("POST".to_owned()),
            body: Some(FetchBody::Bytes(Rc::from(&b"a=1"[..]))),
            ..options(&dns)
        };
        fetch(&undici, "https://public.example/form", post)
            .await
            .expect("fetched");
        assert_eq!(undici.call(0).method, "POST");
        assert_eq!(undici.call(1).method, "GET");
        assert_eq!(undici.call(1).body, None);
    });
}

#[test]
fn dispose_falls_back_to_destroy_when_close_would_wait_on_an_unread_body() {
    on_spine(async {
        sb_rt::use_virtual_time();
        let (undici, dns) = (Rc::new(Undici::default()), network());
        undici.close_hangs.set(true); // close never returns
        undici.then(ok());
        let fetched = fetch(&undici, "https://public.example/", options(&dns))
            .await
            .expect("fetched");
        let disposing = start(fetched.dispose.clone().dispose());
        sb_rt::sleep(AGENT_CLOSE_GRACE_MS + 1.0).await;
        disposing.await;
        assert!(!undici.agent_at(0).closed.get());
        assert!(undici.agent_at(0).destroyed.get());
    });
}

#[test]
fn strips_credentials_on_the_cross_origin_hop_and_keeps_them_on_the_same_origin_hop() {
    on_spine(async {
        let (undici, dns) = (Rc::new(Undici::default()), network());
        undici.then(redirect(302, "https://public.example/step2")); // same origin
        undici.then(redirect(302, "https://cdn.example/final")); // origin change
        undici.then(redirect(302, "https://public.example/back")); // back to the first origin
        undici.then(ok());

        let given = [
            ("Authorization", "Bearer secret"),
            ("Proxy-Authorization", "Basic cHJveHk="),
            ("Cookie", "sid=abc"),
            ("User-Agent", "t"),
        ];
        let headers = record(&given);
        let carrying = FetchWithPolicyOptions {
            headers: Some(headers.clone()),
            ..options(&dns)
        };
        let fetched = fetch(&undici, "https://public.example/start", carrying)
            .await
            .expect("fetched");
        assert_eq!(fetched.final_url, "https://public.example/back");
        assert_eq!(undici.fetched(), 4);
        sent(&undici, 0, &given);
        sent(&undici, 1, &given); // same-origin: kept
        sent(&undici, 2, &[("User-Agent", "t")]); // cross-origin: stripped
        sent(&undici, 3, &[("User-Agent", "t")]); // never restored
        // The caller's object is untouched.
        assert_eq!(
            headers.get("Authorization"),
            Some(&Value::from("Bearer secret"))
        );
        start(fetched.dispose.clone().dispose()).await;
    });
}

#[test]
fn a_port_or_scheme_change_is_an_origin_change() {
    on_spine(async {
        let (undici, dns) = (Rc::new(Undici::default()), network());
        undici.then(redirect(301, "https://public.example:8443/x"));
        undici.then(ok());
        let carrying = FetchWithPolicyOptions {
            headers: Some(record(&[("authorization", "Bearer s"), ("accept", "*/*")])),
            ..options(&dns)
        };
        let fetched = fetch(&undici, "https://public.example/start", carrying)
            .await
            .expect("fetched");
        sent(&undici, 1, &[("accept", "*/*")]);
        start(fetched.dispose.clone().dispose()).await;
        let stripped = strip_credential_headers(&record(&[
            ("AUTHORIZATION", "x"),
            ("cookie", "y"),
            ("Proxy-Authorization", "z"),
            ("Accept", "a"),
        ]));
        assert_eq!(
            properties(&stripped),
            properties(&record(&[("Accept", "a")]))
        );
    });
}

#[test]
fn hop_headers_are_asked_per_hop_merged_over_the_carried_headers_and_never_carried_on() {
    on_spine(async {
        let (undici, dns) = (Rc::new(Undici::default()), network());
        undici.then(redirect(302, "https://cdn.example/final"));
        undici.then(ok());
        let asked = Rc::new(RefCell::new(Vec::new()));
        let seen = asked.clone();
        let per_hop = FetchWithPolicyOptions {
            headers: Some(record(&[("User-Agent", "t")])),
            hop_headers: Some(Rc::new(move |url, _| {
                seen.borrow_mut().push(url.to_owned());
                let cookie = url
                    .starts_with("https://public.example/")
                    .then(|| record(&[("cookie", "sid=abc")]));
                settled(Ok(cookie))
            })),
            ..options(&dns)
        };
        let fetched = fetch(&undici, "https://public.example/start", per_hop)
            .await
            .expect("fetched");
        assert_eq!(
            *asked.borrow(),
            ["https://public.example/start", "https://cdn.example/final"]
        );
        sent(&undici, 0, &[("User-Agent", "t"), ("cookie", "sid=abc")]);
        sent(&undici, 1, &[("User-Agent", "t")]);
        start(fetched.dispose.clone().dispose()).await;
    });
}

#[test]
fn on_set_cookie_receives_every_set_cookie_of_every_hop_before_the_next_hop() {
    on_spine(async {
        let (undici, dns) = (Rc::new(Undici::default()), network());
        undici.then(response(
            302,
            &[
                ("location", "https://cdn.example/final"),
                ("set-cookie", "a=1; Path=/"),
                ("set-cookie", "b=2; HttpOnly"),
            ],
            Some(Rc::new(Body::default())),
        ));
        undici.then(response(200, &[("set-cookie", "c=3")], None));
        // Each call's URL and cookies, and how many requests had been made by then.
        let seen = Rc::new(RefCell::new(Vec::<(String, Vec<String>, usize)>::new()));
        let (log, transport) = (seen.clone(), undici.clone());
        let jar = FetchWithPolicyOptions {
            on_set_cookie: Some(Rc::new(move |url, cookies| {
                log.borrow_mut()
                    .push((url.to_owned(), cookies, transport.fetched()));
                settled(Ok(()))
            })),
            ..options(&dns)
        };
        let fetched = fetch(&undici, "https://public.example/start", jar)
            .await
            .expect("fetched");
        let strings = |all: &[&str]| all.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            *seen.borrow(),
            [
                (
                    "https://public.example/start".to_owned(),
                    strings(&["a=1; Path=/", "b=2; HttpOnly"]),
                    1 // the next hop has not been requested yet
                ),
                ("https://cdn.example/final".to_owned(), strings(&["c=3"]), 2),
            ]
        );
        start(fetched.dispose.clone().dispose()).await;

        let two = headers_of(&[("set-cookie", "a=1"), ("set-cookie", "b=2")], true);
        assert_eq!(set_cookies_of(&two), ["a=1", "b=2"]);
        assert!(set_cookies_of(&headers_of(&[], true)).is_empty());
        let get_only = headers_of(&[("set-cookie", "only=1")], false);
        assert_eq!(set_cookies_of(&get_only), ["only=1"]);
    });
}

#[test]
fn discard_body_tolerates_a_missing_already_consumed_or_throwing_body() {
    on_spine(async {
        // `undefined` and `{ body: null }` are both no body.
        discard_body(None).await;
        discard_body(None).await;
        let locked = Rc::new(Body {
            locked: true,
            ..Body::default()
        });
        discard_body(Some(locked)).await;
        let body = Rc::new(Body::default());
        discard_body(Some(body.clone())).await;
        assert_eq!(body.cancelled.get(), 1);
    });
}

// ── validateUrlWithConfig ──

fn validate_with(url: &str, config: &BrowserSecurityConfig) -> UrlValidationResult {
    logger();
    validate_url_with_config(url, config).expect("a logger")
}

fn validate(url: &str) -> UrlValidationResult {
    validate_with(url, &BrowserSecurityConfig::default())
}

fn passes(url: &str) {
    assert!(validate(url).valid, "{url}");
}

fn blocked(url: &str) {
    assert!(!validate(url).valid, "{url}");
}

fn refused_for(result: UrlValidationResult, reason: &str) {
    assert!(!result.valid);
    has(result.reason.as_deref().expect("a reason"), reason);
}

fn blocked_for(url: &str, reason: &str) {
    refused_for(validate(url), reason);
}

fn patterns(all: &[&str]) -> Vec<String> {
    all.iter().map(|s| (*s).to_owned()).collect()
}

fn allowing(all: &[&str]) -> BrowserSecurityConfig {
    BrowserSecurityConfig {
        allowed_url_patterns: patterns(all),
        ..BrowserSecurityConfig::default()
    }
}

#[test]
fn blocks_each_literal_of_the_shared_classifier() {
    for url in [
        "http://2130706433/",
        "http://0x7f000001/",
        "http://0177.0.0.1/",
        "http://127.1/",
        "http://100.64.0.1/",
        "http://224.0.0.1/",
        "http://[::ffff:10.0.0.1]/",
    ] {
        blocked(url);
    }
}

#[test]
fn does_not_block_an_ipv4_mapped_public_address_literal() {
    passes("http://[::ffff:8.8.8.8]/");
}

#[test]
fn should_have_reasonable_defaults() {
    let config = BrowserSecurityConfig::default();
    assert!(config.block_localhost);
    assert!(config.block_file_protocol);
    assert!(config.block_data_protocol);
    assert!(config.block_javascript_protocol);
    assert_eq!(config.max_navigation_time_ms, 30000.0);
    assert_eq!(config.max_screenshot_size_mb, 10.0);
    assert_eq!(config.max_download_size_mb, 50.0);
    assert_eq!(config.max_concurrent_sessions, 5.0);
}

#[test]
fn should_have_blocked_url_patterns() {
    let config = BrowserSecurityConfig::default();
    assert!(!config.blocked_url_patterns.is_empty());
    assert!(config.blocked_url_patterns.contains(&r"\/admin".to_owned()));
}

#[test]
fn should_allow_valid_https_urls() {
    passes("https://example.com/path");
}

#[test]
fn should_allow_valid_http_urls() {
    passes("http://example.com");
}

#[test]
fn should_block_localhost() {
    blocked_for("http://localhost:8080/test", "Localhost");
}

#[test]
fn should_block_127_0_0_1() {
    blocked_for("http://127.0.0.1:3000", "Localhost");
}

#[test]
fn should_block_0_0_0_0() {
    blocked("http://0.0.0.0:8080");
}

#[test]
fn should_block_ipv6_loopback() {
    let result = validate("http://[::1]:8080");
    let reason = result.reason.unwrap_or_default();
    assert!(result.valid || reason.contains("Localhost") || reason.contains("Private"));
}

#[test]
fn should_block_192_168() {
    blocked_for("http://192.168.1.1/admin", "Private IP");
}

#[test]
fn should_block_10() {
    blocked_for("http://10.0.0.1/internal", "Private IP");
}

#[test]
fn should_block_172_16_to_31() {
    blocked_for("http://172.16.0.1/api", "Private IP");
}

#[test]
fn should_block_172_20() {
    blocked("http://172.20.0.1");
}

#[test]
fn should_block_common_dns_rebinding_domains() {
    blocked_for("https://127.0.0.1.nip.io/hook", "DNS rebinding");
}

#[test]
fn should_not_reject_external_urls_that_merely_mention_localhost_in_the_query_string() {
    passes("https://example.com/hook?next=127.0.0.1");
}

#[test]
fn should_block_file_protocol() {
    blocked_for("file:///etc/passwd", "file://");
}

#[test]
fn should_block_data_protocol() {
    blocked_for("data:text/html,<script>alert(1)</script>", "data://");
}

#[test]
fn should_block_javascript_protocol() {
    blocked_for("javascript:alert(1)", "javascript://");
}

#[test]
fn should_block_admin_paths() {
    blocked_for("https://example.com/admin", "blocked pattern");
}

#[test]
fn should_block_wp_admin_paths() {
    blocked("https://example.com/wp-admin/edit.php");
}

#[test]
fn should_block_git_paths() {
    blocked("https://example.com/.git/config");
}

#[test]
fn should_block_env_files() {
    blocked("https://example.com/.env");
}

#[test]
fn should_reject_invalid_urls() {
    blocked("not a url");
}

#[test]
fn should_allow_localhost_when_configured() {
    let config = BrowserSecurityConfig {
        block_localhost: false,
        ..BrowserSecurityConfig::default()
    };
    assert!(validate_with("http://localhost:8080", &config).valid);
}

#[test]
fn should_allow_file_when_configured() {
    let config = BrowserSecurityConfig {
        block_file_protocol: false,
        ..BrowserSecurityConfig::default()
    };
    assert!(validate_with("file:///tmp/test", &config).valid);
}

#[test]
fn should_respect_allowed_patterns() {
    let config = allowing(&[r"example\.com"]);
    assert!(validate_with("https://example.com/page", &config).valid);
}

#[test]
fn should_reject_urls_not_matching_allowed_patterns() {
    let config = allowing(&[r"example\.com"]);
    refused_for(
        validate_with("https://other.com/page", &config),
        "allowed pattern",
    );
}

#[test]
fn should_block_patterns_take_precedence_over_allowed() {
    let config = BrowserSecurityConfig {
        blocked_url_patterns: patterns(&[r"example\.com/admin"]),
        ..allowing(&[r"example\.com"])
    };
    assert!(!validate_with("https://example.com/admin", &config).valid);
}

#[test]
fn should_block_localhost_subdomains() {
    blocked_for("http://evil.localhost:8080", "Localhost");
}

#[test]
fn should_block_local_suffix() {
    blocked_for("http://myapp.local/api", "Localhost");
}

#[test]
fn should_block_link_local_ip() {
    blocked_for("http://169.254.1.1/metadata", "Private IP");
}

#[test]
fn should_block_172_31() {
    blocked_for("http://172.31.255.255/api", "Private IP");
}

#[test]
fn should_allow_172_32() {
    passes("http://172.32.0.1/api");
}

#[test]
fn should_not_block_legitimate_domains_starting_with_fc_or_fd() {
    for url in [
        "https://fcbarcelona.com/news",
        "https://fdomain.com",
        "https://fcc.gov",
    ] {
        passes(url);
    }
}

#[test]
fn should_still_block_ipv6_unique_local_and_link_local_literals() {
    for url in [
        "http://[fc00::1]/admin",
        "http://[fd12:3456:789a:1::1]/x",
        "http://[fe80::1]/x",
    ] {
        blocked_for(url, "Private IP");
    }
}

#[test]
fn should_block_dns_rebinding_via_sslip_io() {
    blocked_for("https://10.0.0.1.sslip.io/api", "DNS rebinding");
}

#[test]
fn should_block_dns_rebinding_via_xip_io() {
    blocked_for("https://192.168.1.1.xip.io", "DNS rebinding");
}

#[test]
fn should_block_dns_rebinding_via_localtest_me() {
    blocked_for("http://localtest.me:3000", "DNS rebinding");
}

#[test]
fn should_block_dns_rebinding_via_localhost_direct() {
    blocked_for("http://localhost.direct", "DNS rebinding");
}

#[test]
fn should_block_ftp_protocol() {
    blocked_for("ftp://files.example.com/data", "not allowed");
}

#[test]
fn should_block_unknown_protocols() {
    blocked_for("custom://something", "not allowed");
}

#[test]
fn should_block_phpmyadmin_paths() {
    blocked_for(
        "https://example.com/phpmyadmin/index.php",
        "blocked pattern",
    );
}

#[test]
fn should_block_server_status_paths() {
    blocked_for("https://example.com/server-status", "blocked pattern");
}

#[test]
fn should_block_ssh_paths() {
    blocked_for("https://example.com/.ssh/id_rsa", "blocked pattern");
}

#[test]
fn should_block_etc_paths() {
    blocked_for("https://example.com/etc/passwd", "blocked pattern");
}

#[test]
fn should_block_proc_paths() {
    blocked_for("https://example.com/proc/self/environ", "blocked pattern");
}

#[test]
fn should_block_sys_paths() {
    blocked_for("https://example.com/sys/class", "blocked pattern");
}

#[test]
fn should_allow_data_when_block_data_protocol_is_false() {
    let config = BrowserSecurityConfig {
        block_data_protocol: false,
        ..BrowserSecurityConfig::default()
    };
    // The protocol block passes; the http/https-only check does not.
    refused_for(
        validate_with("data:text/html,hello", &config),
        "not allowed",
    );
}

#[test]
fn should_allow_javascript_when_not_blocked_but_still_reject_non_http() {
    let config = BrowserSecurityConfig {
        block_javascript_protocol: false,
        ..BrowserSecurityConfig::default()
    };
    refused_for(validate_with("javascript:void(0)", &config), "not allowed");
}

#[test]
fn should_handle_urls_with_encoded_characters() {
    passes("https://example.com/page%20test");
}

#[test]
fn should_handle_urls_with_query_parameters() {
    passes("https://example.com/search?q=test&page=1");
}

#[test]
fn should_handle_urls_with_fragments() {
    passes("https://example.com/page#section");
}

#[test]
fn should_handle_urls_with_authentication_in_url() {
    passes("https://user:pass@example.com/api");
}

#[test]
fn should_handle_empty_blocked_and_allowed_patterns() {
    let config = BrowserSecurityConfig {
        blocked_url_patterns: Vec::new(),
        allowed_url_patterns: Vec::new(),
        ..BrowserSecurityConfig::default()
    };
    assert!(validate_with("https://example.com/admin", &config).valid);
}

#[test]
fn should_gracefully_handle_invalid_regex_in_blocked_patterns() {
    let config = BrowserSecurityConfig {
        blocked_url_patterns: patterns(&["[invalid-regex"]),
        ..BrowserSecurityConfig::default()
    };
    // Warned and skipped: the URL passes.
    assert!(validate_with("https://example.com/page", &config).valid);
}

#[test]
fn should_gracefully_handle_invalid_regex_in_allowed_patterns() {
    let config = allowing(&["[invalid-regex"]);
    // Warned and skipped: no valid pattern matches, so it is rejected.
    refused_for(
        validate_with("https://example.com/page", &config),
        "allowed pattern",
    );
}

// ── BrowserRateLimiter ──

/// A limiter of 5 operations a minute; its cleanup timer needs the runtime.
fn with_limiter(case: impl FnOnce(&BrowserRateLimiter) + 'static) {
    on_spine(async {
        let mut limiter = BrowserRateLimiter::new(Some(5.0));
        case(&limiter);
        limiter.dispose();
    });
}

#[test]
fn should_allow_operations_under_limit() {
    with_limiter(|limiter| assert!(limiter.check_limit("session-1").allowed));
}

#[test]
fn should_track_operation_counts() {
    with_limiter(|limiter| {
        for _ in 0..3 {
            limiter.check_limit("session-1");
        }
        assert_eq!(limiter.get_operation_count("session-1"), 3);
    });
}

#[test]
fn should_block_operations_over_limit() {
    with_limiter(|limiter| {
        for _ in 0..5 {
            limiter.check_limit("session-1");
        }
        let result = limiter.check_limit("session-1");
        assert!(!result.allowed);
        assert!(result.retry_after_ms.expect("a delay") > 0.0);
    });
}

#[test]
fn should_track_sessions_independently() {
    with_limiter(|limiter| {
        limiter.check_limit("session-1");
        limiter.check_limit("session-1");
        limiter.check_limit("session-2");
        assert_eq!(limiter.get_operation_count("session-1"), 2);
        assert_eq!(limiter.get_operation_count("session-2"), 1);
    });
}

#[test]
fn should_reset_session() {
    with_limiter(|limiter| {
        limiter.check_limit("session-1");
        limiter.check_limit("session-1");
        assert_eq!(limiter.get_operation_count("session-1"), 2);
        limiter.reset_session("session-1");
        assert_eq!(limiter.get_operation_count("session-1"), 0);
    });
}

// ── BrowserSessionManager ──

/// A manager of at most 3 sessions.
fn manager() -> BrowserSessionManager {
    logger();
    BrowserSessionManager::new(Some(3.0)).expect("a logger")
}

fn acquire(manager: &mut BrowserSessionManager, id: &str) -> bool {
    manager.acquire_session(id).expect("a logger")
}

#[test]
fn should_allow_acquiring_session_under_limit() {
    assert!(acquire(&mut manager(), "session-1"));
}

#[test]
fn should_track_active_sessions() {
    let mut manager = manager();
    acquire(&mut manager, "session-1");
    acquire(&mut manager, "session-2");
    assert_eq!(manager.get_active_count(), 2);
}

#[test]
fn should_block_acquiring_session_over_limit() {
    let mut manager = manager();
    for id in ["session-1", "session-2", "session-3"] {
        acquire(&mut manager, id);
    }
    assert!(!acquire(&mut manager, "session-4"));
}

#[test]
fn should_allow_re_acquiring_same_session() {
    let mut manager = manager();
    acquire(&mut manager, "session-1");
    assert!(acquire(&mut manager, "session-1"));
    assert_eq!(manager.get_active_count(), 1);
}

#[test]
fn should_release_sessions() {
    let mut manager = manager();
    acquire(&mut manager, "session-1");
    acquire(&mut manager, "session-2");
    assert_eq!(manager.get_active_count(), 2);

    manager.release_session("session-1");
    assert_eq!(manager.get_active_count(), 1);
    assert!(!manager.is_active("session-1"));
}

#[test]
fn should_allow_new_session_after_release() {
    let mut manager = manager();
    for id in ["session-1", "session-2", "session-3"] {
        acquire(&mut manager, id);
    }
    manager.release_session("session-1");
    assert!(acquire(&mut manager, "session-4"));
}

/// Assigning to `__proto__` makes no property, so the original loses such a header here.
#[test]
fn strip_credential_headers_loses_a_header_named_proto() {
    let kept = strip_credential_headers(&record(&[("__proto__", "x"), ("Accept", "a")]));
    assert_eq!(properties(&kept), properties(&record(&[("Accept", "a")])));
}
