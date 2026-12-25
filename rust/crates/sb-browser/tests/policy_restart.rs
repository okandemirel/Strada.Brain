//! `installNetworkPolicy` of `browser-automation.test.ts`, round 9 #12–#14 at the hop: the
//! cookie context follows each hop, and the vetted response of a refused same-origin redirect is
//! delivered at the restart.

mod support;

use std::rc::Rc;

use sb_browser::agents::tools::browser_automation::*;
use support::*;

// ── Codex round 9 #12/#13 at the hop ──

async fn hop_policy() -> Installed {
    install(Dns::strict(&[("trusted.example", PUBLIC_V4)]), |_| {}).await
}

fn jar(at: &Installed, cookies: Vec<PolicyJarCookie>) {
    at.ctx.answer_cookies(move |_| cookies.clone());
}

fn sent_cookie(at: &Installed, hop: usize) -> Option<String> {
    at.net.headers(hop).get("cookie").cloned()
}

#[test]
fn r9_12_a_strict_cookie_does_not_follow_an_https_to_http_redirect() {
    on_rt(async {
        let at = hop_policy().await;
        jar(
            &at,
            vec![
                cookie("strict", "1", "trusted.example", "/").same_site("Strict"),
                cookie("lax", "2", "trusted.example", "/").same_site("Lax"),
            ],
        );
        at.net
            .answer(Answer::redirect(302, "http://trusted.example/next"));
        at.net.answer(Answer::ok("<html>next</html>"));

        let route = FakeRequest::document("https://trusted.example/start")
            .headers(&[("sec-fetch-site", "none"), ("sec-fetch-dest", "document")])
            .route();
        at.ctx.handle(&route).await;

        assert_eq!(sent_cookie(&at, 0).as_deref(), Some("strict=1; lax=2"));
        assert_eq!(sent_cookie(&at, 1).as_deref(), Some("lax=2"));
    });
}

async fn submit(status: u16) -> Installed {
    let at = hop_policy().await;
    jar(
        &at,
        vec![cookie("lax", "2", "trusted.example", "/").same_site("Lax")],
    );
    at.net.answer(Answer::redirect(status, "/landing"));
    at.net.answer(Answer::ok("<html>landing</html>"));
    let route = FakeRequest::document("https://trusted.example/submit")
        .post("x=1")
        .headers(&[
            ("sec-fetch-site", "cross-site"),
            ("sec-fetch-dest", "document"),
        ])
        .route();
    at.ctx.handle(&route).await;
    at
}

#[test]
fn r9_13_a_cross_site_post_303_get_landing_receives_the_lax_cookie() {
    on_rt(async {
        let at = submit(303).await;
        assert_eq!(sent_cookie(&at, 0), None);
        assert_eq!(sent_cookie(&at, 1).as_deref(), Some("lax=2"));
        assert_eq!(at.net.sent(1).method, "GET");
    });
}

#[test]
fn r9_13_a_cross_site_post_307_post_receives_no_lax_cookie() {
    on_rt(async {
        let at = submit(307).await;
        assert_eq!(sent_cookie(&at, 0), None);
        assert_eq!(sent_cookie(&at, 1), None);
        assert_eq!(at.net.sent(1).method, "POST");
    });
}

// ── Codex round 9 #14 (the vetted response is reused) ──

struct Stash {
    at: Installed,
    slot: Rc<VettedSlot>,
    /// `(url, finalUrl, hasDocument)`.
    reported: Calls<(String, String, bool)>,
}

/// The session's single-slot stash, wired as the tool wires it.
async fn stash() -> Stash {
    let dns = Dns::strict(&[
        ("trusted.example", PUBLIC_V4),
        ("other.example", "151.101.1.2"),
    ]);
    let slot: Rc<VettedSlot> = Rc::default();
    let reported: Calls<(String, String, bool)> = Rc::default();
    let at = install(dns, |options| {
        let into = reported.clone();
        let held = slot.clone();
        options.on_same_origin_redirect = Some(Rc::new(
            move |url: &str, final_url: &str, document: Option<Fulfillment>| {
                into.borrow_mut()
                    .push((url.to_owned(), final_url.to_owned(), document.is_some()));
                *held.borrow_mut() = document.map(|document| HeldDocument {
                    url: final_url.to_owned(),
                    document,
                    stored_at: sb_rt::date_now(),
                });
            },
        ));
        let held = slot.clone();
        options.take_vetted_document = Some(Rc::new(move |url: &str| {
            take_vetted_document(&held, url, None)
        }));
    })
    .await;
    Stash { at, slot, reported }
}

fn document(url: &str) -> Rc<FakeRoute> {
    FakeRequest::document(url).route()
}

/// `/start` redirects to the receipt, which answers `body`.
async fn refuse_start(at: &Installed, body: Answer) -> Rc<FakeRoute> {
    at.net.answer(Answer::redirect(302, "/receipt/once"));
    at.net.answer(body);
    let route = document("https://trusted.example/start");
    at.ctx.handle(&route).await;
    route
}

const RECEIPT: &str = "https://trusted.example/receipt/once";

#[test]
fn r9_14_a_single_use_destination_is_requested_once_and_delivered_at_the_restart() {
    on_rt(async {
        let Stash { at, reported, .. } = stash().await;
        let body = Answer::ok("<html>receipt</html>").header("x-served-by", "app");
        let start = refuse_start(&at, body).await;
        assert_eq!(*start.aborted.borrow(), ["blockedbyclient"]);
        assert_eq!(at.net.fetches(), 2);
        assert_eq!(
            *reported.borrow(),
            [(
                "https://trusted.example/start".to_owned(),
                RECEIPT.to_owned(),
                true
            )]
        );

        // What the restart would get if it asked again: gone.
        at.net
            .answer(Answer::ok("GONE — MUST NOT BE FETCHED").status(410));
        let restart = document(RECEIPT);
        at.ctx.handle(&restart).await;

        assert_eq!(at.net.fetches(), 2);
        assert!(restart.aborted.borrow().is_empty());
        assert_eq!(restart.fulfilled.borrow().len(), 1);
        assert_eq!(restart.fulfillment().status, 200.0);
        assert_eq!(restart.body(), "<html>receipt</html>");
        assert_eq!(
            restart.fulfilled_headers(),
            record(&[("content-type", "text/html"), ("x-served-by", "app")])
        );
    });
}

#[test]
fn r9_14_the_kept_response_is_delivered_once() {
    on_rt(async {
        let Stash { at, .. } = stash().await;
        refuse_start(&at, Answer::ok("<html>receipt</html>")).await;

        at.ctx.handle(&document(RECEIPT)).await;
        assert_eq!(at.net.fetches(), 2);

        at.net.answer(Answer::ok("<html>fresh</html>"));
        let again = document(RECEIPT);
        at.ctx.handle(&again).await;
        assert_eq!(at.net.fetches(), 3);
        assert_eq!(again.body(), "<html>fresh</html>");
    });
}

#[test]
fn r9_14_the_kept_response_is_only_delivered_at_its_own_url() {
    on_rt(async {
        let Stash { at, slot, .. } = stash().await;
        refuse_start(&at, Answer::ok("<html>receipt</html>")).await;
        assert_eq!(
            slot.borrow().as_ref().map(|held| held.url.clone()),
            Some(RECEIPT.to_owned())
        );

        at.net.answer(Answer::ok("<html>elsewhere</html>"));
        let other = document("https://trusted.example/elsewhere");
        at.ctx.handle(&other).await;
        assert_eq!(at.net.fetches(), 3);
        assert_eq!(other.body(), "<html>elsewhere</html>");
    });
}

#[test]
fn r9_14_a_cross_origin_redirect_keeps_nothing() {
    on_rt(async {
        let Stash { at, slot, reported } = stash().await;
        let landing = Answer::ok("<html>landing</html>").cancel_only();
        let cancels = landing.cancels.clone();
        at.net
            .answer(Answer::redirect(302, "https://other.example/landing"));
        at.net.answer(landing);

        at.ctx
            .handle(&document("https://trusted.example/start"))
            .await;
        assert!(reported.borrow().is_empty());
        assert!(slot.borrow().is_none());
        assert_eq!(cancels.get(), 1);
    });
}
