//! `channels/confirmation-payload.ts`: confirmation prompts that fit every platform's limits.

use sb_js::number::number_to_string;
use sb_js::{JsString, slice16};

/// The value every caller treats as "the user did not answer".
pub const CONFIRMATION_NOT_ANSWERED: &str = "timeout";

/// `confirm_` plus 12 hex characters of a UUID.
pub fn short_confirmation_id(uuid: &str) -> String {
    format!("confirm_{}", slice16(&uuid.replace('-', ""), 0, Some(12)))
}

/// The button payload for option `index` of a prompt.
pub fn encode_confirmation_choice(confirm_id: &str, index: f64) -> String {
    format!("{confirm_id}:{}", number_to_string(index))
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConfirmationChoice {
    pub confirm_id: String,
    pub index: f64,
}

/// `<id>:<non-negative integer>`, or `None` for anything else.
pub fn decode_confirmation_choice(data: &str) -> Option<ConfirmationChoice> {
    let (confirm_id, raw) = data.rsplit_once(':')?;
    if confirm_id.is_empty() || !(1..=3).contains(&sb_js::len16(raw)) {
        return None;
    }
    if !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(ConfirmationChoice {
        confirm_id: confirm_id.to_owned(),
        index: sb_js::number::to_number(raw),
    })
}

/// The option a clicked index names.
pub fn confirmation_option_at<T>(options: &[T], index: f64) -> Option<&T> {
    if index.is_finite() && index.trunc() == index && index >= 0.0 && index < options.len() as f64 {
        options.get(index as usize)
    } else {
        None
    }
}

/// `text` cut to at most `max` UTF-16 units, ending in an ellipsis when cut, without splitting a
/// surrogate pair.
pub fn fit_text(text: &JsString, max: f64) -> JsString {
    let len = text.len() as f64;
    if len <= max {
        return text.clone();
    }
    // `slice` and `charCodeAt` take a number through ToIntegerOrInfinity; the casts below do the
    // same (NaN is 0, the infinities saturate).
    if max <= 1.0 {
        return text.slice(0, Some(if max > 0.0 { max as i64 } else { 0 }));
    }
    let mut end = max - 1.0;
    let at = end - 1.0;
    let at = if at.is_nan() { 0.0 } else { at.trunc() };
    let last = (at >= 0.0).then(|| text.units().get(at as usize)).flatten();
    if matches!(last, Some(0xd800..=0xdbff)) {
        end -= 1.0;
    }
    let mut out = text.slice(0, Some(end as i64));
    out.push_str("…");
    out
}
