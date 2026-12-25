//! Clause ends, the fragment a figure came from, and the platform a claim's own sentence names.

use sb_js::{JsError, JsString, last_index_of_units, to_lower_case, trim_units};

use super::cut;
use crate::campaign::gdd_platform::{GddPlatform, opens_with_platform_name, platform_of};

/// The platform a claim's OWN sentence names, when it names one.
pub(super) fn platform_of_claim(text: &[u16]) -> Result<Option<GddPlatform>, JsError> {
    let named = platform_of(text)?;
    Ok((!named.targets.is_empty() || named.handheld).then_some(named))
}

fn digit(u: Option<&u16>) -> bool {
    u.and_then(|&u| u8::try_from(u).ok())
        .is_some_and(|b| b.is_ascii_digit())
}

/// A CLAUSE END, wherever it is. A dot between two digits is a decimal point.
fn is_clause_end(text: &[u16], i: usize) -> Result<bool, JsError> {
    let c = text.get(i).copied();
    if c == Some(u16::from(b';')) {
        return Ok(true);
    }
    // A COMMA BETWEEN TWO PLATFORMS' REQUIREMENTS ends a clause as a semicolon does.
    if c == Some(u16::from(b',')) {
        return opens_with_platform_name(cut(text, i + 1, i + 32));
    }
    if c != Some(u16::from(b'.')) {
        return Ok(false);
    }
    if digit(i.checked_sub(1).and_then(|p| text.get(p))) && digit(text.get(i + 1)) {
        return Ok(false);
    }
    // …and neither is the dot inside an abbreviation: a sentence ends where the next thing said
    // starts anew.
    let rest = cut(text, i + 1, text.len());
    let Some(m) = re!(r"^\s*(\S)", "u").exec_u(rest)? else {
        return Ok(true);
    };
    Ok(!re!(r"[a-zçğıöşü]", "u").test_u(m.group(rest, 1).unwrap_or_default())?)
}

/// A window of text around a number, one sentence at most.
pub(super) fn fragment(text: &[u16], index: usize, length: usize) -> Result<JsString, JsError> {
    // `before + 1` of the nearest clause end behind the figure.
    let mut before = 0;
    for i in (0..index).rev() {
        if is_clause_end(text, i)? {
            before = i + 1;
            break;
        }
    }
    let newline = [u16::from(b'\n')];
    let start = last_index_of_units(text, &newline, Some(index))
        .unwrap_or(0)
        .max(before)
        .max(index.saturating_sub(90));
    let mut end = cut(text, index + length, text.len())
        .iter()
        .position(|&u| u == u16::from(b'\n'))
        .map_or(text.len(), |p| index + length + p);
    for i in index + length..end {
        if is_clause_end(text, i)? {
            end = i + 1;
            break;
        }
    }
    let window = cut(text, start, end.min(index + length + 90));
    let spaced = re!(r"\s+", "g").replace_u(window, " ")?;
    Ok(JsString::from_units(
        cut(trim_units(&spaced), 0, 140).to_vec(),
    ))
}

pub(super) fn to_seconds(value: f64, unit: &[u16]) -> f64 {
    let u = to_lower_case(&String::from_utf16_lossy(unit));
    if u.starts_with("ms") || u.starts_with("millis") {
        value / 1000.0
    } else if u.starts_with("min") {
        value * 60.0
    } else {
        value
    }
}

/// The text since the last clause boundary; a subject cannot be read across one.
pub(super) fn clause_tail(before: &[u16]) -> &[u16] {
    // A DECIMAL POINT IS NOT A SENTENCE.
    let mut boundary = before
        .iter()
        .rposition(|&u| u == u16::from(b';') || u == u16::from(b'\n'));
    for i in (0..before.len()).rev() {
        if boundary.is_some_and(|b| i <= b) {
            break;
        }
        if before.get(i) != Some(&u16::from(b'.')) {
            continue;
        }
        if digit(i.checked_sub(1).and_then(|p| before.get(p))) && digit(before.get(i + 1)) {
            continue;
        }
        boundary = Some(i);
        break;
    }
    boundary.map_or(before, |b| cut(before, b + 1, before.len()))
}
