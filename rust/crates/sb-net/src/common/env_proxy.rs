//! `common/env-proxy.ts`: routing outbound HTTP(S) through the proxy the environment names.

use std::cell::RefCell;
use std::rc::Rc;

use sb_js::json::Value;
use sb_js::number::number_to_string;
use sb_js::whatwg_url::parse_url;
use sb_js::{Regex, to_lower_case, trim};
use sb_log::{Logger, Meta};
#[cfg(windows)]
use sb_rt::fine_sleep;
#[cfg(not(windows))]
use sb_rt::sleep;
use sb_rt::{Task, start};
use sb_security::security::browser_security::{TargetResolver, ip_family};

use crate::net::connect::{self, Conn, Lookup};
use crate::net::http1::Dialect;
use crate::net::url::{Parts, basic};
use crate::net::warn_if_unchecked;
use crate::net::{IoStream, Thrown, TlsTrust};

/// How long after the CONNECT reply an end still counts as having come with it.
const TUNNEL_END_MS: f64 = 2.0;

/// Waits [`TUNNEL_END_MS`].
#[cfg(not(windows))]
async fn tunnel_end_grace() {
    sleep(TUNNEL_END_MS).await;
}

/// Waits [`TUNNEL_END_MS`]. A timer of the runtime may take 16 ms on Windows, and an end that
/// comes well after the reply would then be read as one that came with it; a thread's sleep has
/// the finer clock there.
#[cfg(windows)]
async fn tunnel_end_grace() {
    fine_sleep(TUNNEL_END_MS as u64).await;
}

/// Always reached directly, whatever `NO_PROXY` says.
pub const LOOPBACK_NO_PROXY: [&str; 3] = ["localhost", "127.0.0.1", "[::1]"];

/// What `process.version` says in the warning: the Node this was ported from.
const NODE_VERSION: &str = "v26.15.0";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EnvProxyRoute {
    pub https_proxy: Option<String>,
    pub http_proxy: Option<String>,
    pub no_proxy: String,
}

/// A proxy variable the installer refused while it took the other one.
#[derive(Clone, Debug, PartialEq)]
pub struct RefusedProxy {
    /// `HTTPS_PROXY` or `HTTP_PROXY`.
    pub variable: &'static str,
    pub proxy: String,
    /// The installer's error code.
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum EnvProxySetup {
    /// No proxy variable is set: fetch connects directly.
    None,
    /// `NODE_USE_ENV_PROXY` is set.
    Node,
    Installed {
        route: EnvProxyRoute,
        refused: Option<RefusedProxy>,
    },
    /// A proxy is named, but fetch does not read the dispatcher.
    Unrouted {
        route: EnvProxyRoute,
        refused: Option<RefusedProxy>,
    },
    /// Every proxy value named was refused: fetch connects directly.
    Invalid {
        route: EnvProxyRoute,
        reason: String,
    },
}

/// `process.env`, for the functions that take an environment.
pub fn process_env(name: &str) -> Option<String> {
    sb_log::runtime_paths::env_var(name)
}

fn value(env: &impl Fn(&str) -> Option<String>, upper: &str, lower: &str) -> Option<String> {
    let raw = env(upper)
        .or_else(|| (!lower.is_empty()).then(|| env(lower)).flatten())
        .unwrap_or_default();
    let raw = trim(&raw);
    (!raw.is_empty()).then(|| raw.to_owned())
}

/// A bare `host:port`, as curl reads it: a plain-http proxy.
fn with_scheme(proxy: Option<String>) -> Option<String> {
    proxy.map(|proxy| {
        let schemed = Regex::new(r"^[a-z][a-z\d+.-]*:\/\/", "iu")
            .ok()
            .and_then(|mut re| re.test(&proxy).ok())
            .unwrap_or(false);
        if schemed {
            proxy
        } else {
            format!("http://{proxy}")
        }
    })
}

fn is_ipv6(text: &str) -> bool {
    ip_family(text) == Some(6)
}

/// What the environment asks for, without changing anything.
pub fn env_proxy_settings(env: &impl Fn(&str) -> Option<String>) -> EnvProxySetup {
    let https_proxy = with_scheme(value(env, "HTTPS_PROXY", "https_proxy"));
    let http_proxy = with_scheme(value(env, "HTTP_PROXY", "http_proxy"));
    if https_proxy.is_none() && http_proxy.is_none() {
        return EnvProxySetup::None;
    }
    if value(env, "NODE_USE_ENV_PROXY", "").is_some() {
        return EnvProxySetup::Node;
    }
    let configured = value(env, "NO_PROXY", "no_proxy").unwrap_or_default();
    let mut entries: Vec<String> = Vec::new();
    let listed = configured
        .split(',')
        .map(trim)
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            if is_ipv6(entry) {
                format!("[{entry}]")
            } else {
                entry.to_owned()
            }
        })
        .chain(LOOPBACK_NO_PROXY.iter().map(|e| (*e).to_owned()));
    let mut seen = std::collections::HashSet::new();
    entries.extend(listed.filter(|entry| seen.insert(entry.clone())));
    EnvProxySetup::Installed {
        route: EnvProxyRoute {
            https_proxy,
            http_proxy,
            no_proxy: entries.join(","),
        },
        refused: None,
    }
}

// ── The dispatcher fetch reads ──────────────────────────────────────────────

/// One proxy as the client uses it.
#[derive(Clone, Debug)]
pub(crate) struct ProxyTarget {
    pub url: Parts,
    /// The `proxy-authorization` value of an HTTP proxy.
    pub authorization: Option<String>,
}

/// `EnvHttpProxyAgent`.
#[derive(Clone, Debug)]
pub(crate) struct Dispatcher {
    http: Option<ProxyTarget>,
    https: Option<ProxyTarget>,
    no_proxy: Vec<NoProxy>,
    /// Node's own startup refused the values.
    pub(crate) unusable: bool,
}

/// One `NO_PROXY` entry as undici reads it.
#[derive(Clone, Debug)]
struct NoProxy {
    host: String,
    /// 0 is every port.
    port: f64,
    wildcard: bool,
}

thread_local! {
    /// Unset until something reads or sets it: what Node itself did at the start decides then.
    static GLOBAL: RefCell<Option<Option<Rc<Dispatcher>>>> = const { RefCell::new(None) };
}

pub(crate) fn global_dispatcher() -> Option<Rc<Dispatcher>> {
    if let Some(set) = GLOBAL.with_borrow(Clone::clone) {
        return set;
    }
    // Node reads these while it starts, before any `.env`.
    use_node_env_proxy(&|name| {
        sb_log::runtime_paths::startup_env_var_os(name).map(|v| v.to_string_lossy().into_owned())
    });
    GLOBAL.with_borrow(|global| global.clone().flatten())
}

/// What Node does when it starts with `NODE_USE_ENV_PROXY=1` (that value only): `fetch` reads the
/// proxy variables of `env`. A lower-case name wins over the upper-case one, even when empty, and
/// loopback is not exempt. Node does not start at all with a value it cannot use: here no request
/// is then sent.
pub fn use_node_env_proxy(env: &impl Fn(&str) -> Option<String>) {
    let named = |lower: &str, upper: &str| {
        env(lower)
            .or_else(|| env(upper))
            .filter(|value| !value.is_empty())
    };
    let route = EnvProxyRoute {
        https_proxy: named("https_proxy", "HTTPS_PROXY"),
        http_proxy: named("http_proxy", "HTTP_PROXY"),
        no_proxy: named("no_proxy", "NO_PROXY").unwrap_or_default(),
    };
    let on = env("NODE_USE_ENV_PROXY").as_deref() == Some("1")
        && (route.http_proxy.is_some() || route.https_proxy.is_some());
    let dispatcher = on.then(|| {
        let mut dispatcher = Dispatcher::new(None, None, &route.no_proxy);
        match proxy_targets(&route) {
            Ok((http, https)) => (dispatcher.http, dispatcher.https) = (http, https),
            Err(_) => dispatcher.unusable = true,
        }
        Rc::new(dispatcher)
    });
    GLOBAL.with_borrow_mut(|global| *global = Some(dispatcher));
}

/// Puts `fetch` back to connecting directly.
#[cfg(any(test, feature = "test-hooks"))]
pub fn reset_global_dispatcher() {
    GLOBAL.with_borrow_mut(|global| *global = Some(None));
}

/// `^(.+):(\d+)$`: a host and the digits after its last colon.
fn host_and_port(entry: &str) -> Option<(&str, &str)> {
    let (host, port) = entry.rsplit_once(':')?;
    let digits = !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit());
    (digits && !host.is_empty()).then_some((host, port))
}

fn bracketed(text: &str) -> Option<&str> {
    text.strip_prefix('[')?
        .strip_suffix(']')
        .filter(|inner| !inner.is_empty())
}

fn parse_dispatcher_no_proxy(no_proxy: &str) -> Vec<NoProxy> {
    let port_number = |digits: &str| sb_js::number::parse_int(digits, 10);
    no_proxy
        .split(|c: char| c == ',' || sb_js::is_js_space(c))
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            let ipv6_with_port =
                host_and_port(entry).and_then(|(host, port)| Some((bracketed(host)?, port)));
            let (host, port) = match ipv6_with_port {
                Some((host, port)) => (host, port_number(port)),
                None => {
                    let bare = bracketed(entry).unwrap_or(entry);
                    let one_colon = bare.matches(':').count() == 1;
                    match host_and_port(bare).filter(|_| one_colon) {
                        Some((host, port)) => (host, port_number(port)),
                        None => (bare, 0.0),
                    }
                }
            };
            let host = host
                .strip_prefix("*.")
                .or_else(|| host.strip_prefix('.'))
                .unwrap_or(host);
            let host = host
                .strip_suffix('.')
                .filter(|h| !h.is_empty())
                .unwrap_or(host);
            NoProxy {
                host: to_lower_case(host),
                port,
                wildcard: entry.starts_with('*'),
            }
        })
        .collect()
}

impl Dispatcher {
    fn new(http: Option<ProxyTarget>, https: Option<ProxyTarget>, no_proxy: &str) -> Self {
        Self {
            http,
            https,
            no_proxy: parse_dispatcher_no_proxy(no_proxy),
            unusable: false,
        }
    }

    fn should_proxy(&self, host: &str, port: f64) -> bool {
        for entry in &self.no_proxy {
            let other_port = entry.port != 0.0 && !entry.port.is_nan() && entry.port != port;
            if other_port {
                continue;
            }
            if entry.host == "*"
                || (!entry.wildcard && host == entry.host)
                || host
                    .strip_suffix(&entry.host)
                    .is_some_and(|rest| rest.ends_with('.'))
            {
                return false;
            }
        }
        true
    }

    /// The proxy a request for this URL goes through; `None` is direct.
    pub(crate) fn proxy_for(&self, url: &Parts) -> Option<&ProxyTarget> {
        let host = bracketed(&url.hostname).unwrap_or(&url.hostname);
        let mut host = to_lower_case(host);
        if host.chars().nth(1).is_some() && host.ends_with('.') {
            host.pop();
        }
        if !self.should_proxy(&host, f64::from(url.port_or_default())) {
            return None;
        }
        if url.scheme == "https" {
            self.https.as_ref().or(self.http.as_ref())
        } else {
            self.http.as_ref()
        }
    }
}

// ── Installing ──────────────────────────────────────────────────────────────

/// What takes a route: `Ok` says whether fetch now reads it, `Err` is the code of a refusal
/// that installed nothing.
pub trait ProxyInstaller {
    fn install(&self, route: &EnvProxyRoute) -> Result<bool, String>;
}

/// `http.setGlobalProxyFromEnv` of Node 26.
pub struct NodeInstaller;

/// The route's values as Node and undici check them: every URL first (a line end, which the URL
/// parser would drop, is refused too), then each proxy's credentials, scheme and path, HTTP
/// before HTTPS.
fn proxy_targets(
    route: &EnvProxyRoute,
) -> Result<(Option<ProxyTarget>, Option<ProxyTarget>), &'static str> {
    let parse = |proxy: &Option<String>| match proxy {
        Some(proxy) => (!proxy.contains(['\r', '\n']))
            .then(|| parse_url(proxy, None))
            .flatten()
            .map(|url| Some(Parts::of(&url)))
            .ok_or("ERR_PROXY_INVALID_CONFIG"),
        None => Ok(None),
    };
    let (http, https) = (parse(&route.http_proxy)?, parse(&route.https_proxy)?);
    let check = |url: Option<Parts>| -> Result<Option<ProxyTarget>, &'static str> {
        let Some(url) = url else { return Ok(None) };
        let authorization = url.basic_authorization().map_err(|()| "URIError")?;
        match url.scheme.as_str() {
            "socks5" | "socks" => {}
            "http" | "https" => {
                if url.path != "/" || !url.query.is_empty() || !url.fragment.is_empty() {
                    return Err("UND_ERR_INVALID_ARG");
                }
            }
            _ => return Err("UND_ERR_INVALID_ARG"),
        }
        Ok(Some(ProxyTarget { url, authorization }))
    };
    Ok((check(http)?, check(https)?))
}

impl ProxyInstaller for NodeInstaller {
    fn install(&self, route: &EnvProxyRoute) -> Result<bool, String> {
        let (http, https) = proxy_targets(route).map_err(str::to_owned)?;
        let dispatcher = Rc::new(Dispatcher::new(http, https, &route.no_proxy));
        GLOBAL.with_borrow_mut(|global| *global = Some(Some(dispatcher)));
        Ok(true)
    }
}

/// Points `fetch` at the environment's proxy when one is set.
pub fn install_env_proxy(env: &impl Fn(&str) -> Option<String>) -> EnvProxySetup {
    install_env_proxy_with(env, &NodeInstaller)
}

/// [`install_env_proxy`] over an installer of the caller's.
pub fn install_env_proxy_with(
    env: &impl Fn(&str) -> Option<String>,
    installer: &dyn ProxyInstaller,
) -> EnvProxySetup {
    let setup = env_proxy_settings(env);
    let EnvProxySetup::Installed { route, .. } = &setup else {
        return setup;
    };
    let attempt = |tried: EnvProxyRoute, refused: Option<RefusedProxy>| {
        installer.install(&tried).map(|reached| {
            if reached {
                EnvProxySetup::Installed {
                    route: tried,
                    refused,
                }
            } else {
                EnvProxySetup::Unrouted {
                    route: tried,
                    refused,
                }
            }
        })
    };
    match attempt(route.clone(), None) {
        Ok(settled) => settled,
        Err(reason) => {
            // Only the refused one can have thrown: install the other alone, https first.
            if let (Some(https), Some(http)) = (&route.https_proxy, &route.http_proxy) {
                let alone = [
                    (Some(https), None, "HTTP_PROXY", http),
                    (None, Some(http), "HTTPS_PROXY", https),
                ];
                for (https_proxy, http_proxy, variable, proxy) in alone {
                    let tried = EnvProxyRoute {
                        https_proxy: https_proxy.cloned(),
                        http_proxy: http_proxy.cloned(),
                        no_proxy: route.no_proxy.clone(),
                    };
                    let refused = RefusedProxy {
                        variable,
                        proxy: proxy.clone(),
                        reason: reason.clone(),
                    };
                    // Refused too; the other one may still go in.
                    if let Ok(settled) = attempt(tried, Some(refused)) {
                        return settled;
                    }
                }
            }
            EnvProxySetup::Invalid {
                route: route.clone(),
                reason,
            }
        }
    }
}

// ── The log line ────────────────────────────────────────────────────────────

/// The two levels [`report_env_proxy`] writes at.
pub trait ProxyLogger {
    fn info(&self, message: &str, meta: Meta);
    fn warn(&self, message: &str, meta: Meta);
}

impl ProxyLogger for Logger {
    fn info(&self, message: &str, meta: Meta) {
        let _ = Logger::info(self, message, Some(meta));
    }

    fn warn(&self, message: &str, meta: Meta) {
        let _ = Logger::warn(self, message, Some(meta));
    }
}

/// The startup log line for what [`install_env_proxy`] decided.
pub fn report_env_proxy(setup: &EnvProxySetup, logger: &dyn ProxyLogger) {
    let (route, refused) = match setup {
        EnvProxySetup::None | EnvProxySetup::Node => return,
        EnvProxySetup::Installed { route, refused }
        | EnvProxySetup::Unrouted { route, refused } => (route, refused.as_ref()),
        EnvProxySetup::Invalid { route, .. } => (route, None),
    };
    // Scheme, host and port only: a proxy URL can carry credentials.
    let fields = || {
        let described = |proxy: &Option<String>| {
            proxy
                .as_deref()
                .map_or(Value::Undefined, |p| describe_proxy(p).into())
        };
        let mut meta = Meta::new();
        meta.insert("httpsProxy", described(&route.https_proxy));
        meta.insert("httpProxy", described(&route.http_proxy));
        meta.insert("noProxy", route.no_proxy.as_str());
        meta
    };
    match setup {
        EnvProxySetup::Installed { .. } => logger.info(
            "Outbound HTTP(S) goes through the proxy the environment names",
            fields(),
        ),
        EnvProxySetup::Unrouted { .. } => {
            let mut meta = fields();
            meta.insert("node", NODE_VERSION);
            logger.warn(
                "The environment names a proxy, but this Node's fetch does not read the \
                 dispatcher; outbound HTTP(S) connects directly (NODE_USE_ENV_PROXY=1 hands it \
                 to Node)",
                meta,
            );
        }
        EnvProxySetup::Invalid { reason, .. } => {
            let mut meta = fields();
            meta.insert("reason", reason.as_str());
            logger.warn(
                "The environment names a proxy this process cannot use; outbound HTTP(S) \
                 connects directly. Set HTTPS_PROXY/HTTP_PROXY to a URL such as \
                 http://host:port",
                meta,
            );
            return;
        }
        EnvProxySetup::None | EnvProxySetup::Node => {}
    }
    if let Some(refused) = refused {
        let effect = if refused.variable == "HTTP_PROXY" {
            "http requests connect directly"
        } else {
            "https requests go through HTTP_PROXY"
        };
        let mut meta = Meta::new();
        meta.insert("variable", refused.variable);
        meta.insert("proxy", describe_proxy(&refused.proxy));
        meta.insert("reason", refused.reason.as_str());
        let message = format!(
            "{} names a proxy this process cannot use and was set aside: {effect}",
            refused.variable
        );
        logger.warn(&message, meta);
    }
}

/// A proxy URL for a log line: scheme, host and port only.
pub fn describe_proxy(proxy: &str) -> String {
    match parse_url(proxy, None) {
        Some(url) => format!("{}//{}", url.protocol, url.host),
        None => "(unparseable proxy URL)".to_owned(),
    }
}

// ── The agent for a client that takes one ───────────────────────────────────

/// One `NO_PROXY` entry as this module reads it.
#[derive(Clone, Debug)]
struct AgentNoProxy {
    host: String,
    port: Option<f64>,
}

/// The `https.Agent` of a client that ignores the proxy variables: https tunnels through the
/// proxy; `NO_PROXY` hosts and loopback connect directly.
#[derive(Clone, Debug)]
pub struct EnvProxyAgent {
    pub(crate) proxy: Parts,
    no_proxy: Vec<AgentNoProxy>,
}

/// "*" is every host, an entry is that host and the names under it, "host:port" that port only.
fn parse_no_proxy(no_proxy: &str) -> Vec<AgentNoProxy> {
    no_proxy
        .split(',')
        .map(|entry| to_lower_case(trim(entry)))
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            let pinned = host_and_port(&entry);
            let host = pinned.map_or(entry.as_str(), |(host, _)| host);
            let host = host
                .strip_prefix("*.")
                .or_else(|| host.strip_prefix('.'))
                .unwrap_or(host);
            AgentNoProxy {
                host: host.to_owned(),
                port: pinned.map(|(_, port)| sb_js::number::to_number(port)),
            }
        })
        .collect()
}

impl EnvProxyAgent {
    /// The proxy's URL, for a client of its own that does the tunnelling.
    pub fn proxy_href(&self) -> &str {
        &self.proxy.href
    }

    /// Whether this host and port connect directly.
    pub fn bypasses(&self, host: &str, port: u16) -> bool {
        // Entries hold IPv6 in brackets; request options do not.
        let name = if is_ipv6(host) {
            format!("[{host}]")
        } else {
            host.to_owned()
        };
        let name = to_lower_case(&name);
        self.no_proxy.iter().any(|entry| {
            entry.port.is_none_or(|p| p == f64::from(port))
                && (entry.host == "*"
                    || name == entry.host
                    || name
                        .strip_suffix(&entry.host)
                        .is_some_and(|rest| rest.ends_with('.')))
        })
    }
}

/// A connection to the origin, TLS done.
/// Shared, as a promise's value is.
pub type AgentSocket = Rc<RefCell<Box<dyn IoStream>>>;

impl EnvProxyAgent {
    /// `createConnection` and the TLS on top: directly, or inside the proxy's tunnel.
    /// `resolver` is the request's `lookup`, for a direct connection.
    pub fn connect(
        &self,
        host: String,
        port: u16,
        resolver: Option<TargetResolver>,
        trust: TlsTrust,
    ) -> Task<Result<AgentSocket, Thrown>> {
        let agent = self.clone();
        let named = if port == 0 { 443 } else { port };
        start(async move {
            warn_if_unchecked();
            let config = trust.config()?;
            let lookup = resolver.map_or(Lookup::System, Lookup::Injected);
            let conn = if agent.bypasses(&host, named) {
                let addresses = lookup.addresses(&host).await?;
                connect::tcp(&addresses, port).await?
            } else {
                let mut conn = open_tunnel(&agent.proxy, &host, named, &lookup, &trust).await?;
                // Node words an end that it sees as it gets the socket otherwise than one
                // that reaches the handshake.
                tunnel_end_grace().await;
                if conn.at_end() {
                    return Err(Thrown::coded("Error", "socket hang up", "ECONNRESET"));
                }
                conn
            };
            // The agent carries `https.request`s.
            let io = connect::tls_of_request(conn, &host, config).await?.io;
            Ok(Rc::new(RefCell::new(io)))
        })
    }
}

/// A raw socket to `host:port` through the proxy's CONNECT tunnel.
async fn open_tunnel(
    proxy: &Parts,
    host: &str,
    port: u16,
    lookup: &Lookup,
    trust: &TlsTrust,
) -> Result<Conn, Thrown> {
    let authority = if is_ipv6(host) {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let mut request = format!("CONNECT {authority} HTTP/1.1\r\nhost: {authority}\r\n");
    if !proxy.username.is_empty() || !proxy.password.is_empty() {
        let (user, password) = proxy
            .credentials()
            .map_err(|()| Thrown::named("URIError", "URI malformed"))?;
        let authorization = basic(&user, &password);
        request.push_str(&format!("proxy-authorization: {authorization}\r\n"));
    }
    request.push_str("Connection: close\r\n\r\n");
    let through = proxy.socket_host();
    let addresses = lookup.addresses(through).await?;
    let mut conn = connect::tcp(&addresses, proxy.port_or_default()).await?;
    if proxy.scheme == "https" {
        conn = connect::tls(conn, through, trust.config()?).await?;
    }
    let status = connect::connect_request(&mut conn, request.as_bytes(), Dialect::Node)
        .await
        .map_err(|error| {
            if error == connect::other_side_closed() {
                Thrown::coded("Error", "socket hang up", "ECONNRESET")
            } else {
                error
            }
        })?;
    if status != 200.0 {
        // `describeProxy`: the URL can carry credentials.
        return Err(Thrown::error(format!(
            "Proxy {} refused a tunnel to {authority}: HTTP {}",
            describe_proxy(&proxy.href),
            number_to_string(status)
        )));
    }
    Ok(conn)
}

/// Undefined when nothing is to be proxied: no proxy named, or one fetch cannot use either.
pub fn env_proxy_agent(env: &impl Fn(&str) -> Option<String>) -> Option<EnvProxyAgent> {
    // Built under NODE_USE_ENV_PROXY too.
    let without = |name: &str| (name != "NODE_USE_ENV_PROXY").then(|| env(name)).flatten();
    let EnvProxySetup::Installed { route, .. } = env_proxy_settings(&without) else {
        return None;
    };
    let proxy = route.https_proxy.or(route.http_proxy).unwrap_or_default();
    let proxy = Parts::of(&parse_url(&proxy, None)?);
    if proxy.scheme != "http" && proxy.scheme != "https" {
        return None;
    }
    Some(EnvProxyAgent {
        proxy,
        no_proxy: parse_no_proxy(&route.no_proxy),
    })
}
