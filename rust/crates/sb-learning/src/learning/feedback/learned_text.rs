//! `learning/feedback/learned-text.ts`: bounds on text a person's message turns into stored
//! learning.

use sb_js::JsString;

/// The longest teaching or correction kept as an instinct's action.
pub const MAX_LEARNED_TEXT_CHARS: f64 = 400.0;

const TRUNCATION_MARKER: &str = " …[truncated]";

/// `capLearnedText(text, max)`: `text` cut to at most `max` UTF-16 units, marked when anything
/// was cut.
pub fn cap_learned_text(text: &JsString, max: f64) -> JsString {
    if text.len() as f64 <= max {
        return text.clone();
    }
    let marker: JsString = TRUNCATION_MARKER.into();
    let end = (max - marker.len() as f64).max(0.0);
    let mut units = text.slice(0, Some(end as i64)).into_units();
    // Never leave half of a surrogate pair at the cut.
    if units.last().is_some_and(|u| (0xD800..=0xDBFF).contains(u)) {
        units.pop();
    }
    let trimmed = units.len()
        - units
            .iter()
            .rev()
            .take_while(|u| char::from_u32(u32::from(**u)).is_some_and(sb_js::is_js_space))
            .count();
    units.truncate(trimmed);
    units.extend_from_slice(marker.units());
    JsString::from_units(units)
}
