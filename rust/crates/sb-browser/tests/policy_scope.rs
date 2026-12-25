//! `relativeBaseOf`, `isSameSiteUrl` and `isLikelyPublicSuffix` of `browser-automation.test.ts`.

use sb_browser::agents::tools::browser_automation::*;
use sb_js::whatwg_url::parse_url;

// ── relativeBaseOf, Codex round 11 #17 ──

#[test]
fn relative_base_is_the_origin_plus_the_directory() {
    let base = relative_base_of;
    assert_eq!(base("https://a.example/style.css"), "https://a.example/");
    assert_eq!(
        base("https://a.example/assets/v2/style.css"),
        "https://a.example/assets/v2/"
    );
    assert_eq!(
        base("https://a.example/assets/v2/other.css?v=3#x"),
        "https://a.example/assets/v2/"
    );
    assert_eq!(
        base("https://a.example/assets/v2/"),
        "https://a.example/assets/v2/"
    );
    assert_ne!(
        base("https://b.example/style.css"),
        base("https://a.example/style.css")
    );
    assert_eq!(base("not a url"), "not a url");
}

#[test]
fn relative_base_agrees_with_the_browsers_own_resolution() {
    let resolved = |base: &str| parse_url("font.woff2", Some(base)).expect("a URL").href;
    for (base, url) in [
        ("https://a.example/style.css", "https://a.example/other.css"),
        (
            "https://a.example/assets/style.css",
            "https://a.example/assets/deep.css?v=2",
        ),
    ] {
        assert_eq!(
            relative_base_of(base) == relative_base_of(url),
            resolved(base) == resolved(url)
        );
    }
}

// ── Codex round 9 #12 ──

#[test]
fn r9_12_a_scheme_change_is_a_site_change() {
    assert!(!is_same_site_url(
        "http://trusted.example/next",
        "https://trusted.example/start"
    ));
    assert!(!is_same_site_url(
        "https://trusted.example/next",
        "http://trusted.example/start"
    ));
    assert!(is_same_site_url(
        "http://trusted.example/next",
        "http://trusted.example/start"
    ));
}

#[test]
fn r9_12_a_public_suffix_is_not_a_site_of_its_own() {
    for (hop, context, same) in [
        ("https://foo.github.io/a", "https://github.io/b", false),
        ("https://github.io/b", "https://foo.github.io/a", false),
        (
            "https://shop.example.co.uk/a",
            "https://example.co.uk/b",
            true,
        ),
        ("https://example.co.uk/a", "https://co.uk/b", false),
        ("https://example.com/a", "https://com/b", false),
        (
            "https://bucket.s3.amazonaws.com/a",
            "https://s3.amazonaws.com/b",
            false,
        ),
    ] {
        assert_eq!(is_same_site_url(hop, context), same, "{hop} {context}");
    }
}

#[test]
fn r9_12_is_likely_public_suffix_classifies_the_ancestors() {
    for host in [
        "com",
        "uk",
        "co.uk",
        "com.au",
        "ac.uk",
        "github.io",
        "vercel.app",
        "s3.amazonaws.com",
    ] {
        assert!(is_likely_public_suffix(host), "{host}");
    }
    for host in [
        "example.com",
        "example.co.uk",
        "foo.github.io",
        "trusted.example",
        "a.b.example.com",
    ] {
        assert!(!is_likely_public_suffix(host), "{host}");
    }
}

#[test]
fn r9_12_a_registrable_domain_and_its_subdomains_are_one_site() {
    for (hop, context) in [
        ("https://www.example.com/a", "https://example.com/b"),
        ("https://example.com/a", "https://deep.www.example.com/b"),
        ("https://trusted.example/a", "https://trusted.example/b"),
        ("https://a.example.com:8443/a", "https://example.com/b"),
    ] {
        assert!(is_same_site_url(hop, context), "{hop} {context}");
    }
}

#[test]
fn r9_12_sibling_subdomains_stay_cross_site() {
    assert!(!is_same_site_url(
        "https://a.example.com/x",
        "https://b.example.com/y"
    ));
}

#[test]
fn r9_12_a_garbage_url_is_never_same_site() {
    assert!(!is_same_site_url("not a url", "https://trusted.example/"));
    assert!(!is_same_site_url("https://trusted.example/", "not a url"));
}
