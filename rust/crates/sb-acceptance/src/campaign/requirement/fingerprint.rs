//! Fingerprints and ids of `campaign/requirement-identity.ts`.

use std::fmt::Write as _;

use sb_js::JsError;
use sb_js::number::number_to_string;
use sha2::{Digest, Sha256};

use super::normalize::{content_tokens, normalize_wording};

fn hash12(text: &str) -> String {
    let mut hex = String::with_capacity(12);
    for byte in Sha256::digest(text.as_bytes()).iter().take(6) {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// The fingerprint of a wording: what the id is built from.
pub fn wording_fingerprint(text: &str) -> Result<String, JsError> {
    Ok(hash12(&format!("w:{}", normalize_wording(text)?)))
}

/// The fingerprint of the content: two wordings share it exactly when the difference between
/// them is cosmetic. A wording with no content tokens falls back to its exact wording.
pub fn content_fingerprint(text: &str) -> Result<String, JsError> {
    let tokens = content_tokens(text)?;
    if tokens.is_empty() {
        return Ok(format!("exact:{}", wording_fingerprint(text)?));
    }
    Ok(hash12(&format!("c:{}", tokens.join("|"))))
}

/// The subject of a requirement: the part before the audit's diagnostic colon.
pub fn subject_fingerprint(text: &str) -> Result<Option<String>, JsError> {
    let wording = normalize_wording(text)?;
    let subject = match wording.split_once(':') {
        Some((head, _)) if !head.is_empty() => head,
        _ => &wording,
    };
    let tokens = content_tokens(subject)?;
    if tokens.is_empty() {
        return Ok(None);
    }
    Ok(Some(hash12(&format!("s:{}", tokens.join("|")))))
}

/// The id for a wording at a position. Deterministic; no clock, no randomness.
pub fn mint_requirement_id(text: &str, ordinal: f64) -> Result<String, JsError> {
    let n = if ordinal.is_finite() && ordinal > 0.0 {
        ordinal.floor()
    } else {
        1.0
    };
    Ok(format!(
        "req-{:0>3}-{}",
        number_to_string(n),
        wording_fingerprint(text)?
    ))
}
