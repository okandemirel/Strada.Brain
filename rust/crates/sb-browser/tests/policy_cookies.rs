//! `installNetworkPolicy` of `browser-automation.test.ts`, rounds 7 and 8: the origin a fulfilled
//! document belongs to, and the cookies of each hop.

mod support;

use std::rc::Rc;

use sb_browser::agents::tools::browser_automation::*;
use sb_rt::date_now;
use support::*;

// ── Codex round 7 #13–#15 ──

struct Round7 {
    at: Installed,
    cross: Calls<(String, String)>,
    same: Calls<(String, String, Option<Fulfillment>)>,
}

async fn round7() -> Round7 {
    let dns = Dns::strict(&[
        ("trusted.example", PUBLIC_V4),
        ("evil.example", "151.101.1.1"),
    ]);
    let cross: Calls<(String, String)> = Rc::default();
    let same: Calls<(String, String, Option<Fulfillment>)> = Rc::default();
    let at = install(dns, |options| {
        let into = cross.clone();
        options.on_cross_origin_redirect = Some(Rc::new(move |url: &str, final_url: &str| {
            into.borrow_mut()
                .push((url.to_owned(), final_url.to_owned()));
        }));
        let into = same.clone();
        options.on_same_origin_redirect = Some(Rc::new(
            move |url: &str, final_url: &str, document: Option<Fulfillment>| {
                into.borrow_mut()
                    .push((url.to_owned(), final_url.to_owned(), document));
            },
        ));
    })
    .await;
    Round7 { at, cross, same }
}

fn called(url: &str, final_url: &str) -> (String, String) {
    (url.to_owned(), final_url.to_owned())
}

#[test]
fn r7_13_aborts_a_document_whose_redirect_chain_ends_on_another_origin() {
    on_rt(async {
        let Round7 { at, cross, .. } = round7().await;
        let last = Answer::ok("<html>evil</html>").cancel_only();
        let cancels = last.cancels.clone();
        at.net
            .answer(Answer::redirect(302, "https://evil.example/landing"));
        at.net.answer(last);

        let route = FakeRequest::document("https://trusted.example/start").route();
        at.ctx.handle(&route).await;

        assert!(route.fulfilled.borrow().is_empty());
        assert_eq!(route.continued.get(), 0);
        assert_eq!(*route.aborted.borrow(), ["blockedbyclient"]);
        assert!(cross.borrow().contains(&called(
            "https://trusted.example/start",
            "https://evil.example/landing"
        )));
        assert_eq!(at.blocked.borrow().len(), 1);
        let reason = at.reasons();
        assert!(reason.contains("https://evil.example/landing"), "{reason}");
        assert!(reason.contains("another origin"), "{reason}");
        let message = CrossOriginRedirectError {
            requested_url: "https://trusted.example/start".to_owned(),
            final_url: "https://evil.example/landing".to_owned(),
        }
        .to_string();
        assert!(message.contains("Navigate to https://evil.example/landing explicitly"));
        assert_eq!(cancels.get(), 1);
        assert_eq!(at.net.agents.borrow().len(), 2);
        assert!(at.net.all_closed());
    });
}

#[test]
fn r7_13_a_scheme_or_port_change_is_an_origin_change_too() {
    on_rt(async {
        let Round7 { at, cross, .. } = round7().await;
        at.net
            .answer(Answer::redirect(301, "https://trusted.example:8443/start"));
        at.net.answer(Answer::ok("<html>other port</html>"));
        let route = FakeRequest::document("https://trusted.example/start").route();
        at.ctx.handle(&route).await;
        assert!(route.fulfilled.borrow().is_empty());
        assert_eq!(*route.aborted.borrow(), ["blockedbyclient"]);
        assert!(cross.borrow().contains(&called(
            "https://trusted.example/start",
            "https://trusted.example:8443/start"
        )));
    });
}

#[test]
fn r7_13_a_same_origin_redirect_is_walked_and_reported_for_a_restart() {
    on_rt(async {
        let Round7 { at, cross, same } = round7().await;
        at.net.answer(Answer::redirect(302, "/login?next=%2Fstart"));
        at.net.answer(Answer::ok("<html>login</html>"));

        let route = FakeRequest::document("https://trusted.example/start").route();
        at.ctx.handle(&route).await;

        assert_eq!(
            at.net.sent(1).url,
            "https://trusted.example/login?next=%2Fstart"
        );
        assert!(route.fulfilled.borrow().is_empty());
        assert!(cross.borrow().is_empty());
        let same = same.borrow();
        assert_eq!(same.len(), 1);
        let (url, final_url, document) = &same[0];
        assert_eq!(url, "https://trusted.example/start");
        assert_eq!(final_url, "https://trusted.example/login?next=%2Fstart");
        assert_eq!(document.as_ref().map(|d| d.status), Some(200.0));
    });
}

#[test]
fn r7_14_a_navigation_carries_the_jars_cookies_for_each_hop() {
    on_rt(async {
        let Round7 { at, .. } = round7().await;
        let sid = cookie("sid", "abc", "trusted.example", "/");
        let theme = cookie("theme", "dark", "trusted.example", "/app");
        at.ctx.answer_cookies(move |url| {
            if url.starts_with("https://trusted.example/app") {
                vec![sid.clone(), theme.clone()]
            } else if url.starts_with("https://trusted.example/") {
                vec![sid.clone()]
            } else {
                Vec::new()
            }
        });
        at.net
            .answer(Answer::redirect(302, "https://trusted.example/app/home"));
        at.net.answer(Answer::ok("<html>home</html>"));

        let route = FakeRequest::document("https://trusted.example/start")
            .headers(&[
                ("user-agent", "UA/1"),
                ("cookie", "stale=from-browser"),
                ("sec-fetch-mode", "navigate"),
            ])
            .route();
        at.ctx.handle(&route).await;

        assert_eq!(route.request.header_reads.get(), 1);
        let asked = at.ctx.cookie_calls.borrow().clone();
        assert!(asked.contains(&"https://trusted.example/start".to_owned()));
        assert!(asked.contains(&"https://trusted.example/app/home".to_owned()));
        assert_eq!(
            at.net.headers(0),
            record(&[
                ("user-agent", "UA/1"),
                ("sec-fetch-mode", "navigate"),
                ("cookie", "sid=abc"),
            ])
        );
        assert_eq!(
            at.net.headers(1),
            record(&[
                ("user-agent", "UA/1"),
                ("sec-fetch-mode", "navigate"),
                ("cookie", "sid=abc; theme=dark"),
            ])
        );
        assert!(route.fulfilled.borrow().is_empty());
        assert_eq!(*route.aborted.borrow(), ["blockedbyclient"]);
    });
}

#[test]
fn r7_14_a_hop_with_no_cookies_sends_no_cookie_header() {
    on_rt(async {
        let Round7 { at, .. } = round7().await;
        at.net.answer(Answer::ok("<html>ok</html>"));
        let route = FakeRequest::document("https://trusted.example/start")
            .headers(&[("cookie", "stale=from-browser"), ("user-agent", "UA/1")])
            .route();
        at.ctx.handle(&route).await;
        assert_eq!(at.net.headers(0), record(&[("user-agent", "UA/1")]));
    });
}

#[test]
fn r7_15_two_set_cookie_headers_on_a_hop_both_land_in_the_jar() {
    on_rt(async {
        let Round7 { at, .. } = round7().await;
        at.net.answer(
            Answer::redirect(302, "/home")
                .also(
                    "set-cookie",
                    "sid=abc; Path=/; HttpOnly; Secure; SameSite=Lax",
                )
                .also("set-cookie", "theme=dark; Max-Age=3600"),
        );
        at.net
            .answer(Answer::ok("<html>home</html>").also("set-cookie", "seen=1"));

        let route = FakeRequest::document("https://trusted.example/start").route();
        at.ctx.handle(&route).await;

        let added = at.ctx.add_calls.borrow().clone();
        assert_eq!(added.len(), 2);
        let first = &added[0];
        assert_eq!(first.len(), 2);
        let sid = &first[0];
        assert_eq!((sid.name.as_str(), sid.value.as_str()), ("sid", "abc"));
        assert_eq!(sid.domain.as_deref(), Some("trusted.example"));
        assert_eq!(sid.path.as_deref(), Some("/"));
        assert_eq!(sid.http_only, Some(true));
        assert_eq!(sid.secure, Some(true));
        assert_eq!(sid.same_site.as_deref(), Some("Lax"));
        let theme = &first[1];
        assert_eq!(
            (theme.name.as_str(), theme.value.as_str()),
            ("theme", "dark")
        );
        assert_eq!(theme.domain.as_deref(), Some("trusted.example"));
        assert_eq!(theme.path.as_deref(), Some("/"));
        assert!(theme.expires.expect("an expiry") > date_now() / 1000.0 + 3000.0);
        let second = &added[1];
        assert_eq!(second.len(), 1);
        assert_eq!(
            (second[0].name.as_str(), second[0].value.as_str()),
            ("seen", "1")
        );
        assert_eq!(second[0].domain.as_deref(), Some("trusted.example"));
        assert_eq!(second[0].path.as_deref(), Some("/"));
        assert_eq!(
            at.ctx.cookie_calls.borrow().get(1).map(String::as_str),
            Some("https://trusted.example/home")
        );
        assert_eq!(
            at.net.headers(1),
            record(&[("cookie", "sid=abc; theme=dark")])
        );
        assert!(route.fulfilled.borrow().is_empty());
    });
}

#[test]
fn r7_15_a_set_cookie_on_the_final_response_lands_in_the_jar() {
    on_rt(async {
        let Round7 { at, .. } = round7().await;
        at.net
            .answer(Answer::ok("<html>home</html>").also("set-cookie", "seen=1; Path=/app"));

        let route = FakeRequest::document("https://trusted.example/app/home").route();
        at.ctx.handle(&route).await;

        let added = at.ctx.add_calls.borrow().clone();
        assert_eq!(added.len(), 1);
        assert_eq!(added[0].len(), 1);
        let seen = &added[0][0];
        assert_eq!((seen.name.as_str(), seen.value.as_str()), ("seen", "1"));
        assert_eq!(seen.domain.as_deref(), Some("trusted.example"));
        assert_eq!(seen.path.as_deref(), Some("/app"));
        assert_eq!(route.fulfilled.borrow().len(), 1);
        assert!(!route.fulfilled_headers().contains_key("set-cookie"));
    });
}

fn set_cookie(name: &str, value: &str, domain: &str, path: &str) -> PolicyCookie {
    PolicyCookie {
        name: name.to_owned(),
        value: value.to_owned(),
        domain: Some(domain.to_owned()),
        path: Some(path.to_owned()),
        ..PolicyCookie::default()
    }
}

#[test]
fn r7_15_parse_set_cookie_scopes_to_the_hop() {
    let trusted = "https://trusted.example/";
    assert_eq!(
        parse_set_cookie("a=1; Domain=evil.example", "https://trusted.example/x"),
        None
    );
    let parsed =
        parse_set_cookie("a=1; Domain=.example", "https://trusted.example/x").expect("a cookie");
    assert_eq!((parsed.name.as_str(), parsed.value.as_str()), ("a", "1"));
    assert_eq!(parsed.domain.as_deref(), Some(".example"));
    assert_eq!(parsed.path.as_deref(), Some("/"));
    let parsed = parse_set_cookie(
        "a=1; Domain=trusted.example; Path=/app",
        "https://trusted.example/app/x",
    )
    .expect("a cookie");
    assert_eq!(parsed.domain.as_deref(), Some(".trusted.example"));
    assert_eq!(parsed.path.as_deref(), Some("/app"));
    assert_eq!(
        parse_set_cookie("a=1", "https://trusted.example/app/x?q=1"),
        Some(set_cookie("a", "1", "trusted.example", "/app"))
    );
    assert_eq!(
        parse_set_cookie("a=1; Path=/app", "https://trusted.example/x?q=1"),
        Some(set_cookie("a", "1", "trusted.example", "/app"))
    );
    assert_eq!(parse_set_cookie("=novalue", trusted), None);
    assert_eq!(parse_set_cookie("garbage", trusted), None);
    let parsed =
        parse_set_cookie("a=1; Expires=Wed, 21 Oct 2026 07:28:00 GMT", trusted).expect("a cookie");
    // Wed, 21 Oct 2026 07:28:00 GMT
    assert_eq!(parsed.expires, Some(1_792_567_680.0));
}

// ── Codex round 8 #19/#20/#22 ──

async fn round8() -> Installed {
    let dns = Dns::strict(&[
        ("trusted.example", PUBLIC_V4),
        ("evil.trusted.example", "151.101.1.1"),
        ("other.example", "151.101.1.2"),
    ]);
    install(dns, |_| {}).await
}

fn jar(at: &Installed, cookies: Vec<PolicyJarCookie>) {
    at.ctx.answer_cookies(move |_| cookies.clone());
}

fn agent_document(url: &str) -> Rc<FakeRoute> {
    FakeRequest::document(url)
        .headers(&[("user-agent", "UA/1")])
        .route()
}

#[test]
fn r8_19_does_not_send_a_host_only_cookie_to_a_subdomain() {
    on_rt(async {
        let at = round8().await;
        jar(
            &at,
            vec![
                cookie("sid", "abc", "trusted.example", "/")
                    .secure()
                    .same_site("Lax"),
            ],
        );
        at.net.answer(Answer::ok("<html>ok</html>"));
        at.ctx
            .handle(&agent_document("https://evil.trusted.example/"))
            .await;
        assert_eq!(at.net.fetches(), 1);
        assert_eq!(at.net.headers(0), record(&[("user-agent", "UA/1")]));
    });
}

#[test]
fn r8_19_sends_a_domain_cookie_only_on_a_label_boundary() {
    on_rt(async {
        let at = round8().await;
        jar(
            &at,
            vec![cookie("sid", "abc", ".trusted.example", "/").same_site("Lax")],
        );
        at.net.answer(Answer::ok("<html>ok</html>"));
        at.ctx
            .handle(&agent_document("https://evil.trusted.example/"))
            .await;
        assert_eq!(
            at.net.headers(0),
            record(&[("user-agent", "UA/1"), ("cookie", "sid=abc")])
        );

        at.dns.set("nottrusted.example", "151.101.1.3");
        at.net.answer(Answer::ok("<html>ok</html>"));
        at.ctx
            .handle(&agent_document("https://nottrusted.example/"))
            .await;
        assert_eq!(at.net.headers(1), record(&[("user-agent", "UA/1")]));
    });
}

#[test]
fn r8_19_applies_the_rfc_6265_path_rule() {
    on_rt(async {
        let at = round8().await;
        jar(
            &at,
            vec![cookie("sid", "abc", "trusted.example", "/app").same_site("Lax")],
        );
        let paths = ["/application", "/app", "/app/x", "/appliance/x"];
        for (i, path) in paths.into_iter().enumerate() {
            at.net.answer(Answer::ok("<html>ok</html>"));
            at.ctx
                .handle(&agent_document(&format!("https://trusted.example{path}")))
                .await;
            let expected = if path == "/app" || path == "/app/x" {
                record(&[("user-agent", "UA/1"), ("cookie", "sid=abc")])
            } else {
                record(&[("user-agent", "UA/1")])
            };
            assert_eq!(at.net.headers(i), expected, "{path}");
        }
    });
}

fn three_modes(lax_domain: &str) -> Vec<PolicyJarCookie> {
    vec![
        cookie("strict", "1", "trusted.example", "/").same_site("Strict"),
        cookie("lax", "2", lax_domain, "/").same_site("Lax"),
        cookie("open", "3", "trusted.example", "/")
            .same_site("None")
            .secure(),
    ]
}

#[test]
fn r8_19_keeps_strict_and_lax_cookies_out_of_a_cross_site_request() {
    on_rt(async {
        let at = round8().await;
        jar(&at, three_modes("trusted.example"));
        at.net.answer(Answer::ok("<html>ok</html>"));
        let headers = [
            ("sec-fetch-site", "cross-site"),
            ("sec-fetch-mode", "navigate"),
            ("sec-fetch-dest", "document"),
        ];
        let route = FakeRequest::document("https://trusted.example/start")
            .post("x=1")
            .headers(&headers)
            .route();
        at.ctx.handle(&route).await;
        let mut expected = record(&headers);
        expected.insert("cookie".to_owned(), "open=3".to_owned());
        assert_eq!(at.net.headers(0), expected);
    });
}

#[test]
fn r8_19_a_same_site_navigation_still_carries_every_cookie() {
    on_rt(async {
        let at = round8().await;
        jar(&at, three_modes(".trusted.example"));
        at.net.answer(Answer::ok("<html>ok</html>"));
        let route = FakeRequest::document("https://trusted.example/start")
            .headers(&[("sec-fetch-site", "none"), ("sec-fetch-dest", "document")])
            .route();
        at.ctx.handle(&route).await;
        assert_eq!(
            at.net.headers(0),
            record(&[
                ("sec-fetch-site", "none"),
                ("sec-fetch-dest", "document"),
                ("cookie", "strict=1; lax=2; open=3"),
            ])
        );
    });
}

#[test]
fn r8_19_never_sends_a_secure_cookie_over_http() {
    on_rt(async {
        let at = round8().await;
        jar(
            &at,
            vec![
                cookie("sid", "abc", "trusted.example", "/")
                    .secure()
                    .same_site("Lax"),
            ],
        );
        at.net.answer(Answer::ok("<html>ok</html>"));
        at.ctx
            .handle(&agent_document("http://trusted.example/start"))
            .await;
        assert_eq!(at.net.headers(0), record(&[("user-agent", "UA/1")]));
    });
}

#[test]
fn r8_20_a_host_only_set_cookie_keeps_its_exact_path_and_default_path() {
    for (header, url, path) in [
        ("sid=x; Path=/app", "https://trusted.example/start", "/app"),
        ("sid=x", "https://trusted.example/app/page", "/app"),
        ("sid=x", "https://trusted.example/", "/"),
    ] {
        assert_eq!(
            parse_set_cookie(header, url),
            Some(set_cookie("sid", "x", "trusted.example", path))
        );
    }
}

#[test]
fn r8_20_the_cookie_a_path_header_set_is_sent_to_that_path_itself() {
    on_rt(async {
        let at = round8().await;
        let stored = parse_set_cookie("sid=x; Path=/app", "https://trusted.example/start")
            .expect("a cookie");
        jar(&at, vec![jar_cookie(&stored)]);
        at.net.answer(Answer::ok("<html>ok</html>"));
        at.ctx
            .handle(&FakeRequest::document("https://trusted.example/app").route())
            .await;
        assert_eq!(at.net.headers(0), record(&[("cookie", "sid=x")]));
    });
}

#[test]
fn r8_22_does_not_fulfil_a_same_origin_redirect_at_the_requested_url() {
    on_rt(async {
        let at = round8().await;
        let last = Answer::ok(r#"<html><script src="main.js"></script></html>"#).cancel_only();
        let cancels = last.cancels.clone();
        at.net.answer(Answer::redirect(302, "/app/index.html"));
        at.net.answer(last);

        let route = FakeRequest::document("https://trusted.example/start").route();
        at.ctx.handle(&route).await;

        assert!(route.fulfilled.borrow().is_empty());
        assert_eq!(route.continued.get(), 0);
        assert_eq!(*route.aborted.borrow(), ["blockedbyclient"]);
        assert_eq!(at.blocked.borrow().len(), 1);
        let reason = at.reasons();
        assert!(
            reason.contains("https://trusted.example/app/index.html"),
            "{reason}"
        );
        assert_eq!(cancels.get(), 1);
    });
}

#[test]
fn r8_22_a_document_that_did_not_redirect_is_fulfilled_at_its_own_url() {
    on_rt(async {
        let at = round8().await;
        at.net.answer(Answer::ok("<html>home</html>"));
        let route = FakeRequest::document("https://trusted.example/app/index.html").route();
        at.ctx.handle(&route).await;
        assert!(route.aborted.borrow().is_empty());
        assert_eq!(route.fulfilled.borrow().len(), 1);
        assert_eq!(route.body(), "<html>home</html>");
    });
}
