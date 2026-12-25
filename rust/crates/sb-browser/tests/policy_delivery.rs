//! `installNetworkPolicy` of `browser-automation.test.ts`, round 11 #16 and #17: what the
//! credentialed sub-resource path delivers.

mod support;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use sb_browser::agents::tools::browser_automation::*;
use support::*;

async fn round11() -> Installed {
    let dns = Dns::strict(&[
        ("trusted.example", PUBLIC_V4),
        ("other.example", "151.101.1.2"),
    ]);
    let api_key = credentials("https://trusted.example", "X-Api-Key", "k-live-0001");
    install(dns, with_credentials(Some(api_key))).await
}

struct Delivered {
    status: f64,
    headers: std::collections::BTreeMap<String, String>,
    content_type: Option<String>,
    spool_path: Option<String>,
    bytes: usize,
    text: String,
}

type Deliveries = Rc<RefCell<Vec<Delivered>>>;

/// A sub-resource route whose `fulfill` reads what it was handed, from the buffer or from the
/// spool file while that file still exists.
fn delivering_route(url: &str, resource_type: &str) -> (Rc<FakeRoute>, Deliveries) {
    let route = FakeRequest::new(url)
        .kind(resource_type)
        .headers(&[("user-agent", "UA/1"), ("sec-fetch-site", "same-origin")])
        .route();
    let delivered: Deliveries = Rc::default();
    let into = delivered.clone();
    *route.on_fulfill.borrow_mut() = Some(Rc::new(move |response: &Fulfillment| {
        let bytes = match &response.path {
            Some(path) => std::fs::read(path).expect("the spool file"),
            None => response.body.as_deref().unwrap_or_default().to_vec(),
        };
        let head = bytes.get(..bytes.len().min(64)).unwrap_or_default();
        into.borrow_mut().push(Delivered {
            status: response.status,
            headers: response.headers.iter().cloned().collect(),
            content_type: response.content_type.clone(),
            spool_path: response.path.clone(),
            bytes: bytes.len(),
            text: String::from_utf8_lossy(head).into_owned(),
        });
    }));
    (route, delivered)
}

#[test]
fn r11_16_a_protected_64_mib_sub_resource_is_delivered_with_its_credential() {
    on_rt(async {
        let at = round11().await;
        let total: u64 = 64 * 1024 * 1024;
        at.net
            .answer(Answer::streamed(total).header("x-served-by", "vault"));

        let (route, delivered) =
            delivering_route("https://trusted.example/vault/4k-trailer.mp4", "media");
        at.ctx.handle(&route).await;

        assert_eq!(route.continued.get(), 0);
        assert!(route.aborted.borrow().is_empty());
        let delivered = delivered.borrow();
        assert_eq!(delivered.len(), 1);
        assert_eq!(delivered[0].bytes as u64, total);
        let spool = delivered[0].spool_path.as_deref().expect("a spool file");
        assert_eq!(delivered[0].status, 200.0);
        assert_eq!(delivered[0].content_type.as_deref(), Some("video/mp4"));
        assert_eq!(
            delivered[0].headers.get("x-served-by").map(String::as_str),
            Some("vault")
        );
        assert_eq!(
            at.net.urls(),
            ["https://trusted.example/vault/4k-trailer.mp4"]
        );
        assert_eq!(
            at.net.headers(0).get("X-Api-Key").map(String::as_str),
            Some("k-live-0001")
        );
        // The spool does not outlive the delivery.
        assert!(!Path::new(spool).exists());
    });
}

#[test]
fn r11_16_a_body_under_the_memory_bound_is_delivered_from_memory() {
    on_rt(async {
        let at = round11().await;
        at.net.answer(Answer::ok("PNGDATA"));
        let (route, delivered) = delivering_route("https://trusted.example/logo.png", "image");
        at.ctx.handle(&route).await;
        let delivered = delivered.borrow();
        assert_eq!(delivered.len(), 1);
        assert_eq!(delivered[0].spool_path, None);
        assert_eq!(delivered[0].text, "PNGDATA");
    });
}

#[test]
fn r11_16_a_body_past_the_spool_bound_is_still_refused_by_content_length() {
    on_rt(async {
        let at = round11().await;
        let declared = (SUBRESOURCE_MAX_SPOOL_BYTES as u64 + 1).to_string();
        at.net
            .answer(Answer::streamed(8 * 1024 * 1024).header("content-length", &declared));

        let route = FakeRequest::new("https://trusted.example/vault/disk-image.iso")
            .kind("media")
            .headers(&[("sec-fetch-site", "same-origin")])
            .route();
        at.ctx.handle(&route).await;

        assert!(route.fulfilled.borrow().is_empty());
        assert_eq!(route.continued.get(), 1);
        let reasons = at.reasons();
        assert!(reasons.contains("without credentials"), "{reasons}");
    });
}

#[test]
fn r11_16_a_large_body_from_a_chain_that_left_the_origin_is_neither_spooled_nor_delivered() {
    on_rt(async {
        let at = round11().await;
        at.net
            .answer(Answer::redirect(302, "https://other.example/mirror/4k.mp4"));
        at.net.answer(Answer::streamed(64 * 1024 * 1024));

        let (route, delivered) = delivering_route("https://trusted.example/vault/4k.mp4", "media");
        at.ctx.handle(&route).await;

        assert!(delivered.borrow().is_empty());
        assert!(route.fulfilled.borrow().is_empty());
        assert_eq!(route.continued.get(), 1);
        for name in at.net.headers(1).keys() {
            assert_ne!(name.to_lowercase(), "x-api-key");
        }
        let reasons = at.reasons();
        assert!(reasons.contains("another origin"), "{reasons}");
    });
}

#[test]
fn r11_17_a_stylesheet_redirected_into_another_directory_is_not_delivered() {
    on_rt(async {
        let at = round11().await;
        at.net.answer(Answer::redirect(
            302,
            "https://trusted.example/assets/v2/style.css",
        ));
        at.net.answer(
            Answer::ok("@font-face{src:url(font.woff2)}").header("content-type", "text/css"),
        );

        let (route, delivered) =
            delivering_route("https://trusted.example/style.css", "stylesheet");
        at.ctx.handle(&route).await;

        assert_ne!(
            relative_base_of("https://trusted.example/style.css"),
            relative_base_of("https://trusted.example/assets/v2/style.css")
        );
        assert!(delivered.borrow().is_empty());
        assert!(route.fulfilled.borrow().is_empty());
        assert_eq!(route.continued.get(), 1);
        let reason = at.reasons();
        assert!(reason.contains("another directory"), "{reason}");
        assert!(
            reason.contains("https://trusted.example/assets/v2/"),
            "{reason}"
        );
    });
}

#[test]
fn r11_17_a_module_script_redirected_into_another_directory_is_not_delivered_either() {
    on_rt(async {
        let at = round11().await;
        at.net.answer(Answer::redirect(
            302,
            "https://trusted.example/build/v9/main.js",
        ));
        at.net.answer(
            Answer::ok(r#"import "./helper.js";"#).header("content-type", "text/javascript"),
        );

        let (route, delivered) = delivering_route("https://trusted.example/main.js", "script");
        at.ctx.handle(&route).await;

        assert!(delivered.borrow().is_empty());
        assert_eq!(route.continued.get(), 1);
        let reason = at.reasons();
        assert!(reason.contains("another directory"), "{reason}");
    });
}

#[test]
fn r11_17_a_redirect_inside_the_same_directory_is_still_flattened_with_the_credential() {
    on_rt(async {
        let at = round11().await;
        at.net.answer(Answer::redirect(
            302,
            "https://trusted.example/app/main.v2.js",
        ));
        at.net.answer(
            Answer::ok(r#"import "./helper.js";"#).header("content-type", "text/javascript"),
        );

        let (route, delivered) = delivering_route("https://trusted.example/app/main.js", "script");
        at.ctx.handle(&route).await;

        let delivered = delivered.borrow();
        assert_eq!(delivered.len(), 1);
        assert_eq!(delivered[0].text, r#"import "./helper.js";"#);
        assert_eq!(
            at.net.headers(1).get("X-Api-Key").map(String::as_str),
            Some("k-live-0001")
        );
        assert_eq!(route.continued.get(), 0);
    });
}

#[test]
fn r11_17_an_image_redirected_into_another_directory_is_still_flattened() {
    on_rt(async {
        let at = round11().await;
        at.net.answer(Answer::redirect(
            302,
            "https://trusted.example/cdn/2026/logo.png",
        ));
        at.net
            .answer(Answer::ok("PNG-V9").header("content-type", "image/png"));

        let (route, delivered) = delivering_route("https://trusted.example/logo.png", "image");
        at.ctx.handle(&route).await;

        let delivered = delivered.borrow();
        assert_eq!(delivered.len(), 1);
        assert_eq!(delivered[0].text, "PNG-V9");
    });
}

#[test]
fn r11_17_a_stylesheet_with_no_redirect_is_delivered_as_before() {
    on_rt(async {
        let at = round11().await;
        at.net.answer(
            Answer::ok("@font-face{src:url(font.woff2)}").header("content-type", "text/css"),
        );

        let (route, delivered) =
            delivering_route("https://trusted.example/assets/v2/style.css", "stylesheet");
        at.ctx.handle(&route).await;

        let delivered = delivered.borrow();
        assert_eq!(delivered.len(), 1);
        assert_eq!(delivered[0].text, "@font-face{src:url(font.woff2)}");
        assert_eq!(route.continued.get(), 0);
    });
}
