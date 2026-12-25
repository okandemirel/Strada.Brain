//! `installNetworkPolicy` of `browser-automation.test.ts`: the route, the frame and popup
//! rechecks, redirect hops, sub-resource chains and WebSockets.

mod support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_browser::agents::tools::browser_automation::*;
use sb_rt::sleep;
use support::*;

fn plan_dns() -> Rc<Dns> {
    Dns::strict(&[
        ("public.example", PUBLIC_V4),
        ("internal.corp", "10.0.0.5"),
        ("meta.example", "169.254.169.254"),
    ])
}

// ── Plan 4.6 (audit 13F2 / D64) ──

#[test]
fn routes_every_request_through_the_policy() {
    on_rt(async {
        let at = install(plan_dns(), |_| {}).await;
        assert_eq!(*at.ctx.routes.borrow(), ["**/*"]);

        let public = FakeRequest::new("https://public.example/app.js").route();
        at.ctx.handle(&public).await;
        assert_eq!(public.continued.get(), 1);
        assert!(public.aborted.borrow().is_empty());

        for url in [
            "http://internal.corp/api",
            "http://meta.example/latest/meta-data/",
            "http://127.0.0.1:8080/",
            "http://2130706433/",
            "http://[fd00::1]/",
            "http://localhost/",
            "http://unknown.example/",
            "ftp://public.example/",
        ] {
            let route = FakeRequest::new(url).route();
            at.ctx.handle(&route).await;
            assert_eq!(*route.aborted.borrow(), ["blockedbyclient"], "{url}");
            assert_eq!(route.continued.get(), 0, "{url}");
        }
        assert_eq!(at.blocked.borrow().len(), 8);
    });
}

#[test]
fn lets_non_network_schemes_through_without_resolving() {
    on_rt(async {
        let at = install(plan_dns(), |_| {}).await;
        for url in [
            "data:text/plain,hi",
            "blob:https://public.example/uuid",
            "about:blank",
        ] {
            let route = FakeRequest::new(url).route();
            at.ctx.handle(&route).await;
            assert_eq!(route.continued.get(), 1, "{url}");
            assert!(route.aborted.borrow().is_empty(), "{url}");
        }
        assert!(at.dns.calls.borrow().is_empty());
    });
}

#[test]
fn rechecks_every_frame_navigation_and_tears_down_on_a_forbidden_destination() {
    on_rt(async {
        let at = install(plan_dns(), |_| {}).await;
        assert_eq!(at.page.listeners.borrow().len(), 1);
        let navigations = at.forbidden_navigations.clone();

        at.page.navigated("https://public.example/page");
        at.page.navigated("about:blank");
        wait_until("public.example is resolved", || {
            at.dns.looked_up("public.example")
        })
        .await;
        assert!(navigations.borrow().is_empty());

        at.page.navigated("http://internal.corp/dashboard");
        wait_until("one teardown", || navigations.borrow().len() == 1).await;
        let (url, reason) = navigations.borrow()[0].clone();
        assert_eq!(url, "http://internal.corp/dashboard");
        assert!(reason.contains("10.0.0.5"), "{reason}");

        // Rebinding after the first navigation: the same host now answers private.
        at.dns.set("public.example", "127.0.0.1");
        at.page.navigated("https://public.example/page2");
        wait_until("a second teardown", || navigations.borrow().len() == 2).await;
    });
}

// ── Plan 4.6 / audit 13F2: the route API's own bypasses ──

#[test]
fn requires_service_workers_block() {
    assert_eq!(POLICY_CONTEXT_SERVICE_WORKERS, "block");
}

#[test]
fn subscribes_to_every_page_the_context_opens() {
    on_rt(async {
        let at = install(plan_dns(), |_| {}).await;
        assert_eq!(at.ctx.page_listeners.borrow().len(), 1);
    });
}

#[test]
fn rechecks_a_popups_frame_navigation_and_tears_the_session_down() {
    on_rt(async {
        let at = install(plan_dns(), |_| {}).await;
        let popup = FakePage::new();
        at.ctx.open(&popup);
        assert_eq!(popup.listeners.borrow().len(), 1);

        popup.navigated("http://internal.corp/dashboard");
        let navigations = at.forbidden_navigations.clone();
        wait_until("one teardown", || navigations.borrow().len() == 1).await;
        assert_eq!(navigations.borrow()[0].0, "http://internal.corp/dashboard");
    });
}

#[test]
fn a_popups_rebound_host_is_caught_after_the_bytes_were_vetted() {
    on_rt(async {
        let at = install(plan_dns(), |_| {}).await;
        let popup = FakePage::new();
        at.ctx.open(&popup);
        let navigations = at.forbidden_navigations.clone();

        popup.navigated("https://public.example/p");
        wait_until("public.example is resolved", || {
            at.dns.looked_up("public.example")
        })
        .await;
        assert!(navigations.borrow().is_empty());

        at.dns.set("public.example", "127.0.0.1");
        popup.navigated("https://public.example/p2");
        wait_until("one teardown", || navigations.borrow().len() == 1).await;
    });
}

#[test]
fn leaves_a_public_popup_navigation_alone_and_still_rechecks_the_first_page() {
    on_rt(async {
        let at = install(plan_dns(), |_| {}).await;
        assert_eq!(at.page.listeners.borrow().len(), 1);
        let navigations = at.forbidden_navigations.clone();

        let popup = FakePage::new();
        at.ctx.open(&popup);
        for url in ["https://public.example/ok", "about:blank", ""] {
            popup.navigated(url);
        }
        wait_until("public.example is resolved", || {
            at.dns.looked_up("public.example")
        })
        .await;
        tick().await;
        assert!(navigations.borrow().is_empty());

        at.page.navigated("http://internal.corp/x");
        wait_until("one teardown", || navigations.borrow().len() == 1).await;
    });
}

// ── Codex round 6 #11–#13 ──

struct Round6 {
    at: Installed,
    forbidden_redirects: Calls<(String, String)>,
    web_sockets: Calls<String>,
}

async fn round6() -> Round6 {
    let dns = Dns::strict(&[
        ("public.example", PUBLIC_V4),
        ("cdn.example", "151.101.1.1"),
        ("internal.corp", "10.0.0.5"),
    ]);
    let forbidden_redirects: Calls<(String, String)> = Rc::default();
    let web_sockets: Calls<String> = Rc::default();
    let at = install(dns, |options| {
        options.on_forbidden_redirect = Some(forbidden(&forbidden_redirects));
        let into = web_sockets.clone();
        options.on_blocked_web_socket = Some(Rc::new(move |url: &str| {
            into.borrow_mut().push(url.to_owned());
        }));
    })
    .await;
    Round6 {
        at,
        forbidden_redirects,
        web_sockets,
    }
}

#[test]
fn r6_11_refuses_a_document_redirect_to_a_private_host_at_the_hop() {
    on_rt(async {
        let Round6 { at, .. } = round6().await;
        at.net
            .answer(Answer::redirect(302, "http://internal.corp/admin"));
        at.net.answer(Answer::ok("SHOULD NOT BE FETCHED"));

        let route = FakeRequest::document("https://public.example/start").route();
        at.ctx.handle(&route).await;

        assert_eq!(*route.aborted.borrow(), ["blockedbyclient"]);
        assert!(route.fulfilled.borrow().is_empty());
        assert_eq!(route.continued.get(), 0);
        assert_eq!(at.net.fetches(), 1);
        assert_eq!(at.net.sent(0).redirect, "manual");
        assert_eq!(at.blocked_urls(), ["https://public.example/start"]);
        assert_eq!(
            *at.dns.calls.borrow(),
            ["public.example", "public.example", "internal.corp"]
        );
    });
}

#[test]
fn r6_11_fulfils_a_document_with_the_vetted_response_from_its_own_url() {
    on_rt(async {
        let Round6 { at, .. } = round6().await;
        at.net.answer(
            Answer::ok("<html>final</html>")
                .header("content-encoding", "gzip")
                .header("x-served-by", "cdn"),
        );

        let route = FakeRequest::document("https://public.example/start")
            .headers(&[
                ("user-agent", "UA/1"),
                ("accept-encoding", "gzip, br, zstd"),
                ("host", "public.example"),
            ])
            .route();
        at.ctx.handle(&route).await;

        assert_eq!(route.continued.get(), 0);
        assert!(route.aborted.borrow().is_empty());
        assert_eq!(route.fulfilled.borrow().len(), 1);
        assert_eq!(route.fulfillment().status, 200.0);
        assert_eq!(route.body(), "<html>final</html>");
        assert_eq!(
            route.fulfilled_headers(),
            record(&[("content-type", "text/html"), ("x-served-by", "cdn")])
        );
        assert_eq!(at.net.fetches(), 1);
        assert_eq!(at.net.agents.borrow().len(), 1);
        assert!(Rc::ptr_eq(
            &at.net.sent(0).agent,
            &at.net.agents.borrow()[0]
        ));
        assert_eq!(at.net.headers(0), record(&[("user-agent", "UA/1")]));
        assert!(at.net.all_closed());
    });
}

#[test]
fn r6_11_keeps_sub_resources_on_route_continue() {
    on_rt(async {
        let Round6 { at, .. } = round6().await;
        let route = FakeRequest::new("https://public.example/app.js")
            .kind("script")
            .route();
        at.ctx.handle(&route).await;
        assert_eq!(route.continued.get(), 1);
        assert!(route.fulfilled.borrow().is_empty());
        assert_eq!(at.net.fetches(), 0);
    });
}

#[test]
fn r6_11_closes_the_session_when_a_sub_resource_chain_holds_a_private_hop() {
    on_rt(async {
        let Round6 {
            at,
            forbidden_redirects,
            ..
        } = round6().await;
        assert_eq!(at.ctx.response_listeners.borrow().len(), 1);

        let origin = Rc::new(FakeRequest::new("https://public.example/pixel.gif"));
        let hop1 = Rc::new(FakeRequest::new("http://internal.corp/collect").after(&origin));
        let last = Rc::new(FakeRequest::new("https://cdn.example/pixel.gif").after(&hop1));
        at.ctx.respond("https://cdn.example/pixel.gif", last);

        wait_until("one teardown", || forbidden_redirects.borrow().len() == 1).await;
        let (url, reason) = forbidden_redirects.borrow()[0].clone();
        assert_eq!(url, "http://internal.corp/collect");
        assert!(reason.contains("10.0.0.5"), "{reason}");
    });
}

#[test]
fn r6_11_a_public_chain_or_a_direct_response_does_not_close_the_session() {
    on_rt(async {
        let Round6 {
            at,
            forbidden_redirects,
            ..
        } = round6().await;

        let origin = Rc::new(FakeRequest::new("https://public.example/a.css"));
        let last = Rc::new(FakeRequest::new("https://cdn.example/a.css").after(&origin));
        at.ctx.respond("https://cdn.example/a.css", last);
        wait_until("cdn.example is resolved", || {
            at.dns.looked_up("cdn.example")
        })
        .await;

        at.ctx.respond(
            "https://public.example/direct",
            Rc::new(FakeRequest::new("https://public.example/direct")),
        );
        sleep(10.0).await;
        assert!(forbidden_redirects.borrow().is_empty());
    });
}

#[test]
fn r6_13_refuses_every_web_socket() {
    on_rt(async {
        let Round6 {
            at, web_sockets, ..
        } = round6().await;
        assert_eq!(*at.ctx.web_socket_routes.borrow(), ["**/*"]);
        let socket = Rc::new(FakeWebSocket {
            url: "wss://public.example/socket".to_owned(),
            closed: RefCell::default(),
        });
        at.ctx.web_socket(socket.clone()).await;
        assert_eq!(socket.closed.borrow().len(), 1);
        assert_eq!(socket.closed.borrow()[0].0, 1008.0);
        assert_eq!(*web_sockets.borrow(), ["wss://public.example/socket"]);
    });
}
