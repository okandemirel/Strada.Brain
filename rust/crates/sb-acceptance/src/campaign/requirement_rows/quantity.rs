//! Numbers and bounds, parsed by code.

use sb_js::JsError;
use sb_js::number::to_number;

use super::text::{js, lossy, slice, trim, units};
use crate::campaign::comparison_reader::{Bound, BoundSide, read_bound};
use crate::campaign::scope_types::RequirementBounds;

/// "4,500" and "4.500" are thousands; "0.37" and "0,37" are decimals.
macro_rules! num {
    () => {
        r"(?:[1-9]\d{0,2}(?:[.,]\d{3})+(?![.,]?\d)|\d+(?:[.,]\d+)?)"
    };
}
/// A number glued to a letter, a section sign, a label dash or a ratio slash is an identifier.
macro_rules! not_an_identifier {
    () => {
        r"(?<![\p{L}\p{N}§#_.,\/×\-–—])"
    };
}
macro_rules! unit {
    () => {
        r"(?:%|°|×|fps|hz|ms|milliseconds?|millisaniye\p{L}*|secs?|seconds?|saniye\p{L}*|sn|sekunden?|segundos?|secondes?|s|mins?|minutes?|minuten?|minutos?|dakika\p{L}*|dk|h|hrs?|hours?|stunden?|horas?|heures?|saat\p{L}*|days?|gün\p{L}*|tage?n?|días?|jours?|weeks?|px|pt|dp|mb|gb|kb|cm|mm|km|x|\p{L}[\p{L}-]*\/(?:s|sec|min|h|day)|\/\s?(?:s|sec|min|h|day))(?![\p{L}\p{N}])"
    };
}

fn unit_at() -> crate::re::Pattern {
    re!(concat!(r"\s*(", unit!(), ")"), "iuy")
}

fn range_re() -> crate::re::Pattern {
    re!(
        concat!(
            not_an_identifier!(),
            r"([~≈])?(",
            num!(),
            r")(?:\s*(",
            unit!(),
            r"))?(?:\s*[–—-]\s*|\s+(?:to|ile|bis|a|à|au)\s+)[~≈]?(",
            num!(),
            r")(?:\s*(",
            unit!(),
            r"))?"
        ),
        "giu"
    )
}

fn exact_re() -> crate::re::Pattern {
    re!(
        concat!(
            not_an_identifier!(),
            r"([~≈])?(",
            num!(),
            r")(\+(?!\d))?(?:\s*(",
            unit!(),
            r"))?"
        ),
        "giu"
    )
}

fn percent_first() -> crate::re::Pattern {
    re!(concat!(r"(?<![\p{L}\p{N}])%\s*(", num!(), ")"), "giu")
}

pub(super) fn number_re() -> crate::re::Pattern {
    re!(concat!(not_an_identifier!(), num!()), "gu")
}

pub(super) fn bare_value() -> crate::re::Pattern {
    re!(concat!(r"^[~≈]?\s*", num!(), r"\+?$"), "u")
}

pub(super) fn parse_number(token: &str) -> Result<f64, JsError> {
    if re!(r"^[1-9]\d{0,2}(?:[.,]\d{3})+$", "").test(token)? {
        return Ok(to_number(&token.replace(['.', ','], "")));
    }
    Ok(to_number(&token.replacen(',', ".", 1)))
}

/// The precision the document states: "0.17" fixes the hundredths, "43" the units.
pub(super) fn tolerance_of(token: &str, approximate: bool) -> Result<f64, JsError> {
    let value = parse_number(token)?;
    if approximate {
        return Ok(value.abs() * 0.1);
    }
    let decimals = if re!(r"^[1-9]\d{0,2}(?:[.,]\d{3})+$", "").test(token)? {
        0
    } else {
        re!(r"[.,](\d+)$", "")
            .group(token)?
            .map_or(0, |digits| digits.encode_utf16().count())
    };
    Ok(0.5 / 10_f64.powf(decimals as f64))
}

fn canonical_unit(raw: Option<&[u16]>) -> Result<Option<Vec<u16>>, JsError> {
    let Some(raw) = raw.filter(|r| !trim(r).is_empty()) else {
        return Ok(None);
    };
    let unit: Vec<u16> = raw
        .iter()
        .copied()
        .filter(|u| !super::text::is_space(*u))
        .collect();
    let named = [
        (re!(r"^(?:ms|milliseconds?|millisaniye\p{L}*)$", "iu"), "ms"),
        (
            re!(
                r"^(?:s|secs?|seconds?|saniye\p{L}*|sn|sekunden?|segundos?|secondes?)$",
                "iu"
            ),
            "s",
        ),
        (
            re!(
                r"^(?:mins?|minutes?|minuten?|minutos?|dakika\p{L}*|dk)$",
                "iu"
            ),
            "min",
        ),
        (
            re!(
                r"^(?:h|hrs?|hours?|stunden?|horas?|heures?|saat\p{L}*)$",
                "iu"
            ),
            "h",
        ),
        (
            re!(r"^(?:days?|gün\p{L}*|tage?n?|días?|jours?)$", "iu"),
            "day",
        ),
        (re!(r"^[x×]$", "iu"), "×"),
    ];
    for (pattern, name) in named {
        if pattern.test_u(&unit)? {
            return Ok(Some(units(name)));
        }
    }
    Ok(Some(unit))
}

pub(super) struct Quantity {
    pub bounds: Option<RequirementBounds>,
    pub start: usize,
    pub end: usize,
}

/// "Worlds 2–7", "chapter 9", "Stage 3": a number that names something bounds nothing.
pub(super) fn names_something(text: &[u16], at: usize) -> Result<bool, JsError> {
    re!(
        r"(?<![\p{L}])(?:levels?|stages?|worlds?|chapters?|steps?|rows?|columns?|areas?|tiers?|phases?|sections?|versions?|seviye\p{L}*|bölüm\p{L}*|stufen?|nivel(?:es)?|niveaux?)\s*[~≈]?\s*$",
        "iu"
    )
    .test_u(slice(text, at.saturating_sub(16), at))
}

pub(super) fn exact(value: f64, tolerance: f64, unit: Option<Vec<u16>>) -> RequirementBounds {
    RequirementBounds::Exact {
        value,
        tolerance,
        unit: unit.map(|u| js(&u)),
    }
}

pub(super) fn range(lo: Option<f64>, hi: Option<f64>, unit: Option<Vec<u16>>) -> RequirementBounds {
    RequirementBounds::Range {
        lo,
        hi,
        lo_exclusive: None,
        hi_exclusive: None,
        unit: unit.map(|u| js(&u)),
        hi_first: false,
    }
}

/// Bounds from the words around one figure; none when its direction cannot be told.
fn compared_bounds(
    bound: &Bound,
    token: &str,
    unit: Option<Vec<u16>>,
) -> Result<Option<RequirementBounds>, JsError> {
    let value = parse_number(token)?;
    let strict = bound.strict.then_some(true);
    Ok(match bound.side {
        BoundSide::Unclear => None,
        BoundSide::Eq => Some(exact(value, tolerance_of(token, false)?, unit)),
        BoundSide::Min => Some(RequirementBounds::Range {
            lo: Some(value),
            hi: None,
            lo_exclusive: strict,
            hi_exclusive: None,
            unit: unit.map(|u| js(&u)),
            hi_first: false,
        }),
        BoundSide::Max => Some(RequirementBounds::Range {
            lo: None,
            hi: Some(value),
            lo_exclusive: None,
            hi_exclusive: strict,
            unit: unit.map(|u| js(&u)),
            hi_first: false,
        }),
    })
}

/// The quantities in a piece of text, left to right: ranges first, then comparisons, then a
/// number with a unit (or a "+").
pub(super) fn quantities_in(text: &[u16]) -> Result<Vec<Quantity>, JsError> {
    let mut found: Vec<Quantity> = Vec::new();
    fn free(found: &[Quantity], start: usize, end: usize) -> bool {
        !found.iter().any(|q| start < q.end && end > q.start)
    }
    for m in range_re().all_u(text)? {
        let lo = parse_number(&lossy(m.group(text, 2).unwrap_or_default()))?;
        let hi = parse_number(&lossy(m.group(text, 4).unwrap_or_default()))?;
        if lo.partial_cmp(&hi) != Some(std::cmp::Ordering::Less) || names_something(text, m.index)?
        {
            continue;
        }
        if !free(&found, m.index, m.end) {
            continue;
        }
        let unit = canonical_unit(m.group(text, 5).or_else(|| m.group(text, 3)))?;
        found.push(Quantity {
            bounds: Some(range(Some(lo), Some(hi), unit)),
            start: m.index,
            end: m.end,
        });
    }
    // Every other figure a comparison stands beside, before it or after it.
    for m in number_re().all_u(text)? {
        let start = m.index;
        let token = m.as_slice(text);
        let before = slice(text, start.saturating_sub(80), start);
        let after = slice(text, start + token.len(), start + token.len() + 60);
        let Some(bound) = read_bound(before, after)? else {
            continue;
        };
        let stated = {
            let pattern = unit_at();
            pattern.0.with_borrow_mut(|r| {
                r.set_last_index(start + token.len());
                r.engine().try_exec(text)
            })?
        };
        let end = start + token.len() + stated.as_ref().map_or(0, |s| s.end - s.index);
        if !free(&found, start, end) {
            continue;
        }
        let unit = if re!(r"%\s*$", "").test_u(before)? {
            Some(units("%"))
        } else {
            canonical_unit(stated.as_ref().and_then(|s| s.group(text, 1)))?
        };
        // An unreadable direction still claims its figure, so it is not read as exact below.
        found.push(Quantity {
            bounds: compared_bounds(&bound, &lossy(token), unit)?,
            start,
            end,
        });
    }
    for m in percent_first().all_u(text)? {
        if !free(&found, m.index, m.end) {
            continue;
        }
        let token = lossy(m.group(text, 1).unwrap_or_default());
        found.push(Quantity {
            bounds: Some(exact(
                parse_number(&token)?,
                tolerance_of(&token, false)?,
                Some(units("%")),
            )),
            start: m.index,
            end: m.end,
        });
    }
    for m in exact_re().all_u(text)? {
        let plus = m.get(3).is_some();
        let unit = canonical_unit(m.group(text, 4))?;
        // "44+ varieties" names no unit, and neither does a year.
        let Some(unit) = unit else {
            continue;
        };
        if names_something(text, m.index)? || !free(&found, m.index, m.end) {
            continue;
        }
        let token = lossy(m.group(text, 2).unwrap_or_default());
        let value = parse_number(&token)?;
        let bounds = if plus {
            range(Some(value), None, Some(unit))
        } else {
            exact(value, tolerance_of(&token, m.get(1).is_some())?, Some(unit))
        };
        found.push(Quantity {
            bounds: Some(bounds),
            start: m.index,
            end: m.end,
        });
    }
    found.sort_by_key(|q| q.start);
    Ok(found)
}

/// Bounds only when the text states one quantity and no other number.
pub(super) fn single_bounds(text: &[u16]) -> Result<Option<RequirementBounds>, JsError> {
    let mut quantities = quantities_in(text)?;
    if quantities.len() != 1 {
        return Ok(None);
    }
    let only = quantities.remove(0);
    for m in number_re().all_u(text)? {
        if (m.index < only.start || m.index >= only.end) && !names_something(text, m.index)? {
            return Ok(None);
        }
    }
    Ok(only.bounds)
}
