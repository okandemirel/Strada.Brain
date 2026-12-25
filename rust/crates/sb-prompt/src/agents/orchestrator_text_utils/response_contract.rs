//! The exact-literal response contract.

use sb_js::{JsError, JsString};

use super::sanitize_preference_text;
use super::strip_visible_provider_artifacts;
use crate::js;

const EXACT_PATTERNS: [&str; 3] = [
    r#"\b(?:say|write|reply|respond|answer|output)\s+exactly\s*[:\-]\s*["“]?([^"\n]+?)["”]?\s*$"#,
    r#"\b(?:reply|respond|answer|output|write)\s+(?:with\s+)?only\s*[:\-]\s*["“]?([^"\n]+?)["”]?\s*$"#,
    r#"\b(?:yalnızca|yalnizca|sadece)\s*[:\-]\s*["“]?([^"\n]+?)["”]?\s*(?:yaz|söyle|soyle|cevap\s+ver|yanıtla)?\s*$"#,
];

/// The literal a prompt asks to be answered with.
pub fn extract_exact_response_literal(prompt: &JsString) -> Result<Option<JsString>, JsError> {
    for pattern in EXACT_PATTERNS {
        let Some(captured) = js::group1(&js::re(pattern, "iu")?, prompt)? else {
            continue;
        };
        let literal = sanitize_preference_text(&captured, 120)?;
        let literal = js::replace(&js::re(r#"^["“”'`]+|["“”'`]+$"#, "g")?, &literal, "")?;
        let literal = js::trim(&literal);
        if !literal.is_empty() {
            return Ok(Some(literal));
        }
    }
    Ok(None)
}

pub fn build_exact_response_directive(prompt: &JsString) -> Result<JsString, JsError> {
    let Some(literal) = extract_exact_response_literal(prompt)? else {
        return Ok(JsString::new());
    };
    Ok(js::concat(&[
        &js::units("\n## STRICT RESPONSE CONTRACT\nThe user requested an exact output literal: \""),
        literal.units(),
        &js::units(
            "\"\n- The visible final answer must be exactly that literal.\n- Do not add extra words, quotes, markdown, prefixes, suffixes, or explanations.\n",
        ),
    ]))
}

pub fn apply_visible_response_contract(
    prompt: &JsString,
    response_text: &JsString,
) -> Result<JsString, JsError> {
    Ok(match extract_exact_response_literal(prompt)? {
        Some(literal) => literal,
        None => strip_visible_provider_artifacts(response_text),
    })
}
