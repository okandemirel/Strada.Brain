//! Per-request credentials, and the one response kept for a restart.

use std::cell::RefCell;

use sb_js::json::{Object, Value};
use sb_js::whatwg_url::parse_url;
use sb_rt::date_now;

use super::error::VettedDocument;
use super::fetch_body::normalize_url;

/// How long a response kept for a same-origin restart may be delivered.
pub const VETTED_DOCUMENT_TTL_MS: f64 = 60_000.0;

/// The extra HTTP headers the agent supplied, and the ONE origin they are for.
#[derive(Clone, Debug, PartialEq)]
pub struct OriginCredentials {
    /// `new URL(url).origin` of the target the headers were supplied with.
    pub origin: String,
    pub headers: Object,
}

/// The credential headers a request for `url` may carry, or `None`.
///
/// The request must target the exact origin the credentials were given for, and must not be
/// initiated by another site (`Sec-Fetch-Site` absent, `none` or `same-origin`).
pub fn credential_headers_for_request(
    credentials: Option<&OriginCredentials>,
    url: &str,
    sec_fetch_site: Option<&str>,
) -> Option<Object> {
    let credentials = credentials?;
    if credentials.headers.is_empty() {
        return None;
    }
    if origin_of(url) != credentials.origin {
        return None;
    }
    if sec_fetch_site.is_some_and(|site| site != "none" && site != "same-origin") {
        return None;
    }
    Some(spread(&Value::Object(credentials.headers.clone())))
}

/// The one slot a refused same-origin redirect keeps its vetted response in.
#[derive(Clone, Debug, PartialEq)]
pub struct HeldDocument {
    pub url: String,
    pub document: VettedDocument,
    pub stored_at: f64,
}

pub type VettedSlot = RefCell<Option<HeldDocument>>;

/// Takes the response kept for `url`, if it is the one held and still fresh. A held response of
/// this URL is emptied out either way.
pub fn take_vetted_document(
    slot: &VettedSlot,
    url: &str,
    now: Option<f64>,
) -> Option<VettedDocument> {
    let now = now.unwrap_or_else(date_now);
    if slot.borrow().as_ref()?.url != normalize_url(url) {
        return None;
    }
    let held = slot.borrow_mut().take()?;
    if now - held.stored_at > VETTED_DOCUMENT_TTL_MS {
        return None;
    }
    Some(held.document)
}

pub(crate) fn origin_of(url: &str) -> String {
    parse_url(url, None).map_or_else(|| url.to_owned(), |parsed| parsed.origin)
}

/// `{ ...value }`: the own enumerable properties of an object, array or string.
pub(crate) fn spread(value: &Value) -> Object {
    let mut out = Object::new();
    match value {
        Value::Object(object) => {
            for (name, value) in object.iter() {
                out.insert(name.clone(), value.clone());
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                out.insert(index.to_string(), item.clone());
            }
        }
        Value::String(text) => {
            for (index, unit) in text.units().iter().enumerate() {
                let one = sb_js::JsString::from_units(vec![*unit]);
                out.insert(index.to_string(), Value::String(one));
            }
        }
        _ => {}
    }
    out
}
