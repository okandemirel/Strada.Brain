//! `src/common/env-proxy.test.ts`. `process.env` is the function the port is handed, so nothing
//! here reads or writes the process's own.

#![allow(clippy::unwrap_used, clippy::panic)]

mod stub;

use std::cell::RefCell;
use std::rc::Rc;

use sb_js::json::Value;
use sb_log::{Meta, MetaValue};
use sb_net::common::env_proxy::{
    AgentSocket, EnvProxyAgent, EnvProxyRoute, EnvProxySetup, LOOPBACK_NO_PROXY, NodeInstaller,
    ProxyInstaller, ProxyLogger, RefusedProxy, describe_proxy, env_proxy_agent, env_proxy_settings,
    install_env_proxy, install_env_proxy_with, report_env_proxy,
};
use sb_net::net::{Client, Fetch, RequestInit, Thrown, TlsTrust};
use sb_rt::{sleep, start};
use sb_security::security::browser_security::{ResolvedAddress, TargetResolver};
use stub::servers::{Log, Tunnel, origin, proxy, silent_origin, tunnel_proxy};
use stub::{on_real_timers, settled};

/// `{ NAME: value }`.
fn env(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + use<> {
    let vars: Vec<(String, String)> = vars
        .iter()
        .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
        .collect();
    move |name| vars.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone())
}

fn no_proxy_default() -> String {
    LOOPBACK_NO_PROXY.join(",")
}

fn route(https: Option<&str>, http: Option<&str>, no_proxy: &str) -> EnvProxyRoute {
    EnvProxyRoute {
        https_proxy: https.map(str::to_owned),
        http_proxy: http.map(str::to_owned),
        no_proxy: no_proxy.to_owned(),
    }
}

fn installed(route: EnvProxyRoute) -> EnvProxySetup {
    EnvProxySetup::Installed {
        route,
        refused: None,
    }
}

fn route_of(setup: &EnvProxySetup) -> &EnvProxyRoute {
    match setup {
        EnvProxySetup::Installed { route, .. }
        | EnvProxySetup::Unrouted { route, .. }
        | EnvProxySetup::Invalid { route, .. } => route,
        _ => panic!("no route: {setup:?}"),
    }
}

/// An installer of the test's own: what it was handed, and whether fetch reads it.
#[derive(Default)]
struct Recording {
    routes: RefCell<Vec<EnvProxyRoute>>,
    /// Refuses what this says it refuses.
    refuses: Option<fn(&EnvProxyRoute) -> Option<&'static str>>,
    reaches: bool,
}

impl ProxyInstaller for Recording {
    fn install(&self, route: &EnvProxyRoute) -> Result<bool, String> {
        self.routes.borrow_mut().push(route.clone());
        if let Some(reason) = self.refuses.and_then(|refuses| refuses(route)) {
            return Err(reason.to_owned());
        }
        Ok(self.reaches)
    }
}

// ── envProxySettings ───────────────────────────────────────────────────────

#[test]
fn does_nothing_when_no_proxy_variable_is_set() {
    assert_eq!(env_proxy_settings(&env(&[])), EnvProxySetup::None);
    let blank = env(&[("HTTPS_PROXY", "  "), ("NO_PROXY", "corp.local")]);
    assert_eq!(env_proxy_settings(&blank), EnvProxySetup::None);
}

#[test]
fn reads_the_upper_and_lower_case_spellings_and_always_keeps_loopback_direct() {
    assert_eq!(
        env_proxy_settings(&env(&[("https_proxy", "http://proxy:3128")])),
        installed(route(Some("http://proxy:3128"), None, &no_proxy_default()))
    );
    let named = env(&[
        ("HTTP_PROXY", "http://proxy:3128"),
        ("NO_PROXY", "corp.local, .internal,localhost"),
    ]);
    assert_eq!(
        env_proxy_settings(&named),
        installed(route(
            None,
            Some("http://proxy:3128"),
            "corp.local,.internal,localhost,127.0.0.1,[::1]"
        ))
    );
}

#[test]
fn brackets_ipv6_entries_the_only_form_undici_s_no_proxy_matching_recognises() {
    assert!(LOOPBACK_NO_PROXY.contains(&"[::1]"));
    let setup = env_proxy_settings(&env(&[
        ("HTTP_PROXY", "http://proxy:3128"),
        ("NO_PROXY", "::1,fd00::5,[fe80::1]:8080"),
    ]));
    assert_eq!(
        route_of(&setup).no_proxy,
        "[::1],[fd00::5],[fe80::1]:8080,localhost,127.0.0.1"
    );
}

#[test]
fn reads_a_proxy_given_without_a_scheme_as_a_plain_http_proxy_as_curl_does() {
    let setup = env_proxy_settings(&env(&[
        ("HTTPS_PROXY", "10.0.0.1:3128"),
        ("http_proxy", "proxy.corp"),
    ]));
    let got = route_of(&setup);
    assert_eq!(got.https_proxy.as_deref(), Some("http://10.0.0.1:3128"));
    assert_eq!(got.http_proxy.as_deref(), Some("http://proxy.corp"));
    let secure = env_proxy_settings(&env(&[("HTTPS_PROXY", "https://proxy:443")]));
    assert_eq!(
        route_of(&secure).https_proxy.as_deref(),
        Some("https://proxy:443")
    );
}

#[test]
fn leaves_it_to_node_when_node_use_env_proxy_is_set() {
    let vars = env(&[
        ("HTTPS_PROXY", "http://proxy:3128"),
        ("NODE_USE_ENV_PROXY", "1"),
    ]);
    assert_eq!(env_proxy_settings(&vars), EnvProxySetup::Node);
}

#[test]
fn installs_a_dispatcher_only_when_a_proxy_is_configured() {
    let installer = Recording::default();
    assert_eq!(
        install_env_proxy_with(&env(&[]), &installer),
        EnvProxySetup::None
    );
    let node = env(&[("HTTPS_PROXY", "http://p:1"), ("NODE_USE_ENV_PROXY", "1")]);
    assert_eq!(
        install_env_proxy_with(&node, &installer),
        EnvProxySetup::Node
    );
    assert!(installer.routes.borrow().is_empty());
    install_env_proxy_with(&env(&[("HTTPS_PROXY", "http://p:1")]), &installer);
    assert_eq!(installer.routes.borrow().len(), 1);
}

#[test]
fn never_reports_installed_when_the_dispatcher_did_not_reach_the_key_fetch_reads() {
    let installer = Recording::default();
    let vars = env(&[("HTTPS_PROXY", "http://user:pw@p:1")]);
    assert_eq!(
        install_env_proxy_with(&vars, &installer),
        EnvProxySetup::Unrouted {
            route: route(Some("http://user:pw@p:1"), None, &no_proxy_default()),
            refused: None,
        }
    );
}

#[test]
fn reports_a_proxy_value_no_installer_accepts_instead_of_throwing_and_installs_nothing() {
    on_real_timers(async {
        let vars = env(&[("HTTPS_PROXY", "http://[not-an-address")]);
        let setup = install_env_proxy_with(&vars, &NodeInstaller);
        assert!(matches!(setup, EnvProxySetup::Invalid { .. }), "{setup:?}");
        assert_eq!(
            route_of(&setup).https_proxy.as_deref(),
            Some("http://[not-an-address")
        );
        // Nothing went in: a name only a proxy could answer for is not answered.
        let asked: Rc<RefCell<Vec<String>>> = Rc::default();
        let direct = direct_only(asked.clone());
        let got = fetched(&direct, "http://upstream.example.test/ping").await;
        assert!(got.is_err());
        assert_eq!(*asked.borrow(), ["upstream.example.test"]);
    });
}

#[test]
fn describes_a_proxy_without_its_credentials() {
    assert_eq!(
        describe_proxy("http://user:s3cret@proxy.corp:8080/path"),
        "http://proxy.corp:8080"
    );
    assert_eq!(describe_proxy("not a url"), "(unparseable proxy URL)");
}

// ── fetch through the environment's proxy ──────────────────────────────────

async fn fetched(client: &Client, url: &str) -> Result<String, Thrown> {
    let response = client.fetch(url, RequestInit::default()).await?;
    response.text().await
}

async fn text(url: &str) -> Result<String, Thrown> {
    fetched(&Client::global(), url).await
}

/// Node's `fetch` over a resolver that knows no name but `localhost`: what it is asked shows
/// that a request went direct.
fn direct_only(asked: Rc<RefCell<Vec<String>>>) -> Client {
    let resolver: TargetResolver = Rc::new(move |host: &str| {
        asked.borrow_mut().push(host.to_owned());
        settled(Err(sb_contracts::AppError::new("no such name")))
    });
    Client::global_with(TlsTrust::default(), Some(resolver))
}

fn entries(log: &Log<String>) -> Vec<String> {
    log.lock().unwrap().clone()
}

fn both(url: &str) -> [(&'static str, &str); 2] {
    [("HTTP_PROXY", url), ("HTTPS_PROXY", url)]
}

#[test]
fn sends_an_outside_host_through_the_proxy_and_loopback_directly() {
    on_real_timers(async {
        let (proxy_url, tunnelled) = proxy();
        let direct = origin("direct");
        let setup = install_env_proxy(&env(&both(&proxy_url)));
        assert!(matches!(setup, EnvProxySetup::Installed { .. }));

        let outside = text("http://upstream.example.test/ping").await.unwrap();
        assert_eq!(outside, "via-proxy");
        assert!(
            entries(&tunnelled)
                .join("\n")
                .contains("upstream.example.test")
        );

        let before = entries(&tunnelled).len();
        for host in ["127.0.0.1", "localhost"] {
            let got = text(&format!("http://{host}:{direct}/")).await.unwrap();
            assert_eq!(got, "direct");
        }
        assert_eq!(entries(&tunnelled).len(), before);
    });
}

#[test]
fn reports_installed_exactly_when_node_s_own_fetch_goes_through_the_proxy() {
    on_real_timers(async {
        let (proxy_url, tunnelled) = proxy();
        let vars = env(&both(&proxy_url));
        // First an installer fetch does not read, then the one it does.
        for reads in [false, true] {
            let setup = if reads {
                install_env_proxy(&vars)
            } else {
                install_env_proxy_with(&vars, &Recording::default())
            };
            let asked: Rc<RefCell<Vec<String>>> = Rc::default();
            let client = direct_only(asked.clone());
            let reply = fetched(&client, "http://upstream.example.test/ping").await;
            assert_eq!(asked.borrow().is_empty(), reads);
            let via_proxy = reply.is_ok_and(|body| body == "via-proxy")
                && entries(&tunnelled)
                    .join("\n")
                    .contains("upstream.example.test");
            assert_eq!(via_proxy, reads);
            assert_eq!(matches!(setup, EnvProxySetup::Installed { .. }), via_proxy);
            assert_eq!(matches!(setup, EnvProxySetup::Unrouted { .. }), !via_proxy);
        }
    });
}

#[test]
fn keeps_ipv6_loopback_direct_where_the_cli_posts_its_operator_token() {
    on_real_timers(async {
        let (proxy_url, tunnelled) = proxy();
        // A machine without IPv6 still shows that the proxy is not asked.
        let listener = std::net::TcpListener::bind("[::1]:0").ok();
        let port = listener.map(|l| stub::servers::origin_on(l, "direct"));
        let setup = install_env_proxy(&env(&both(&proxy_url)));
        assert!(matches!(setup, EnvProxySetup::Installed { .. }));
        let reply = text(&format!("http://[::1]:{}/", port.unwrap_or(9))).await;
        if port.is_some() {
            assert_eq!(reply.unwrap(), "direct");
        } else {
            assert!(reply.is_err());
        }
        assert!(entries(&tunnelled).is_empty());
    });
}

#[test]
fn starts_with_a_proxy_given_as_host_port_rather_than_crashing_at_startup() {
    on_real_timers(async {
        let (proxy_url, tunnelled) = proxy();
        let host_port = proxy_url.strip_prefix("http://").unwrap();
        let setup = install_env_proxy(&env(&both(host_port)));
        assert!(matches!(setup, EnvProxySetup::Installed { .. }));
        assert_eq!(route_of(&setup).http_proxy.as_deref(), Some(&*proxy_url));
        assert_eq!(route_of(&setup).https_proxy.as_deref(), Some(&*proxy_url));
        let got = text("http://upstream.example.test/ping").await.unwrap();
        assert_eq!(got, "via-proxy");
        assert!(
            entries(&tunnelled)
                .join("\n")
                .contains("upstream.example.test")
        );
    });
}

/// The original also checks Node's global agents, which have no counterpart here.
#[test]
fn leaves_fetch_and_the_global_agents_as_they_were_when_the_proxy_value_is_unusable() {
    on_real_timers(async {
        let (proxy_url, tunnelled) = proxy();
        let direct = origin("direct");
        // A dispatcher in place, so a change to it would show.
        install_env_proxy(&env(&both(&proxy_url)));
        let setup = install_env_proxy(&env(&both("http://[not-an-address")));
        assert!(matches!(setup, EnvProxySetup::Invalid { .. }));
        let outside = text("http://upstream.example.test/ping").await.unwrap();
        assert_eq!(outside, "via-proxy");
        let got = text(&format!("http://127.0.0.1:{direct}/")).await.unwrap();
        assert_eq!(got, "direct");
        assert_eq!(entries(&tunnelled).len(), 1);
    });
}

fn refused(variable: &'static str, proxy: &str, reason: &str) -> Option<RefusedProxy> {
    Some(RefusedProxy {
        variable,
        proxy: proxy.to_owned(),
        reason: reason.to_owned(),
    })
}

#[test]
fn installs_the_usable_proxy_when_the_other_variable_is_unusable_and_names_the_one_set_aside() {
    on_real_timers(async {
        let (proxy_url, tunnelled) = proxy();
        let setup = install_env_proxy(&env(&[
            ("HTTP_PROXY", "http://[not-an-address"),
            ("HTTPS_PROXY", &proxy_url),
        ]));
        assert_eq!(
            setup,
            EnvProxySetup::Installed {
                route: route(Some(&proxy_url), None, &no_proxy_default()),
                refused: refused(
                    "HTTP_PROXY",
                    "http://[not-an-address",
                    "ERR_PROXY_INVALID_CONFIG"
                ),
            }
        );
        // The stand-in proxy speaks no TLS, so the request fails after the CONNECT.
        assert!(text("https://upstream.example.test/ping").await.is_err());
        assert!(entries(&tunnelled).contains(&"connect upstream.example.test:443".to_owned()));
    });
}

#[test]
fn installs_http_proxy_when_https_proxy_is_the_unusable_one_and_https_goes_through_it() {
    on_real_timers(async {
        let (proxy_url, tunnelled) = proxy();
        let setup = install_env_proxy(&env(&[
            ("HTTPS_PROXY", "http://[not-an-address"),
            ("HTTP_PROXY", &proxy_url),
        ]));
        assert_eq!(
            setup,
            EnvProxySetup::Installed {
                route: route(None, Some(&proxy_url), &no_proxy_default()),
                refused: refused(
                    "HTTPS_PROXY",
                    "http://[not-an-address",
                    "ERR_PROXY_INVALID_CONFIG"
                ),
            }
        );
        let got = text("http://upstream.example.test/ping").await.unwrap();
        assert_eq!(got, "via-proxy");
        assert!(
            entries(&tunnelled)
                .join("\n")
                .contains("upstream.example.test")
        );
        assert!(text("https://upstream.example.test/ping").await.is_err());
        assert!(entries(&tunnelled).contains(&"connect upstream.example.test:443".to_owned()));
    });
}

/// The refusal is npm undici's (Node 22's route), here an installer's.
#[test]
fn sets_aside_a_scheme_npm_undici_does_not_speak_and_keeps_the_proxy_it_does() {
    let installer = Recording {
        refuses: Some(|route| {
            let socks = route
                .http_proxy
                .as_ref()
                .is_some_and(|p| p.starts_with("socks5:"));
            socks.then_some("UND_ERR_INVALID_ARG")
        }),
        reaches: true,
        ..Recording::default()
    };
    let socks = "socks5://user:s3cret@127.0.0.1:1080";
    let vars = env(&[("HTTP_PROXY", socks), ("HTTPS_PROXY", "http://proxy:1")]);
    assert_eq!(
        install_env_proxy_with(&vars, &installer),
        EnvProxySetup::Installed {
            route: route(Some("http://proxy:1"), None, &no_proxy_default()),
            refused: refused("HTTP_PROXY", socks, "UND_ERR_INVALID_ARG"),
        }
    );
    let taken: Vec<_> = installer.routes.borrow().clone();
    assert_eq!(taken.len(), 2);
}

#[test]
fn reports_unrouted_when_node_http_s_installer_leaves_the_dispatcher_fetch_reads_as_it_was() {
    let installer = Recording::default();
    let vars = env(&[("HTTPS_PROXY", "http://127.0.0.1:9")]);
    let setup = install_env_proxy_with(&vars, &installer);
    assert_eq!(installer.routes.borrow().len(), 1);
    assert!(matches!(setup, EnvProxySetup::Unrouted { .. }));
    assert_eq!(
        route_of(&setup).https_proxy.as_deref(),
        Some("http://127.0.0.1:9")
    );
}

/// The installer is handed the route and no environment, so it has no variables to see and
/// none are changed.
#[test]
fn hides_the_proxy_variables_from_node_http_s_installer_for_that_call_only_whether_it_takes_the_route_or_refuses_it()
 {
    let vars = env(&[
        ("HTTPS_PROXY", "http://127.0.0.1:9"),
        ("HTTP_PROXY", "http://127.0.0.1:8"),
    ]);
    let takes = Recording::default();
    let first = install_env_proxy_with(&vars, &takes);
    assert!(matches!(first, EnvProxySetup::Unrouted { .. }));
    let refuses = Recording {
        refuses: Some(|_| Some("ERR_INVALID_URL")),
        ..Recording::default()
    };
    let second = install_env_proxy_with(&vars, &refuses);
    assert!(matches!(second, EnvProxySetup::Invalid { .. }));
    // Once for the route, then the route and each variable alone when refused.
    let (https, http) = (Some("http://127.0.0.1:9"), Some("http://127.0.0.1:8"));
    let both = route(https, http, &no_proxy_default());
    assert_eq!(*takes.routes.borrow(), std::slice::from_ref(&both));
    assert_eq!(
        *refuses.routes.borrow(),
        [
            both,
            route(https, None, &no_proxy_default()),
            route(None, http, &no_proxy_default()),
        ]
    );
}

// ── envProxyAgent ──────────────────────────────────────────────────────────

fn agent_for(vars: &[(&str, &str)]) -> EnvProxyAgent {
    env_proxy_agent(&env(vars)).expect("expected an agent")
}

/// Whatever the name, the address is loopback.
fn to_loopback() -> TargetResolver {
    Rc::new(|_: &str| {
        settled(Ok(vec![ResolvedAddress {
            address: "127.0.0.1".to_owned(),
            family: 4,
        }]))
    })
}

/// One https request; none of these servers speaks TLS back.
async fn attempt(
    agent: &EnvProxyAgent,
    host: &str,
    port: u16,
    resolver: Option<TargetResolver>,
) -> String {
    let connected: Result<AgentSocket, Thrown> = agent
        .connect(host.to_owned(), port, resolver, TlsTrust::default())
        .await;
    match connected {
        Ok(_) => "connected".to_owned(),
        Err(error) => format!("error {error}"),
    }
}

/// A server's thread logs after the client has given up.
async fn logged<T: Clone>(log: &Log<T>, done: impl Fn(&[T]) -> bool) -> Vec<T> {
    for _ in 0..500 {
        if done(&log.lock().unwrap()) {
            break;
        }
        sleep(2.0).await;
    }
    log.lock().unwrap().clone()
}

fn is_client_hello_for(bytes: &[u8], host: &str) -> bool {
    let name = host.as_bytes();
    bytes.first() == Some(&0x16) && bytes.windows(name.len()).any(|w| w == name)
}

fn authorities(tunnels: &[Tunnel]) -> Vec<&str> {
    tunnels.iter().map(|t| t.authority.as_str()).collect()
}

fn all_spoke(tunnels: &[Tunnel]) -> bool {
    !tunnels.is_empty() && tunnels.iter().all(|t| !t.first_bytes.is_empty())
}

#[test]
fn is_not_built_when_no_proxy_is_named() {
    assert!(env_proxy_agent(&env(&[])).is_none());
    assert!(env_proxy_agent(&env(&[("NODE_USE_ENV_PROXY", "1")])).is_none());
}

#[test]
fn is_built_under_node_use_env_proxy_too_which_proxies_node_s_global_agents_but_not_a_client_that_takes_none()
 {
    on_real_timers(async {
        let (proxy_url, tunnels) = tunnel_proxy(200);
        let agent = agent_for(&[("HTTPS_PROXY", &proxy_url), ("NODE_USE_ENV_PROXY", "1")]);
        let host = "wss-primary.slack.example.test";
        attempt(&agent, host, 443, None).await;
        let seen = logged(&tunnels, all_spoke).await;
        assert_eq!(authorities(&seen), [format!("{host}:443")]);
        assert!(is_client_hello_for(&seen[0].first_bytes, host));
    });
}

#[test]
fn tunnels_https_through_https_proxy_and_starts_tls_with_the_origin_inside_the_tunnel() {
    on_real_timers(async {
        let (proxy_url, tunnels) = tunnel_proxy(200);
        let with_credentials = proxy_url.replace("http://", "http://bot:p%40ss@");
        let agent = agent_for(&[("HTTPS_PROXY", &with_credentials)]);
        attempt(&agent, "slack.example.test", 443, None).await;
        let seen = logged(&tunnels, all_spoke).await;
        assert_eq!(authorities(&seen), ["slack.example.test:443"]);
        // base64 of `bot:p@ss`.
        assert_eq!(
            seen[0].proxy_authorization.as_deref(),
            Some("Basic Ym90OnBAc3M=")
        );
        assert!(is_client_hello_for(
            &seen[0].first_bytes,
            "slack.example.test"
        ));
    });
}

#[test]
fn uses_http_proxy_for_https_when_https_proxy_is_unset_as_fetch_s_undici_does() {
    on_real_timers(async {
        let (proxy_url, tunnels) = tunnel_proxy(200);
        let agent = agent_for(&[("HTTP_PROXY", &proxy_url)]);
        attempt(&agent, "files.example.test", 8443, None).await;
        let seen = logged(&tunnels, all_spoke).await;
        assert_eq!(authorities(&seen), ["files.example.test:8443"]);
    });
}

#[test]
fn connects_directly_to_no_proxy_hosts_and_to_loopback() {
    on_real_timers(async {
        let (proxy_url, tunnels) = tunnel_proxy(200);
        let (port, first_bytes) = silent_origin();
        let no_proxy = format!(".corp.test, pinned.test:{port}");
        let agent = agent_for(&[("HTTPS_PROXY", &proxy_url), ("NO_PROXY", &no_proxy)]);

        attempt(&agent, "api.corp.test", port, Some(to_loopback())).await;
        let first = logged(&first_bytes, |seen| !seen.is_empty()).await;
        assert!(is_client_hello_for(&first[0], "api.corp.test"));
        attempt(&agent, "pinned.test", port, Some(to_loopback())).await;
        attempt(&agent, "127.0.0.1", port, None).await;
        assert!(tunnels.lock().unwrap().is_empty());
        assert_eq!(logged(&first_bytes, |seen| seen.len() == 3).await.len(), 3);

        // A port-pinned entry spares only that port, and a suffix entry only names under it.
        attempt(&agent, "pinned.test", 443, None).await;
        attempt(&agent, "notcorp.test", 443, None).await;
        let seen = logged(&tunnels, |seen| seen.len() == 2).await;
        assert_eq!(authorities(&seen), ["pinned.test:443", "notcorp.test:443"]);
    });
}

#[test]
fn fails_the_request_when_the_proxy_refuses_the_tunnel_naming_the_status_but_not_the_credentials() {
    on_real_timers(async {
        let (proxy_url, tunnels) = tunnel_proxy(407);
        let with_credentials = proxy_url.replace("http://", "http://bot:s3cret@");
        let agent = agent_for(&[("HTTPS_PROXY", &with_credentials)]);
        let task = start(async move { attempt(&agent, "slack.example.test", 443, None).await });
        let outcome = task.await;
        assert_eq!(tunnels.lock().unwrap().len(), 1);
        assert!(outcome.contains("407"), "{outcome}");
        assert!(!outcome.contains("s3cret"));
    });
}

// ── reportEnvProxy ─────────────────────────────────────────────────────────

#[derive(Default)]
struct Capture(RefCell<Vec<(&'static str, String, Meta)>>);

impl ProxyLogger for Capture {
    fn info(&self, message: &str, meta: Meta) {
        self.0.borrow_mut().push(("info", message.to_owned(), meta));
    }

    fn warn(&self, message: &str, meta: Meta) {
        self.0.borrow_mut().push(("warn", message.to_owned(), meta));
    }
}

fn text_of(meta: &Meta, key: &str) -> Option<String> {
    match meta.get(key) {
        Some(MetaValue::Data(Value::String(s))) => Some(s.to_string_lossy()),
        _ => None,
    }
}

fn report(setup: &EnvProxySetup) -> Vec<(&'static str, String, Meta)> {
    let capture = Capture::default();
    report_env_proxy(setup, &capture);
    let lines = capture.0.into_inner();
    assert!(!format!("{lines:?}").contains("s3cret"));
    lines
}

#[test]
fn says_nothing_when_no_proxy_is_in_play_or_node_handles_it() {
    assert!(report(&EnvProxySetup::None).is_empty());
    assert!(report(&EnvProxySetup::Node).is_empty());
}

#[test]
fn logs_an_installed_proxy_at_info_without_its_credentials() {
    let lines = report(&installed(route(
        Some("http://user:s3cret@proxy:3128"),
        None,
        "localhost",
    )));
    assert_eq!(lines.len(), 1);
    let (level, _, meta) = &lines[0];
    assert_eq!(*level, "info");
    assert_eq!(
        text_of(meta, "httpsProxy").as_deref(),
        Some("http://proxy:3128")
    );
    assert_eq!(text_of(meta, "noProxy").as_deref(), Some("localhost"));
}

#[test]
fn warns_that_traffic_connects_directly_when_fetch_does_not_read_the_dispatcher() {
    let lines = report(&EnvProxySetup::Unrouted {
        route: route(None, Some("http://user:s3cret@proxy:3128"), "localhost"),
        refused: None,
    });
    assert_eq!(lines.len(), 1);
    let (level, message, meta) = &lines[0];
    assert_eq!(*level, "warn");
    assert_eq!(
        text_of(meta, "httpProxy").as_deref(),
        Some("http://proxy:3128")
    );
    assert_eq!(text_of(meta, "node").as_deref(), Some("v26.15.0"));
    assert!(message.contains("connects directly"));
}

#[test]
fn warns_that_an_unusable_proxy_value_was_set_aside_naming_why_but_never_the_value() {
    let lines = report(&EnvProxySetup::Invalid {
        route: route(Some("http://user:s3cret@[bad"), None, "localhost"),
        reason: "ERR_INVALID_URL".to_owned(),
    });
    assert_eq!(lines.len(), 1);
    let (level, message, meta) = &lines[0];
    assert_eq!(*level, "warn");
    assert_eq!(
        text_of(meta, "httpsProxy").as_deref(),
        Some("(unparseable proxy URL)")
    );
    assert_eq!(text_of(meta, "reason").as_deref(), Some("ERR_INVALID_URL"));
    assert!(message.contains("connects directly"));
}

#[test]
fn names_the_variable_set_aside_next_to_the_proxy_installed_never_its_credentials() {
    let lines = report(&EnvProxySetup::Installed {
        route: route(Some("http://proxy:3128"), None, "localhost"),
        refused: refused(
            "HTTP_PROXY",
            "socks5://user:s3cret@sock:1080",
            "UND_ERR_INVALID_ARG",
        ),
    });
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].0, "info");
    assert_eq!(
        text_of(&lines[0].2, "httpsProxy").as_deref(),
        Some("http://proxy:3128")
    );
    let (level, message, meta) = &lines[1];
    assert_eq!(*level, "warn");
    assert_eq!(text_of(meta, "variable").as_deref(), Some("HTTP_PROXY"));
    assert_eq!(
        text_of(meta, "proxy").as_deref(),
        Some("socks5://sock:1080")
    );
    assert_eq!(
        text_of(meta, "reason").as_deref(),
        Some("UND_ERR_INVALID_ARG")
    );
    assert!(message.starts_with("HTTP_PROXY "));
    assert!(message.contains("http requests connect directly"));
}
