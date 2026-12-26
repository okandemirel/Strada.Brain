//! The string operations of the original, over UTF-16 units.

use std::cell::RefCell;
use std::collections::HashMap;

use sb_js::jsre::{self, RegExp};
use sb_js::{JsError, JsString};

thread_local! {
    static COMPILED: RefCell<HashMap<(&'static str, &'static str), RegExp>> = RefCell::default();
}

/// The expression `/source/flags`, compiled once.
pub(crate) fn re(source: &'static str, flags: &'static str) -> Result<RegExp, JsError> {
    COMPILED.with_borrow_mut(|cache| {
        if let Some(found) = cache.get(&(source, flags)) {
            return Ok(found.clone());
        }
        let compiled = RegExp::from_str(source, flags)?;
        cache.insert((source, flags), compiled.clone());
        Ok(compiled)
    })
}

pub(crate) fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// `re.test(input)` of an expression without `g`.
pub(crate) fn test(re: &RegExp, input: &JsString) -> Result<bool, JsError> {
    re.clone().try_test(input.units())
}

/// The groups of `input.match(re)` for an expression without `g`: `[0]` is the whole match.
pub(crate) fn groups(
    re: &RegExp,
    input: &JsString,
) -> Result<Option<Vec<Option<JsString>>>, JsError> {
    let mut re = re.clone();
    let found = re.try_exec(input.units())?;
    Ok(found.map(|m| {
        (0..=re.capture_count())
            .map(|i| {
                m.group(input.units(), i)
                    .map(|g| JsString::from_units(g.to_vec()))
            })
            .collect()
    }))
}

/// `input.match(re)?.[1]`.
pub(crate) fn group1(re: &RegExp, input: &JsString) -> Result<Option<JsString>, JsError> {
    Ok(groups(re, input)?.and_then(|g| g.into_iter().nth(1).flatten()))
}

/// The matched texts of `input.match(re)` for an expression with `g`.
pub(crate) fn all_matches(re: &RegExp, input: &JsString) -> Result<Vec<JsString>, JsError> {
    Ok(jsre::match_all(input.units(), re)?
        .iter()
        .map(|m| JsString::from_units(m.as_slice(input.units()).to_vec()))
        .collect())
}

/// `input.matchAll(re)`, group 1 of each.
pub(crate) fn all_group1(re: &RegExp, input: &JsString) -> Result<Vec<JsString>, JsError> {
    Ok(jsre::match_all(input.units(), re)?
        .iter()
        .filter_map(|m| m.group(input.units(), 1))
        .map(|g| JsString::from_units(g.to_vec()))
        .collect())
}

/// `input.replace(re, replacement)`.
pub(crate) fn replace(
    re: &RegExp,
    input: &JsString,
    replacement: &str,
) -> Result<JsString, JsError> {
    Ok(JsString::from_units(jsre::try_replace(
        input.units(),
        &mut re.clone(),
        &units(replacement),
    )?))
}

/// `input.split(re)`; a group that matched nothing is left out, as no caller has one.
pub(crate) fn split(re: &RegExp, input: &JsString) -> Result<Vec<JsString>, JsError> {
    Ok(jsre::try_split(input.units(), re, None)?
        .into_iter()
        .flatten()
        .map(JsString::from_units)
        .collect())
}

/// `input.split(re, 1)[0]`.
pub(crate) fn split_first(re: &RegExp, input: &JsString) -> Result<JsString, JsError> {
    Ok(jsre::try_split(input.units(), re, Some(1))?
        .into_iter()
        .flatten()
        .next()
        .map(JsString::from_units)
        .unwrap_or_default())
}

pub(crate) fn trim(input: &JsString) -> JsString {
    JsString::from_units(sb_js::trim_units(input.units()).to_vec())
}

/// `parts.join(separator)`.
pub(crate) fn join(parts: &[JsString], separator: &str) -> JsString {
    let separator = units(separator);
    let mut out = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            out.extend_from_slice(&separator);
        }
        out.extend_from_slice(part.units());
    }
    JsString::from_units(out)
}

/// A template string: the pieces, one after the other.
pub(crate) fn concat(parts: &[&[u16]]) -> JsString {
    JsString::from_units(parts.concat())
}

/// `input.toLowerCase()`. A lone surrogate has no case.
pub(crate) fn lower(input: &JsString) -> JsString {
    let mut out = Vec::with_capacity(input.len());
    let mut run = String::new();
    for c in char::decode_utf16(input.units().iter().copied()) {
        match c {
            Ok(c) => run.push(c),
            Err(e) => {
                out.extend(units(&sb_js::to_lower_case(&run)));
                run.clear();
                out.push(e.unpaired_surrogate());
            }
        }
    }
    out.extend(units(&sb_js::to_lower_case(&run)));
    JsString::from_units(out)
}
