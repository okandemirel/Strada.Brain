//! `asset-store-cloud.test.ts` and `my-assets-cloud-download.test.ts`.

#![allow(clippy::unwrap_used)]

mod uni3_common;

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_js::JsString;
use sb_log::logger::create_logger;
use sb_net::net::{Fetch, RequestInit, Response, Thrown};
use sb_replay::TempDir;
use sb_rt::{Task, detach, start, yield_now};
use sb_unity::agents::tools::unity::asset_store_cloud::{
    PurchasedPackage, UnityAssetStoreClient, UnityAssetStoreLink,
};
use sb_unity::agents::tools::unity::my_assets_cloud_tool::{MyAssetsCloudTool, mark_downloaded};
use uni3_common::{Net, block, execute};

/// A network that refuses every request.
struct Down;

impl Fetch for Down {
    fn fetch(&self, _: &str, _: RequestInit) -> Task<Result<Response, Thrown>> {
        start(async { Err(Thrown::from(AppError::new("down"))) })
    }
}

const TOKEN_OK: &str = r#"{"access_token":"at-xyz","expires_in":3600}"#;
const PKG: &[u8] = b"not-really-a-tarball-but-bytes-enough";

fn link() -> UnityAssetStoreLink {
    UnityAssetStoreLink::new(
        "rt-1234567890",
        "https://id.test",
        "https://pkg.test",
        "secret",
        1_790_000_000_000.0,
    )
}

fn ok(body: &str) -> (u16, Vec<u8>) {
    (200, body.as_bytes().to_vec())
}

/// Token, then `status` for everything else.
fn refusing(status: u16) -> Rc<Net> {
    Net::new(move |url| {
        if url.contains("oauth2/token") {
            ok(TOKEN_OK)
        } else {
            (status, b"refused".to_vec())
        }
    })
}

/// Answers by URL prefix; anything else is a 404.
fn by_prefix(handlers: &'static [(&'static str, &'static str)]) -> Rc<Net> {
    Net::new(|url| {
        handlers
            .iter()
            .find(|(prefix, _)| url.starts_with(prefix))
            .map_or((404, b"not found".to_vec()), |(_, body)| ok(body))
    })
}

fn client(net: &Rc<Net>) -> Rc<UnityAssetStoreClient> {
    UnityAssetStoreClient::new(link(), Rc::clone(net) as _)
}

fn purchases(net: &Rc<Net>) -> Result<Vec<PurchasedPackage>, (String, String)> {
    let client = client(net);
    let out = block(async move {
        Rc::new(
            client
                .list_purchases(50.0, 0.0)
                .await
                .map_err(|e| (e.name, e.message)),
        )
    });
    out.as_ref().clone()
}

fn download_info(net: &Rc<Net>, id: &str) -> Result<(String, Option<String>), (String, String)> {
    let client = client(net);
    let id = JsString::from(id);
    block(async move {
        client
            .get_download_info(&id)
            .await
            .map(|info| {
                (
                    info.url.to_string_lossy(),
                    info.filename.map(|f| f.to_string_lossy()),
                )
            })
            .map_err(|e| (e.name, e.message))
    })
}

// it: refreshes the token once and reuses it across calls
#[test]
fn the_token_is_refreshed_once() {
    let net = by_prefix(&[
        ("https://id.test/v1/oauth2/token", TOKEN_OK),
        (
            "https://pkg.test/-/api/purchases",
            r#"[{"productId":"1","title":"Brass Gear Pack","publisher":"Acme"}]"#,
        ),
    ]);
    let client = client(&net);
    let (first, second) = block(async move {
        let first = client.list_purchases(50.0, 0.0).await.unwrap();
        let second = client.list_purchases(50.0, 0.0).await.unwrap();
        (first[0].title.to_string_lossy(), second.len())
    });
    assert_eq!(first, "Brass Gear Pack");
    assert_eq!(second, 1);
    let tokens = net
        .seen
        .borrow()
        .iter()
        .filter(|s| s.url.contains("oauth2/token"))
        .count();
    assert_eq!(tokens, 1);
}

// it: sends the packman refresh grant with the stored secret
#[test]
fn the_refresh_grant_carries_the_stored_secret() {
    let net = Net::new(|url| {
        ok(if url.contains("oauth2/token") {
            TOKEN_OK
        } else {
            "[]"
        })
    });
    purchases(&net).unwrap();
    let body = net.seen.borrow()[0].body.clone();
    for part in [
        "grant_type=refresh_token",
        "refresh_token=rt-1234567890",
        "client_id=packman",
        "client_secret=secret",
    ] {
        assert!(body.contains(part), "{body}");
    }
}

// it: maps a 401 on purchases to UnityLinkExpiredError
#[test]
fn a_401_on_purchases_is_an_expired_link() {
    let (name, _) = purchases(&refusing(401)).unwrap_err();
    assert_eq!(name, "UnityLinkExpiredError");
}

// it: searches the kharma catalog with the q parameter
#[test]
fn searches_the_catalog_with_q() {
    let net = Net::new(|_| {
        ok(
            r#"{"total":2,"results":[{"id":50101,"title":"Brass Gear"},{"id":50102,"title":"Gear Workshop"}]}"#,
        )
    });
    let client = client(&net);
    let hits = block(async move {
        client
            .search_store(&JsString::from("brass gear"), 5.0)
            .await
            .unwrap()
            .len()
    });
    assert_eq!(hits, 2);
    let url = net.seen.borrow()[0].url.clone();
    assert!(url.contains("q=brass%20gear"), "{url}");
    assert!(url.contains("rows=5"), "{url}");
    assert!(url.starts_with("https://kharma.unity3d.com/"), "{url}");
}

// it: a 403 on download-info with a fresh token is about the product, not the link
#[test]
fn a_403_on_download_info_is_about_the_product() {
    let (name, message) = download_info(&refusing(403), "999999").unwrap_err();
    assert_eq!(name, "UnityNotEntitledError");
    assert!(message.contains("999999"));
    assert!(message.contains("the Unity link is live"));
    assert!(!message.contains("re-run the Unity Link"));
}

// it: a 401 on download-info still means the link is dead
#[test]
fn a_401_on_download_info_is_an_expired_link() {
    let (name, _) = download_info(&refusing(401), "50101").unwrap_err();
    assert_eq!(name, "UnityLinkExpiredError");
}

// it: reads the signed url out of download-info
#[test]
fn reads_the_signed_url() {
    let net = by_prefix(&[
        ("https://id.test/v1/oauth2/token", TOKEN_OK),
        (
            "https://pkg.test/-/api/legacy-package-download-info/50101",
            r#"{"url":"https://signed.example/pkg.unitypackage?sig=abc","filename":"brass-gear.unitypackage"}"#,
        ),
    ]);
    let (url, filename) = download_info(&net, "50101").unwrap();
    assert!(url.contains("signed.example"));
    assert_eq!(filename.as_deref(), Some("brass-gear.unitypackage"));
}

fn owned(title: &str) -> PurchasedPackage {
    PurchasedPackage {
        product_id: "1".into(),
        title: title.into(),
        publisher: None,
        downloaded_locally: false,
    }
}

// it: flags owned packages present in the local cache, tolerating punctuation drift
#[test]
fn flags_packages_present_in_the_cache() {
    let merged = mark_downloaded(
        &[
            owned("ARCADE FREE Racing Car"),
            owned("Some Gear Workshop Pack"),
        ],
        &[
            "ARCADE - FREE Racing Car".into(),
            "20 Logo Templates".into(),
        ],
    );
    assert!(merged[0].downloaded_locally);
    assert!(!merged[1].downloaded_locally);
}

fn context() -> ToolContext {
    ToolContext {
        project_path: "/p".to_owned(),
        working_directory: "/p".to_owned(),
        ..ToolContext::default()
    }
}

fn tool(net: &Rc<Net>, cached: &'static [&'static str], cache: String) -> MyAssetsCloudTool {
    let client = client(net);
    MyAssetsCloudTool::new(
        Some(Rc::new(move || Ok(Rc::clone(&client)))),
        Some(Rc::new(move || {
            cached.iter().map(|c| (*c).into()).collect()
        })),
        Some(Rc::new(move || cache.clone())),
    )
}

fn ask(net: &Rc<Net>, input: &str) -> ToolExecutionResult {
    execute(tool(net, &[], String::new()), input, context())
}

fn content(result: &ToolExecutionResult) -> String {
    result.content.to_string_lossy()
}

// it: search action lists catalog hits
#[test]
fn the_search_action_lists_hits() {
    let net = by_prefix(&[(
        "https://kharma.unity3d.com/api/en-US/search/results.json",
        r#"{"results":[{"id":50101,"title":"Brass Gear","publisher":"Acme"}]}"#,
    )]);
    let r = ask(&net, r#"{"action":"search","query":"brass gear"}"#);
    assert_ne!(r.is_error, Some(true));
    assert!(content(&r).contains("Brass Gear"));
    assert!(content(&r).contains("50101"));
}

// it: purchases action merges with the local cache flag
#[test]
fn the_purchases_action_merges_the_cache_flag() {
    let net = by_prefix(&[
        ("https://id.test/v1/oauth2/token", TOKEN_OK),
        (
            "https://pkg.test/-/api/purchases",
            r#"[{"productId":"1","title":"ARCADE FREE Racing Car"},{"productId":"2","title":"Unrelated Thing"}]"#,
        ),
    ]);
    let r = execute(
        tool(&net, &["ARCADE - FREE Racing Car"], String::new()),
        r#"{"action":"purchases"}"#,
        context(),
    );
    assert_ne!(r.is_error, Some(true));
    let text = content(&r);
    for part in ["ARCADE FREE Racing Car", "ON DISK", "not downloaded"] {
        assert!(text.contains(part), "{text}");
    }
}

// it: rejects bad actions and missing params cleanly
#[test]
fn rejects_bad_actions_and_missing_params() {
    let net = by_prefix(&[]);
    for input in [
        r#"{"action":"nope"}"#,
        r#"{"action":"search"}"#,
        r#"{"action":"download-info"}"#,
    ] {
        assert_eq!(ask(&net, input).is_error, Some(true), "{input}");
    }
}

// ---- download --------------------------------------------------------------------------------------
fn cdn(body: &'static [u8], status: u16) -> Rc<Net> {
    Net::new(move |url| {
        if url.starts_with("https://id.test/") {
            ok(r#"{"access_token":"at-xyz","expires_in":3600}"#)
        } else if url.contains("legacy-package-download-info") {
            ok(
                r#"{"result":{"download":{"url":"https://cdn.test/signed/gears.unitypackage?sig=1","filename_safe_package_name":"Brass Gear Kit","filename_safe_publisher_name":"Tollgate Tools","filename_safe_category_name":"3D Props"}}}"#,
            )
        } else if url.starts_with("https://cdn.test/") {
            (status, body.to_vec())
        } else {
            (404, b"nope".to_vec())
        }
    })
}

fn download(net: &Rc<Net>, cache: &str) -> Result<(), String> {
    let client = client(net);
    let cache = cache.to_owned();
    block(async move {
        client
            .download_package(&JsString::from("12345"), &cache)
            .await
            .map(|_| ())
            .map_err(|e| e.message)
    })
}

// it: writes the package into Unity's cache layout and hands back the path
#[test]
fn the_package_lands_in_the_cache_layout() {
    let cache = TempDir::new().unwrap();
    let r = execute(
        tool(&cdn(PKG, 200), &[], cache.path()),
        r#"{"action":"download","productId":"12345"}"#,
        context(),
    );
    assert_ne!(r.is_error, Some(true), "{}", content(&r));
    let expected = cache.join("Tollgate Tools/3D Props/Brass Gear Kit.unitypackage");
    assert_eq!(std::fs::read(&expected).unwrap(), PKG);
    // The tool says the path `join` gave it.
    assert!(content(&r).contains(&sb_js::path::join(&[&expected])));
    assert!(content(&r).contains("unity_import_asset_package"));
    assert!(!Path::new(&format!("{expected}.part-{}", std::process::id())).exists());
}

// it: never sends the bearer token to the CDN
#[test]
fn the_cdn_never_sees_the_bearer_token() {
    let cache = TempDir::new().unwrap();
    let net = cdn(PKG, 200);
    download(&net, &cache.path()).unwrap();
    let seen = net.seen.borrow();
    let signed = seen
        .iter()
        .find(|s| s.url.starts_with("https://cdn.test/"))
        .unwrap();
    assert_eq!(signed.authorization, None);
    let info = seen
        .iter()
        .find(|s| s.url.contains("download-info"))
        .unwrap();
    assert_eq!(info.authorization.as_deref(), Some("Bearer at-xyz"));
}

// it: refuses an empty body and writes nothing
#[test]
fn an_empty_body_writes_nothing() {
    let cache = TempDir::new().unwrap();
    let message = download(&cdn(b"", 200), &cache.path()).unwrap_err();
    assert!(message.contains("empty body"), "{message}");
    assert!(!Path::new(&cache.join("Tollgate Tools")).exists());
}

// it: reports a failed download with its status
#[test]
fn a_failed_download_names_its_status() {
    let cache = TempDir::new().unwrap();
    let message = download(&cdn(PKG, 503), &cache.path()).unwrap_err();
    assert!(message.contains("HTTP 503"), "{message}");
}

/// The ticks from the call until each of `calls` concurrent calls has its refusal, while the
/// token request is refused by the network. Recorded from the original with Node 26.15.0.
#[test]
fn a_failed_refresh_reaches_every_caller_on_the_same_tick() {
    for calls in [1_usize, 2, 3] {
        let client = UnityAssetStoreClient::new(link(), Rc::new(Down) as _);
        let seen = block(async move {
            let ticks = Rc::new(Cell::new(0));
            let seen = Rc::new(RefCell::new(Vec::new()));
            let counter = Rc::clone(&ticks);
            let ticker = start(async move {
                for _ in 0..40 {
                    yield_now().await;
                    counter.set(counter.get() + 1);
                }
            });
            for _ in 0..calls {
                let (client, ticks, seen) =
                    (Rc::clone(&client), Rc::clone(&ticks), Rc::clone(&seen));
                let call = start(async move { Rc::new(client.list_purchases(50.0, 0.0).await) });
                detach("caller", async move {
                    assert!(call.await.is_err());
                    seen.borrow_mut().push(ticks.get());
                    Ok(())
                });
            }
            ticker.await;
            seen.take()
        });
        assert_eq!(seen, vec![7; calls]);
    }
}

/// A token reply that is no object: its keys are what `Object.keys` gives.
#[test]
fn the_keys_of_a_token_reply_without_a_token_are_named() {
    let dir = TempDir::new().unwrap();
    let file = dir.join("strada.log");
    create_logger("info", &file).unwrap();
    for (body, keys) in [
        ("\"hé😀\"", "0,1,2,3"),
        ("[7,8]", "0,1"),
        ("{\"b\":1,\"2\":1}", "2,b"),
        ("5", ""),
    ] {
        let net = Net::new(move |_| ok(body));
        assert_eq!(
            purchases(&net).unwrap_err().1,
            "token refresh returned no access_token"
        );
        let text = std::fs::read_to_string(&file).unwrap();
        let last = text.lines().last().unwrap();
        assert!(last.contains(&format!("\"keys\":\"{keys}\"")), "{last}");
    }
}
