//! Cookie scope: `context.cookies(url)` is wider than the rules a browser applies when it builds
//! a `Cookie` header, so whatever it returns is checked again here.

use std::rc::Rc;

use sb_js::date;
use sb_js::json::{Object, Value};
use sb_js::number::to_number;
use sb_js::whatwg_url::parse_url;
use sb_js::{len16, to_lower_case, to_upper_case, trim};
use sb_rt::date_now;

use super::error::BrowserError;
use super::host::{PolicyContext, PolicyCookie, PolicyJarCookie};

/// Request methods that do not change state; Lax cookies ride along on these.
const SAFE_COOKIE_METHODS: [&str; 4] = ["GET", "HEAD", "OPTIONS", "TRACE"];

/// What the `Cookie` header for one hop may contain, beyond the cookie's own scope.
#[derive(Clone, Debug, Default)]
pub struct CookieRequestContext {
    /// The URL the browser asked for.
    pub requested_url: String,
    pub method: String,
    /// True for a top-level document navigation.
    pub top_level_navigation: bool,
    /// Chromium's own `Sec-Fetch-Site`, when it sent one.
    pub sec_fetch_site: Option<String>,
}

fn without_final_dot(text: &str) -> String {
    let lower = to_lower_case(text);
    match lower.strip_suffix('.') {
        Some(cut) => cut.to_owned(),
        None => lower,
    }
}

/// RFC 6265 §5.1.3 domain-match, with Playwright's leading-dot domain convention.
pub fn cookie_domain_matches(host: &str, cookie_domain: &str) -> bool {
    let h = without_final_dot(host);
    let d = without_final_dot(cookie_domain);
    if h.is_empty() || d.is_empty() {
        return false;
    }
    match d.strip_prefix('.') {
        Some(base) => !base.is_empty() && (h == base || h.ends_with(&format!(".{base}"))),
        None => h == d,
    }
}

/// RFC 6265 §5.1.4 path-match.
pub fn cookie_path_matches(request_path: &str, cookie_path: &str) -> bool {
    let req = if request_path.starts_with('/') {
        request_path
    } else {
        "/"
    };
    let cookie = if cookie_path.starts_with('/') {
        cookie_path
    } else {
        "/"
    };
    if req == cookie {
        return true;
    }
    req.strip_prefix(cookie)
        .is_some_and(|rest| cookie.ends_with('/') || rest.starts_with('/'))
}

const PUBLIC_SECOND_LEVEL_LABELS: &[&str] = &[
    "ac", "co", "com", "edu", "gen", "go", "gob", "gouv", "gov", "gv", "id", "in", "info", "int",
    "k12", "lg", "mil", "ne", "net", "nom", "or", "org", "priv", "sch", "web",
];

const KNOWN_PUBLIC_SUFFIXES: &[&str] = &[
    "appspot.com",
    "azurewebsites.net",
    "blob.core.windows.net",
    "blogspot.com",
    "cloudfront.net",
    "firebaseapp.com",
    "fly.dev",
    "github.io",
    "gitlab.io",
    "glitch.me",
    "herokuapp.com",
    "netlify.app",
    "ngrok-free.app",
    "ngrok.io",
    "onrender.com",
    "pages.dev",
    "r2.dev",
    "s3.amazonaws.com",
    "sourceforge.io",
    "storage.googleapis.com",
    "surge.sh",
    "trycloudflare.com",
    "vercel.app",
    "web.app",
    "workers.dev",
];

/// Is `host` a public suffix rather than a registrable domain? Approximated, in the direction
/// that withholds cookies.
pub fn is_likely_public_suffix(host: &str) -> bool {
    let labels: Vec<&str> = host.split('.').filter(|label| !label.is_empty()).collect();
    if labels.len() <= 1 || KNOWN_PUBLIC_SUFFIXES.contains(&host) {
        return true;
    }
    matches!(labels.as_slice(), [second, tld]
        if PUBLIC_SECOND_LEVEL_LABELS.contains(second) && len16(tld) <= 3)
}

/// Same-site in the SameSite sense, schemeful.
pub fn is_same_site_url(hop_url: &str, context_url: &str) -> bool {
    let (Some(hop), Some(site)) = (parse_url(hop_url, None), parse_url(context_url, None)) else {
        return false;
    };
    if hop.protocol != site.protocol {
        return false;
    }
    let h = without_final_dot(&hop.hostname);
    let s = without_final_dot(&site.hostname);
    if h.is_empty() || s.is_empty() {
        return false;
    }
    if h == s {
        return true;
    }
    let (ancestor, descendant) = if len16(&h) < len16(&s) {
        (&h, &s)
    } else {
        (&s, &h)
    };
    descendant.ends_with(&format!(".{ancestor}")) && !is_likely_public_suffix(ancestor)
}

/// A name or value that can be put in a header without changing its meaning.
pub(super) fn is_safe_cookie_field(value: &str) -> bool {
    !value.chars().any(|c| c <= ' ' || c == '\u{7f}' || c == ';')
}

/// Does `cookie` apply to a request for `hop_url` made in `ctx`? (RFC 6265 §5.4)
pub fn cookie_applies_to(
    cookie: &PolicyJarCookie,
    hop_url: &str,
    ctx: &CookieRequestContext,
) -> bool {
    let Some(hop) = parse_url(hop_url, None) else {
        return false;
    };
    if cookie.name.is_empty()
        || !is_safe_cookie_field(&cookie.name)
        || !is_safe_cookie_field(&cookie.value)
    {
        return false;
    }
    // No reported scope: the cookie cannot be shown to belong to this host.
    if !cookie
        .domain
        .as_deref()
        .is_some_and(|domain| !domain.is_empty() && cookie_domain_matches(&hop.hostname, domain))
    {
        return false;
    }
    let path = if hop.pathname.is_empty() {
        "/"
    } else {
        &hop.pathname
    };
    if !cookie_path_matches(path, cookie.path.as_deref().unwrap_or("/")) {
        return false;
    }
    if cookie.secure == Some(true) && hop.protocol != "https:" {
        return false;
    }
    if cookie
        .expires
        .is_some_and(|expires| expires > 0.0 && expires * 1000.0 <= date_now())
    {
        return false;
    }

    // SameSite: Chromium treats a missing attribute as Lax.
    let mode = cookie.same_site.as_deref().unwrap_or("Lax");
    if mode == "None" {
        return true;
    }
    let initiator_same_site = matches!(
        ctx.sec_fetch_site.as_deref(),
        None | Some("none" | "same-origin" | "same-site")
    );
    if initiator_same_site && is_same_site_url(hop_url, &ctx.requested_url) {
        return true;
    }
    // Cross-site: Strict never travels; Lax only on a safe top-level navigation.
    mode == "Lax"
        && ctx.top_level_navigation
        && SAFE_COOKIE_METHODS.contains(&to_upper_case(&ctx.method).as_str())
}

/// The jar's cookies that really apply to `hop_url` in `ctx`, in jar order.
pub fn cookies_for_request(
    jar: &[PolicyJarCookie],
    hop_url: &str,
    ctx: &CookieRequestContext,
) -> Vec<PolicyJarCookie> {
    jar.iter()
        .filter(|cookie| cookie_applies_to(cookie, hop_url, ctx))
        .cloned()
        .collect()
}

/// The `Cookie` header for one hop.
pub(super) async fn cookie_header_for(
    context: Rc<dyn PolicyContext>,
    url: String,
    ctx: CookieRequestContext,
) -> Result<Option<Object>, BrowserError> {
    let jar = context.cookies(&url).await?;
    let cookies = cookies_for_request(&jar, &url, &ctx);
    if cookies.is_empty() {
        return Ok(None);
    }
    let pairs: Vec<String> = cookies
        .iter()
        .map(|c| format!("{}={}", c.name, c.value))
        .collect();
    let mut header = Object::new();
    header.insert("cookie", Value::String(pairs.join("; ").into()));
    Ok(Some(header))
}

/// RFC 6265 §5.1.4 default-path of a URL.
fn default_cookie_path(pathname: &str) -> String {
    match pathname.rsplit_once('/') {
        Some((directory, _)) if !directory.is_empty() => directory.to_owned(),
        _ => "/".to_owned(),
    }
}

/// One `Set-Cookie` header as an `addCookies` entry scoped to the hop that sent it; `None` for a
/// malformed or rejected cookie.
pub fn parse_set_cookie(header: &str, hop_url: &str) -> Option<PolicyCookie> {
    let mut parts = header.split(';');
    let (name, value) = parts.next()?.split_once('=')?;
    let (name, value) = (trim(name), trim(value));
    if name.is_empty() {
        return None;
    }
    let hop = parse_url(hop_url, None)?;

    let mut cookie = PolicyCookie {
        name: name.to_owned(),
        value: value.to_owned(),
        ..PolicyCookie::default()
    };
    let mut domain = None;
    let mut path = None;
    let mut max_age = None;
    let mut expires = None;
    for raw in parts {
        let (attr, attr_value) = match raw.split_once('=') {
            Some((attr, value)) => (attr, trim(value)),
            None => (raw, ""),
        };
        match to_lower_case(trim(attr)).as_str() {
            "domain" => {
                let candidate = to_lower_case(attr_value.strip_prefix('.').unwrap_or(attr_value));
                if candidate.is_empty() {
                    continue;
                }
                let host = to_lower_case(&hop.hostname);
                if host != candidate && !host.ends_with(&format!(".{candidate}")) {
                    return None;
                }
                domain = Some(format!(".{candidate}"));
            }
            "path" => {
                if attr_value.starts_with('/') {
                    path = Some(attr_value.to_owned());
                }
            }
            "max-age" => {
                let seconds = to_number(attr_value);
                if seconds.is_finite() {
                    max_age = Some(seconds);
                }
            }
            "expires" => {
                let at = date::parse(attr_value);
                if at.is_finite() {
                    expires = Some((at / 1000.0).floor());
                }
            }
            "secure" => cookie.secure = Some(true),
            "httponly" => cookie.http_only = Some(true),
            "samesite" => match to_lower_case(attr_value).as_str() {
                "strict" => cookie.same_site = Some("Strict".to_owned()),
                "lax" => cookie.same_site = Some("Lax".to_owned()),
                "none" => cookie.same_site = Some("None".to_owned()),
                _ => {}
            },
            _ => {}
        }
    }
    cookie.expires = match max_age {
        Some(seconds) => Some((date_now() / 1000.0).floor() + seconds),
        None => expires,
    };
    // Domain and path, never `url`: a host-only cookie's domain is the hop's host with no
    // leading dot, its path the header's verbatim or the default-path of the hop.
    cookie.domain = Some(domain.unwrap_or_else(|| to_lower_case(&hop.hostname)));
    cookie.path = Some(path.unwrap_or_else(|| default_cookie_path(&hop.pathname)));
    Some(cookie)
}
