//! `gdd-claims`' numbers as rows.

use sb_js::{JsError, JsString};

use super::Candidate;
use crate::campaign::gdd_claims::{ClaimKind, Comparator, extract_numeric_claims};
use crate::campaign::requirement_rows::document::{Document, bullet_length, verbatim};
use crate::campaign::requirement_rows::text::{
    collapse_space, index_of, is_space, slice, trim, units,
};
use crate::campaign::scope_types::{RequirementBounds, RequirementKind};

/// The document folded to single spaces, with the original offset of every unit kept.
pub(in crate::campaign::requirement_rows) struct FoldedText {
    folded: Vec<u16>,
    offsets: Vec<usize>,
}

pub(in crate::campaign::requirement_rows) fn fold_whitespace(text: &[u16]) -> FoldedText {
    let mut folded = Vec::new();
    let mut offsets = Vec::new();
    let mut pending = None;
    for (i, &unit) in text.iter().enumerate() {
        if is_space(unit) {
            if !folded.is_empty() && pending.is_none() {
                pending = Some(i);
            }
            continue;
        }
        if let Some(space) = pending.take() {
            folded.push(u16::from(b' '));
            offsets.push(space);
        }
        folded.push(unit);
        offsets.push(i);
    }
    FoldedText { folded, offsets }
}

/// Where a quote, whitespace folded, sits in the original text.
pub(in crate::campaign::requirement_rows) fn locate(
    fold: &FoldedText,
    quote: &[u16],
) -> Option<(usize, usize)> {
    let needle = collapse_space(quote);
    let needle = trim(&needle);
    if needle.is_empty() {
        return None;
    }
    let at = index_of(&fold.folded, needle)?;
    Some((fold.offsets[at], fold.offsets[at + needle.len() - 1] + 1))
}

fn claim_unit(kind: ClaimKind) -> &'static str {
    match kind {
        ClaimKind::Fps => "fps",
        ClaimKind::BootSeconds | ClaimKind::LevelLoadSeconds | ClaimKind::SessionSeconds => "s",
        ClaimKind::LevelCount => "levels",
    }
}

/// Frame rate, boot, level load, session length, level count. Two claims read from one fragment
/// are one row with both bounds.
pub(in crate::campaign::requirement_rows) fn claim_rows(
    doc: &Document,
    fold: &FoldedText,
) -> Result<Vec<Candidate>, JsError> {
    let mut by_span: Vec<((usize, usize), RequirementBounds)> = Vec::new();
    for claim in extract_numeric_claims(JsString::from_units(doc.text.clone()))?.claims {
        let Some((from, to)) = locate(fold, claim.text.units()) else {
            continue;
        };
        let start = from + bullet_length(slice(&doc.text, from, to))?;
        let unit = Some(JsString::from_units(units(claim_unit(claim.kind))));
        let at = by_span.iter().position(|(key, _)| *key == (start, to));
        let bounds = if claim.comparator == Comparator::Eq {
            RequirementBounds::Exact {
                value: claim.value,
                tolerance: 0.0,
                unit,
            }
        } else {
            // The original spreads the earlier `lo`, then `hi`, then the new one, so `hi`
            // leads only where it was there alone and `lo` is added after it.
            let (mut lo, mut hi) = match at.map(|i| &by_span[i].1) {
                Some(RequirementBounds::Range { lo, hi, .. }) => (*lo, *hi),
                _ => (None, None),
            };
            let hi_first = lo.is_none() && hi.is_some() && claim.comparator == Comparator::Min;
            if claim.comparator == Comparator::Min {
                lo = Some(claim.value);
            } else {
                hi = Some(claim.value);
            }
            RequirementBounds::Range {
                lo,
                hi,
                lo_exclusive: None,
                hi_exclusive: None,
                unit,
                hi_first,
            }
        };
        match at {
            Some(i) => by_span[i].1 = bounds,
            None => by_span.push(((start, to), bounds)),
        }
    }
    Ok(by_span
        .into_iter()
        .map(|((start, end), bounds)| Candidate {
            kind: Some(RequirementKind::Claim),
            bounds: Some(bounds),
            ..Candidate::plain(verbatim(doc, start, end), start, end)
        })
        .collect())
}
