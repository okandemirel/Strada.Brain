//! The names a message gives: the sender's and the assistant's.

use sb_js::{JsError, JsString};

use super::{DirectiveProfile, trim_directive_tail};
use crate::js;

const NAME_INTRO: &str = r"(?:ben\s+|i(?:'|’)m\s+|my name is\s+|ad[ıi]m\s+)([\p{L}]+)";
const EXPLICIT_USER_NAME: &str = r#"(?:benim\s+ad[ıi]m|ad[ıi]m|my\s+name\s+is|i(?:'|’)m|call\s+me)\s+(?:şu|su|as)?\s*["“]?([\p{L}\p{N}][\p{L}\p{N}\s._-]{0,39})"#;
const USER_ADDRESS_NAME: &str = r#"(?:bana|beni)\s+["“]?([\p{L}\p{N}][\p{L}\p{N}\s._-]{0,39})["”]?\s+(?:de|diye\s+(?:çağır|cagir|hitap\s+et)|call\s+me)"#;
const ASSISTANT_NAME: &str = r#"(?:bundan\s+sonra\s+)?(?:senin\s+)?(?:ad[ıi]n|ismin|your\s+name\s+(?:should\s+be|is)|call\s+yourself)\s*(?:şu|su|as)?\s*(?:olsun|olacak|be|is|:|-)?\s*["“]?([\p{L}\p{N}][\p{L}\p{N}\s._-]{0,39})"#;
const ASSISTANT_CALL_NAME: &str = r#"(?:bundan\s+sonra\s+)?kendine\s+(?:şu|su)?\s*["“]?([\p{L}\p{N}][\p{L}\p{N}\s._-]{0,39})["”]?\s+de"#;

/// Strips markdown control characters from a display name the user supplied.
pub fn sanitize_display_name(raw: &JsString) -> Result<JsString, JsError> {
    let text = js::replace(&js::re(r"[*\[\]()#`>!\\<&\r\n]", "g")?, raw, "")?;
    Ok(js::trim(&text))
}

fn first_match(patterns: &[&'static str], text: &JsString) -> Result<Option<JsString>, JsError> {
    for &pattern in patterns {
        if let Some(name) = js::group1(&js::re(pattern, "iu")?, text)? {
            return Ok(Some(name));
        }
    }
    Ok(None)
}

/// The sender's name, when the message gives one that replaces what is stored.
pub(super) fn user_display_name(
    latest: Option<&DirectiveProfile>,
    trimmed: &JsString,
) -> Result<Option<JsString>, JsError> {
    let words = js::split(&js::re(r"\s+", "")?, trimmed)?;
    let single_word = words.len() <= 2 && js::test(&js::re(r"^[\p{L}]{2,20}$", "u")?, trimmed)?;
    let mut name = first_match(
        &[EXPLICIT_USER_NAME, USER_ADDRESS_NAME, NAME_INTRO],
        trimmed,
    )?;
    if name.is_none() && single_word {
        name = Some(trimmed.clone());
    }
    let Some(name) = name else {
        return Ok(None);
    };
    let name = sanitize_display_name(&trim_directive_tail(&name)?)?;
    if name.is_empty() {
        return Ok(None);
    }
    let stored = latest
        .and_then(|p| p.display_name.as_ref())
        .is_some_and(|n| !n.is_empty());
    let replaces = !stored || js::test(&js::re(EXPLICIT_USER_NAME, "iu")?, trimmed)?;
    Ok(replaces.then_some(name))
}

pub(super) fn assistant_name(trimmed: &JsString) -> Result<Option<JsString>, JsError> {
    let Some(name) = first_match(&[ASSISTANT_NAME, ASSISTANT_CALL_NAME], trimmed)? else {
        return Ok(None);
    };
    let name = sanitize_display_name(&trim_directive_tail(&name)?)?.slice(0, Some(40));
    Ok((!name.is_empty()).then_some(name))
}
