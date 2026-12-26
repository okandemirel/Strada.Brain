//! The fixed texts a session shows or records.

use std::rc::Rc;

use sb_js::json::Object;
use sb_js::{JsError, JsString, is_js_space};
use sb_log::api_key_redaction::redact_sensitive_text_js;

use crate::agents::message::{Message, content, role_is, user};

use super::Session;

const PROVIDER_FAILURE_NOTICE_PREFIX: &str = "[System: The AI provider (";
/// Enough of a provider error to act on; its full body can carry request ids and org names.
const MAX_PROVIDER_FAILURE_DETAIL_CHARS: i64 = 300;

/// `text.replace(/\s+/g, " ").trim()`.
fn one_line(text: &JsString) -> JsString {
    let mut out: Vec<u16> = Vec::with_capacity(text.len());
    let mut spaced = false;
    for &unit in text.units() {
        if char::from_u32(u32::from(unit)).is_some_and(is_js_space) {
            spaced = !out.is_empty();
            continue;
        }
        if std::mem::take(&mut spaced) {
            out.push(u16::from(b' '));
        }
        out.push(unit);
    }
    JsString::from_units(out)
}

/// The turn that tells the model its provider call failed. It is persisted and resent, so the
/// error is redacted and bounded.
pub fn build_provider_failure_notice(
    provider_name: &str,
    error: &JsString,
) -> Result<JsString, JsError> {
    let detail = one_line(&redact_sensitive_text_js(error)?)
        .slice(0, Some(MAX_PROVIDER_FAILURE_DETAIL_CHARS));
    let mut out = JsString::from(PROVIDER_FAILURE_NOTICE_PREFIX);
    out.push_str(provider_name);
    out.push_str(") failed to respond. Error: ");
    out.push(&detail);
    out.push_str(". You may need to: simplify your current step, reduce the number of tool calls, or skip non-critical analysis. Adapt your approach and continue.]");
    Ok(out)
}

/// A turn written by [`build_provider_failure_notice`]: the system's words.
pub fn is_provider_failure_notice(message: &Object) -> bool {
    role_is(message, "user")
        && content(message).as_str().is_some_and(|text| {
            text.units()
                .starts_with(JsString::from(PROVIDER_FAILURE_NOTICE_PREFIX).units())
        })
}

/// Put the notice on the session, replacing any earlier one.
pub fn replace_provider_failure_notice(
    session: &mut Session,
    provider_name: &str,
    error: &JsString,
) -> Result<(), JsError> {
    session
        .messages
        .retain(|m: &Message| !is_provider_failure_notice(Rc::as_ref(m)));
    session
        .messages
        .push(user(build_provider_failure_notice(provider_name, error)?));
    Ok(())
}

pub fn format_plan_review_message(draft: &JsString) -> JsString {
    let mut out = JsString::from("Plan review requested before execution.\n\n");
    out.push(&JsString::from_units(
        sb_js::trim_units(draft.units()).to_vec(),
    ));
    out.push_str(
        "\n\nReply with your approval or requested changes before write-capable execution continues.",
    );
    out
}
