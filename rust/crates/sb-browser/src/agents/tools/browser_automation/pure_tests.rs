//! The functions that need no browser, on the inputs drawn by `pure.ts`
//! (rust/fixtures/sb-browser/W6-BRW).

use std::path::PathBuf;

use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome, assert_replay, object};

use super::actions::{looks_like_expression, validate_script};
use super::cookies::{
    CookieRequestContext, cookie_applies_to, cookie_domain_matches, cookie_path_matches,
    is_likely_public_suffix, is_safe_cookie_field, is_same_site_url, parse_set_cookie,
};
use super::credentials::{OriginCredentials, credential_headers_for_request, origin_of};
use super::fetch_body::{normalize_url, relative_base_of, scheme_of};
use super::host::PolicyJarCookie;
use super::policy::may_flatten_redirect;

fn text(value: Option<&Value>) -> Option<String> {
    value?.as_str().map(|s| s.to_string_lossy())
}

fn flag(value: Option<&Value>) -> Option<bool> {
    match value {
        Some(Value::Bool(b)) => Some(*b),
        _ => None,
    }
}

fn number(value: Option<&Value>) -> Option<f64> {
    match value {
        Some(Value::Number(n)) => Some(*n),
        _ => None,
    }
}

fn answer(op: &str, input: &[Value], expected: &Value) -> Value {
    let string = |at: usize| text(input.get(at)).unwrap_or_default();
    match op {
        "parseSetCookie" => {
            let Some(cookie) = parse_set_cookie(&string(0), &string(1)) else {
                return Value::Null;
            };
            let mut out = Object::new();
            out.insert("name", cookie.name.as_str());
            out.insert("value", cookie.value.as_str());
            for (name, value) in [
                ("url", cookie.url),
                ("domain", cookie.domain),
                ("path", cookie.path),
                ("sameSite", cookie.same_site),
            ] {
                if let Some(value) = value {
                    out.insert(name, value.as_str());
                }
            }
            for (name, value) in [("httpOnly", cookie.http_only), ("secure", cookie.secure)] {
                if let Some(value) = value {
                    out.insert(name, Value::Bool(value));
                }
            }
            if let Some(expires) = cookie.expires {
                let from = number(expected.get("expires").and_then(|e| e.get("from")));
                let now = (sb_rt::date_now() / 1000.0).floor();
                out.insert(
                    "expires",
                    match from {
                        Some(from) if (expires - now - from).abs() <= 1.0 => {
                            object([("from", Value::Number(from))])
                        }
                        _ => Value::Number(expires),
                    },
                );
            }
            Value::Object(out)
        }
        "cookieAppliesTo" => {
            let at = |name: &str| input[0].get(name);
            let cookie = PolicyJarCookie {
                name: text(at("name")).unwrap_or_default(),
                value: text(at("value")).unwrap_or_default(),
                domain: text(at("domain")),
                path: text(at("path")),
                expires: number(at("expires")),
                http_only: flag(at("httpOnly")),
                secure: flag(at("secure")),
                same_site: text(at("sameSite")),
            };
            let at = |name: &str| input[2].get(name);
            let context = CookieRequestContext {
                requested_url: text(at("requestedUrl")).unwrap_or_default(),
                method: text(at("method")).unwrap_or_default(),
                top_level_navigation: flag(at("topLevelNavigation")).unwrap_or_default(),
                sec_fetch_site: text(at("secFetchSite")),
            };
            Value::Bool(cookie_applies_to(&cookie, &string(1), &context))
        }
        "cookieDomainMatches" => Value::Bool(cookie_domain_matches(&string(0), &string(1))),
        "cookiePathMatches" => Value::Bool(cookie_path_matches(&string(0), &string(1))),
        "isLikelyPublicSuffix" => Value::Bool(is_likely_public_suffix(&string(0))),
        "isSameSiteUrl" => Value::Bool(is_same_site_url(&string(0), &string(1))),
        "isSafeCookieField" => Value::Bool(is_safe_cookie_field(&string(0))),
        "urls" => {
            let url = string(0);
            let all = [
                normalize_url(&url),
                origin_of(&url),
                scheme_of(&url),
                relative_base_of(&url),
            ];
            Value::Array(
                all.iter()
                    .map(|s| Value::String(s.as_str().into()))
                    .collect(),
            )
        }
        "mayFlattenRedirect" => {
            Value::Bool(may_flatten_redirect(&string(0), &string(1), &string(2)))
        }
        "credentialHeadersForRequest" => {
            let credentials = OriginCredentials {
                origin: text(input[0].get("origin")).unwrap_or_default(),
                headers: match input[0].get("headers") {
                    Some(Value::Object(headers)) => headers.clone(),
                    _ => Object::new(),
                },
            };
            let site = text(input.get(2));
            credential_headers_for_request(Some(&credentials), &string(1), site.as_deref())
                .map_or(Value::Null, Value::Object)
        }
        "script" => {
            let script = string(0);
            let refusal = validate_script(&script).expect("the patterns");
            Value::Array(vec![
                refusal.map_or(Value::Null, |reason| Value::String(reason.into())),
                Value::Bool(looks_like_expression(&script).expect("the patterns")),
            ])
        }
        other => panic!("no function {other}"),
    }
}

fn run(case: &Case) -> Outcome {
    let (Value::Array(input), Outcome::Ok(expected)) = (&case.input, &case.expect) else {
        panic!("{}: a case of another shape", case.name);
    };
    Outcome::Ok(answer(&case.op, input, expected))
}

#[test]
fn every_drawn_input_gets_the_answer_of_the_original() {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-browser/W6-BRW");
    assert_replay(&folder.join("pure.json"), run);
    // Other recordings, named by the caller (`SB_SEED=… record.mjs pure.ts <file>`).
    if let Ok(file) = std::env::var("SB_BROWSER_PURE") {
        assert_replay(&folder.join(file), run);
    }
}
