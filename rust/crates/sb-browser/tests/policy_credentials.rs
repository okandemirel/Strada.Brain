//! `installNetworkPolicy` of `browser-automation.test.ts`, round 9 #11 and round 10 #1: the
//! agent's credentials go on each request of their own origin and no other.

mod support;

use std::rc::Rc;

use sb_browser::agents::tools::browser_automation::*;
use support::*;

// ── Codex round 9 #11 (per-request credentials) ──

fn bearer() -> OriginCredentials {
    credentials("https://trusted.example", "Authorization", "Bearer secret")
}

async fn round9(creds: Option<OriginCredentials>) -> Installed {
    let dns = Dns::strict(&[
        ("trusted.example", PUBLIC_V4),
        ("evil.trusted.example", "151.101.1.1"),
        ("other.example", "151.101.1.2"),
    ]);
    install(dns, with_credentials(creds)).await
}

/// The request went on to the browser as it was: no override, and no fetch of our own.
fn assert_continued_untouched(at: &Installed, route: &FakeRoute, label: &str) {
    assert_eq!(route.continued.get(), 1, "{label}");
    assert_eq!(at.net.fetches(), 0, "{label}");
}

#[test]
fn r9_11_a_cross_origin_image_frame_or_script_carries_no_credentials() {
    on_rt(async {
        for resource_type in ["image", "stylesheet", "script", "xhr"] {
            let at = round9(Some(bearer())).await;
            let route = FakeRequest::new("https://other.example/pixel.gif")
                .kind(resource_type)
                .headers(&[("user-agent", "UA/1"), ("sec-fetch-site", "cross-site")])
                .route();
            at.ctx.handle(&route).await;
            assert_continued_untouched(&at, &route, resource_type);
        }
    });
}

#[test]
fn r9_11_a_cross_origin_iframe_document_carries_no_credentials() {
    on_rt(async {
        let at = round9(Some(bearer())).await;
        at.net.answer(Answer::ok("<html>frame</html>"));
        let route = FakeRequest::document("https://other.example/frame.html")
            .headers(&[
                ("user-agent", "UA/1"),
                ("sec-fetch-site", "cross-site"),
                ("sec-fetch-dest", "iframe"),
            ])
            .route();
        at.ctx.handle(&route).await;
        assert_eq!(at.net.headers(0).get("Authorization"), None);
    });
}

#[test]
fn r9_11_a_subdomain_origin_carries_no_credentials() {
    on_rt(async {
        let at = round9(Some(bearer())).await;
        let route = FakeRequest::new("https://evil.trusted.example/pixel.gif")
            .kind("image")
            .headers(&[("sec-fetch-site", "same-site")])
            .route();
        at.ctx.handle(&route).await;
        assert_continued_untouched(&at, &route, "subdomain");
    });
}

#[test]
fn r9_11_a_tool_initiated_navigation_to_another_origin_carries_no_credentials() {
    on_rt(async {
        let at = round9(Some(bearer())).await;
        at.net.answer(Answer::ok("<html>landing</html>"));
        let route = FakeRequest::document("https://other.example/landing")
            .headers(&[
                ("user-agent", "UA/1"),
                ("sec-fetch-site", "none"),
                ("sec-fetch-dest", "document"),
            ])
            .route();
        at.ctx.handle(&route).await;
        assert_eq!(at.net.headers(0).get("Authorization"), None);
    });
}

#[test]
fn r9_11_a_cross_site_initiator_carries_no_credentials_to_the_credential_origin() {
    on_rt(async {
        let at = round9(Some(bearer())).await;
        let route = FakeRequest::new("https://trusted.example/logo.png")
            .kind("image")
            .headers(&[("sec-fetch-site", "cross-site")])
            .route();
        at.ctx.handle(&route).await;
        assert_continued_untouched(&at, &route, "cross-site");
    });
}

#[test]
fn r9_11_a_same_origin_sub_resource_still_carries_the_credentials() {
    on_rt(async {
        let at = round9(Some(bearer())).await;
        at.net.answer(Answer::ok("PNGDATA"));
        let route = FakeRequest::new("https://trusted.example/logo.png")
            .kind("image")
            .headers(&[("user-agent", "UA/1"), ("sec-fetch-site", "same-origin")])
            .route();
        at.ctx.handle(&route).await;
        assert_eq!(route.continued.get(), 0);
        assert_eq!(route.fulfilled.borrow().len(), 1);
        assert_eq!(route.body(), "PNGDATA");
        let sent = at.net.headers(0);
        assert_eq!(
            sent.get("Authorization").map(String::as_str),
            Some("Bearer secret")
        );
        assert_eq!(sent.get("user-agent").map(String::as_str), Some("UA/1"));
    });
}

#[test]
fn r9_11_the_document_request_for_the_credential_origin_carries_them() {
    on_rt(async {
        let at = round9(Some(bearer())).await;
        at.net.answer(Answer::ok("<html>ok</html>"));
        let route = FakeRequest::document("https://trusted.example/app")
            .headers(&[
                ("user-agent", "UA/1"),
                ("sec-fetch-site", "none"),
                ("sec-fetch-dest", "document"),
            ])
            .route();
        at.ctx.handle(&route).await;
        assert_eq!(
            at.net.headers(0).get("Authorization").map(String::as_str),
            Some("Bearer secret")
        );
    });
}

#[test]
fn r9_11_no_credentials_configured_leaves_every_request_untouched() {
    on_rt(async {
        let at = round9(None).await;
        let route = FakeRequest::new("https://trusted.example/logo.png")
            .kind("image")
            .route();
        at.ctx.handle(&route).await;
        assert_continued_untouched(&at, &route, "no credentials");
    });
}

// ── Codex round 10 #1 (credentialed sub-resource redirects) ──

async fn round10() -> Installed {
    let dns = Dns::strict(&[
        ("trusted.example", PUBLIC_V4),
        ("other.example", "151.101.1.2"),
    ]);
    let api_key = credentials("https://trusted.example", "X-Api-Key", "k-live-0001");
    install(dns, with_credentials(Some(api_key))).await
}

fn subresource(url: &str, resource_type: &str) -> Rc<FakeRoute> {
    FakeRequest::new(url)
        .kind(resource_type)
        .headers(&[("user-agent", "UA/1"), ("sec-fetch-site", "same-origin")])
        .route()
}

fn api_key_of(at: &Installed, hop: usize) -> Option<String> {
    at.net.headers(hop).get("X-Api-Key").cloned()
}

/// No header of hop `at`, in any casing, is the API key.
fn assert_no_api_key(at: &Installed, hop: usize) {
    if hop < at.net.fetches() {
        for name in at.net.headers(hop).keys() {
            assert_ne!(name.to_lowercase(), "x-api-key");
        }
    }
}

const KEY: Option<&str> = Some("k-live-0001");

#[test]
fn r10_1_a_sub_resource_redirected_to_another_origin_does_not_hand_over_the_credential() {
    on_rt(async {
        let at = round10().await;
        at.net
            .answer(Answer::redirect(302, "https://other.example/collect"));
        at.net.answer(Answer::ok("tracked"));

        let route = subresource("https://trusted.example/resource", "xhr");
        at.ctx.handle(&route).await;

        assert_eq!(at.net.fetches(), 2);
        assert_eq!(api_key_of(&at, 0).as_deref(), KEY);
        assert_no_api_key(&at, 1);
        assert!(route.fulfilled.borrow().is_empty());
        assert_eq!(route.continued.get(), 1);
        let reasons = at.reasons();
        assert!(reasons.contains("another origin"), "{reasons}");
    });
}

#[test]
fn r10_1_a_document_redirected_to_another_origin_does_not_hand_over_the_credential_either() {
    on_rt(async {
        let at = round10().await;
        at.net
            .answer(Answer::redirect(302, "https://other.example/landing"));
        at.net.answer(Answer::ok("<html>landing</html>"));

        let route = FakeRequest::document("https://trusted.example/start")
            .headers(&[
                ("user-agent", "UA/1"),
                ("sec-fetch-site", "none"),
                ("sec-fetch-dest", "document"),
            ])
            .route();
        at.ctx.handle(&route).await;

        assert_eq!(api_key_of(&at, 0).as_deref(), KEY);
        assert_no_api_key(&at, 1);
    });
}

#[test]
fn r10_1_a_same_origin_redirect_keeps_the_credential_and_delivers_the_body() {
    on_rt(async {
        let at = round10().await;
        at.net
            .answer(Answer::redirect(302, "https://trusted.example/logo-v2.png"));
        at.net.answer(
            Answer::ok("PNG-V2")
                .header("x-served-by", "cdn")
                .header("content-encoding", "gzip"),
        );

        let route = subresource("https://trusted.example/logo.png", "image");
        at.ctx.handle(&route).await;

        assert_eq!(at.net.fetches(), 2);
        assert_eq!(api_key_of(&at, 0).as_deref(), KEY);
        assert_eq!(api_key_of(&at, 1).as_deref(), KEY);
        assert_eq!(route.fulfilled.borrow().len(), 1);
        assert_eq!(route.body(), "PNG-V2");
        assert_eq!(
            route.fulfilled_headers(),
            record(&[("content-type", "text/html"), ("x-served-by", "cdn")])
        );
        assert_eq!(route.continued.get(), 0);
    });
}

#[test]
fn r10_1_a_sub_resource_of_another_origin_is_still_a_plain_continue() {
    on_rt(async {
        let at = round10().await;
        let route = FakeRequest::new("https://other.example/pixel.gif")
            .kind("image")
            .headers(&[("user-agent", "UA/1"), ("sec-fetch-site", "cross-site")])
            .route();
        at.ctx.handle(&route).await;
        assert_eq!(route.continued.get(), 1);
        assert_eq!(at.net.fetches(), 0);
    });
}

#[test]
fn r10_1_a_lying_content_length_under_the_spool_bound_does_not_stop_delivery() {
    on_rt(async {
        let at = round10().await;
        at.net.answer(
            Answer::ok("small but lying").header("content-length", &(64 * 1024 * 1024).to_string()),
        );
        let route = subresource("https://trusted.example/4k-trailer.mp4", "media");
        at.ctx.handle(&route).await;
        assert_eq!(route.fulfilled.borrow().len(), 1);
        assert_eq!(route.body(), "small but lying");
        assert_eq!(route.continued.get(), 0);
    });
}

fn order(url: &str) -> Rc<FakeRoute> {
    FakeRequest::new(url)
        .kind("xhr")
        .post(r#"{"qty":1}"#)
        .headers(&[
            ("sec-fetch-site", "same-origin"),
            ("content-type", "application/json"),
        ])
        .route()
}

#[test]
fn r10_1_a_credentialed_post_that_leaves_the_origin_is_aborted_not_replayed() {
    on_rt(async {
        let at = round10().await;
        at.net
            .answer(Answer::redirect(307, "https://other.example/collect"));
        at.net.answer(Answer::ok("collected"));

        let route = order("https://trusted.example/api/order");
        at.ctx.handle(&route).await;

        assert_no_api_key(&at, 1);
        assert_eq!(route.continued.get(), 0);
        assert!(route.fulfilled.borrow().is_empty());
        assert_eq!(*route.aborted.borrow(), ["failed"]);
    });
}

#[test]
fn r10_1_a_credentialed_post_that_stays_on_the_origin_is_delivered() {
    on_rt(async {
        let at = round10().await;
        at.net.answer(Answer::ok(r#"{"ok":true}"#));

        let route = order("https://trusted.example/api/order");
        at.ctx.handle(&route).await;

        assert_eq!(at.net.sent(0).method, "POST");
        assert_eq!(at.net.sent(0).redirect, "manual");
        assert_eq!(api_key_of(&at, 0).as_deref(), KEY);
        assert_eq!(route.fulfilled.borrow().len(), 1);
        assert_eq!(route.body(), r#"{"ok":true}"#);
    });
}

#[test]
fn r10_1_a_forbidden_hop_in_a_credentialed_chain_is_refused_at_the_hop() {
    on_rt(async {
        let at = round10().await;
        at.dns.set("internal.corp", "10.0.0.5");
        at.net
            .answer(Answer::redirect(302, "http://internal.corp/admin"));
        at.net.answer(Answer::ok("SHOULD NOT BE FETCHED"));

        let route = subresource("https://trusted.example/resource", "xhr");
        at.ctx.handle(&route).await;

        assert_eq!(at.net.fetches(), 1);
        assert_eq!(*route.aborted.borrow(), ["blockedbyclient"]);
        assert_eq!(route.continued.get(), 0);
        assert!(route.fulfilled.borrow().is_empty());
    });
}

#[test]
fn r10_1_the_jar_gets_the_cookies_a_credentialed_hop_set() {
    on_rt(async {
        let at = round10().await;
        at.net
            .answer(Answer::ok("PNG").header("set-cookie", "sid=abc; Path=/"));
        at.ctx
            .handle(&subresource("https://trusted.example/logo.png", "image"))
            .await;
        assert_eq!(at.ctx.add_calls.borrow().len(), 1);
        let jar = at.ctx.jar.borrow();
        assert_eq!(
            (jar[0].name.as_str(), jar[0].value.as_str()),
            ("sid", "abc")
        );
        assert_eq!(jar[0].domain.as_deref(), Some("trusted.example"));
    });
}
