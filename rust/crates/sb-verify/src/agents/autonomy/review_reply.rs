//! What the reviewers share: where the JSON in a reply may be, and the lists of a request.

use sb_js::JsString;

use super::review_text::{join, js, trim};

/// The texts to try as JSON, in order: the reply, the reply without its fence, and the span from
/// its first `{` to its last `}`. An empty one is skipped by the caller's loop.
pub(crate) fn json_candidates(trimmed: &JsString) -> Vec<JsString> {
    let mut candidates = vec![trimmed.clone(), unfenced(trimmed)];
    let units = trimmed.units();
    let start = units.iter().position(|&u| u == u16::from(b'{'));
    let end = units.iter().rposition(|&u| u == u16::from(b'}'));
    if let (Some(start), Some(end)) = (start, end)
        && end > start
    {
        candidates.push(JsString::from_units(
            units.get(start..=end).unwrap_or_default().to_vec(),
        ));
    }
    candidates.retain(|c| !c.is_empty());
    candidates
}

/// `.replace(/^```json\s*/i, "").replace(/```$/i, "").trim()`.
fn unfenced(text: &JsString) -> JsString {
    let mut units = text.units();
    let head = units.get(..7).unwrap_or_default();
    if String::from_utf16_lossy(head).eq_ignore_ascii_case("```json") {
        units = units.get(7..).unwrap_or_default();
        while let [first, rest @ ..] = units
            && char::from_u32(u32::from(*first)).is_some_and(sb_js::is_js_space)
        {
            units = rest;
        }
    }
    let fence = u16::from(b'`');
    units = units.strip_suffix(&[fence, fence, fence]).unwrap_or(units);
    trim(&JsString::from_units(units.to_vec()))
}

/// One `- line` for each item, or `fallback` for none.
pub(crate) fn format_list(items: &[JsString], fallback: &str) -> JsString {
    if items.is_empty() {
        return fallback.into();
    }
    let lines: Vec<JsString> = items.iter().map(|item| js!("- ", item)).collect();
    join(&lines, "\n")
}
