//! `dashboard/route-segment.ts`: the one percent-decoder for route parameters.

use sb_js::JsString;
use sb_js::uri::decode_uri_component;

/// `decodeURIComponent`, or nothing for an escape that does not decode.
pub fn safe_decode_segment(segment: &str) -> Option<String> {
    decode_uri_component(&JsString::from(segment))
        .ok()
        .map(|decoded| decoded.to_string_lossy())
}
