//! Labelled rules and label/value pairs.

use std::collections::HashSet;

use sb_js::JsError;
use sb_js::number::to_number;

use super::Candidate;
use super::tables::cells_of;
use crate::campaign::gdd_claims::is_duration_label;
use crate::campaign::requirement_rows::document::{Document, Line, LineKind, section_at, verbatim};
use crate::campaign::requirement_rows::quantity::{
    bare_value, exact, parse_number, quantities_in, range, single_bounds, tolerance_of,
};
use crate::campaign::requirement_rows::text::{lossy, split_space, trim};
use crate::campaign::scope_types::{RequirementBounds, RequirementKind};

/// "G-01", "W9", "FR-12", "NFR-2.1", "K-4a": a rule's own label.
fn label_re() -> crate::re::Pattern {
    re!(r"^([A-Z]{1,4}-?)(\d{1,3})(?:\.(\d{1,2}))?([a-z])?$", "")
}

fn inline_label() -> crate::re::Pattern {
    re!(
        r"^(?:\*\*|__)?([A-Z]{1,4}-?\d{1,3}(?:\.\d{1,2})?[a-z]?)(?:\*\*|__)?\s*(?:[:.)\]—–]|\s-)\s*(?=\S)",
        "u"
    )
}

pub(in crate::campaign::requirement_rows) struct LabelParts {
    pub series: String,
    pub number: f64,
    pub order: f64,
    pub width: usize,
}

pub(in crate::campaign::requirement_rows) fn label_parts(
    label: &[u16],
) -> Result<Option<LabelParts>, JsError> {
    let Some(m) = label_re().exec_u(label)? else {
        return Ok(None);
    };
    let group = |i: usize| m.group(label, i).map(lossy);
    let sub = group(3).map_or(0.0, |s| to_number(&s));
    let letter = m
        .group(label, 4)
        .and_then(|g| g.first().copied())
        .map_or(0.0, |u| f64::from(u) - 96.0);
    let digits = group(2).unwrap_or_default();
    let number = to_number(&digits);
    Ok(Some(LabelParts {
        series: group(1).unwrap_or_default(),
        number,
        order: number * 10_000.0 + sub * 100.0 + letter,
        width: digits.encode_utf16().count(),
    }))
}

/// A table cell that is a name, not a sentence.
fn is_short_cell(line: Option<&Line>) -> Result<bool, JsError> {
    let Some(line) = line else {
        return Ok(false);
    };
    Ok(line.kind == LineKind::Body
        && line.text.len() <= 40
        && !re!(r"[.!?:;]$", "").test_u(&line.text)?)
}

fn row_index(text: &[u16]) -> Result<bool, JsError> {
    re!(r"^\d{1,3}$", "").test_u(text)
}

/// Which column the label sits in, counted from the row's first cell.
fn label_column(doc: &Document, run: &[usize], stride: usize) -> Result<usize, JsError> {
    let series = label_parts(&doc.lines[run[0]].text)?.map(|p| p.series);
    let mut header = 0;
    let mut i = run[0];
    while i > 0 && header < 12 {
        i -= 1;
        let line = doc.lines.get(i);
        if !is_short_cell(line)? {
            break;
        }
        let same = match line {
            Some(line) => label_parts(&line.text)?.map(|p| p.series) == series,
            None => false,
        };
        if same {
            break;
        }
        header += 1;
    }
    if header > stride && header - stride < stride {
        return Ok(header - stride);
    }
    for &line in run {
        let before = line
            .checked_sub(1)
            .and_then(|k| doc.lines.get(k))
            .map_or(&[][..], |l| &l.text);
        if !row_index(before)? {
            return Ok(0);
        }
    }
    Ok(1)
}

/// Labelled rules in a table that lost its pipes: each label alone on a line, its cells on the
/// lines around it.
pub(in crate::campaign::requirement_rows) fn label_runs(
    doc: &Document,
    consumed: &mut HashSet<usize>,
) -> Result<Vec<Candidate>, JsError> {
    let mut out = Vec::new();
    let mut label_lines: Vec<(usize, LabelParts)> = Vec::new();
    for line in &doc.lines {
        if line.kind == LineKind::Body
            && let Some(parts) = label_parts(&line.text)?
        {
            label_lines.push((line.index, parts));
        }
    }
    let mut used = HashSet::new();
    for i in 0..label_lines.len() {
        let (first, first_parts) = &label_lines[i];
        if used.contains(first) {
            continue;
        }
        let series = &first_parts.series;
        let mut run = vec![*first];
        let mut last_order = first_parts.order;
        let mut stride = 0;
        for (next, parts) in &label_lines[i + 1..] {
            if &parts.series != series {
                continue;
            }
            let last = run[run.len() - 1];
            let gap = next - last;
            let crosses_heading = doc.lines[last + 1..*next]
                .iter()
                .any(|l| l.kind == LineKind::Heading);
            if crosses_heading || parts.order <= last_order {
                break;
            }
            if stride == 0 {
                stride = gap;
            }
            if gap != stride || stride < 2 {
                break;
            }
            run.push(*next);
            last_order = parts.order;
        }
        if run.len() < 2 {
            continue;
        }
        used.extend(run.iter().copied());
        let column = label_column(doc, &run, stride)?;
        let after = stride - 1 - column;
        let run_has_blanks = doc.lines[run[0]..run[run.len() - 1]]
            .iter()
            .any(|l| l.kind == LineKind::Blank);
        for &label in &run {
            let mut last_cell: Option<&Line> = None;
            for k in 1..=after {
                let Some(cell) = doc.lines.get(label + k) else {
                    break;
                };
                if cell.kind == LineKind::Heading || cell.kind == LineKind::Code {
                    break;
                }
                if cell.kind == LineKind::Blank {
                    if !run_has_blanks {
                        break;
                    }
                    continue;
                }
                if label_parts(&cell.text)?.is_some_and(|p| &p.series == series) {
                    break;
                }
                last_cell = Some(cell);
            }
            let Some(last_cell) = last_cell else {
                continue;
            };
            // The row's cells before its label belong to it, all but a bare row index.
            let mut first_line = &doc.lines[label];
            for k in 1..=column {
                let cell = label.checked_sub(k).and_then(|j| doc.lines.get(j));
                if !is_short_cell(cell)? {
                    break;
                }
                let Some(cell) = cell else {
                    break;
                };
                if row_index(&cell.text)? {
                    break;
                }
                first_line = cell;
            }
            let start = first_line.text_start;
            let end = last_cell.text_start + last_cell.text.len();
            consumed.extend(first_line.index..=last_cell.index);
            out.push(Candidate {
                label: Some(doc.lines[label].text.clone()),
                ..Candidate::plain(verbatim(doc, start, end), start, end)
            });
        }
    }
    Ok(out)
}

pub(in crate::campaign::requirement_rows) fn labelled_lines(
    doc: &Document,
    consumed: &mut HashSet<usize>,
) -> Result<Vec<Candidate>, JsError> {
    let mut out = Vec::new();
    for line in &doc.lines {
        if line.kind != LineKind::Body || consumed.contains(&line.index) {
            continue;
        }
        if let Some(cells) = cells_of(line)
            && label_parts(&cells[0].0)?.is_some()
        {
            let last = &cells[cells.len() - 1];
            let start = cells[0].1;
            let end = last.1 + last.0.len();
            consumed.insert(line.index);
            out.push(Candidate {
                label: Some(cells[0].0.clone()),
                ..Candidate::plain(verbatim(doc, start, end), start, end)
            });
            continue;
        }
        let Some(inline) = inline_label().exec_u(&line.text)? else {
            continue;
        };
        let matched = inline.end - inline.index;
        if matched < line.text.len() && split_space(trim(&line.text[matched..])).len() >= 2 {
            consumed.insert(line.index);
            let (start, end) = (line.text_start, line.text_start + line.text.len());
            out.push(Candidate {
                label: inline.group(&line.text, 1).map(<[u16]>::to_vec),
                ..Candidate::plain(verbatim(doc, start, end), start, end)
            });
        }
    }
    Ok(out)
}

fn is_value_cell(text: &[u16]) -> Result<bool, JsError> {
    Ok(text.len() <= 64
        && re!(
            r"^(?:[≤≥<>=~≈+]|at\s+least|at\s+most|up\s+to|max\.?|min\.?|en\s+az|en\s+fazla)?\s*%?\s*\d",
            "iu"
        )
        .test_u(text)?)
}

fn budget(text: &[u16]) -> Result<bool, JsError> {
    re!(
        r"(?<![\p{L}])(?:budget|limit|ceiling|cap)(?![\p{L}])|(?:^|[._\s])(?:cap|limit)(?:$|[._\s])",
        "iu"
    )
    .test_u(text)
}

/// A clause about a day or a week is not about a session.
fn other_subject(text: &[u16]) -> Result<bool, JsError> {
    re!(
        r"\b(?:per\s+(?:day|week|month|dau|user|player)|daily|weekly|sitting|session\s+count|retention|dau)\b",
        "i"
    )
    .test_u(text)
}

fn is_label_cell(line: Option<&Line>) -> Result<bool, JsError> {
    let Some(line) = line.filter(|l| l.kind == LineKind::Body) else {
        return Ok(false);
    };
    let text = &line.text;
    Ok(text.len() <= 48
        && re!(r"\p{L}", "u").test_u(text)?
        && !re!(r"[.!?:;,]$", "").test_u(text)?
        && !is_value_cell(text)?
        && label_parts(text)?.is_none()
        && split_space(text).len() <= 6)
}

/// Label/value pairs of a flattened table, with an optional third line that describes the row.
pub(in crate::campaign::requirement_rows) fn label_value_pairs(
    doc: &Document,
    consumed: &mut HashSet<usize>,
) -> Result<Vec<Candidate>, JsError> {
    let mut out = Vec::new();
    let lines = &doc.lines;
    let mut i = 0;
    while i + 1 < lines.len() {
        let at = i;
        i += 1;
        let label = &lines[at];
        let value = &lines[at + 1];
        if consumed.contains(&at)
            || consumed.contains(&(at + 1))
            || !is_label_cell(Some(label))?
            || value.kind != LineKind::Body
            || !is_value_cell(&value.text)?
        {
            continue;
        }
        let description = lines.get(at + 2);
        let describes = match description {
            Some(d) => {
                d.kind == LineKind::Body
                    && !consumed.contains(&(at + 2))
                    && !is_value_cell(&d.text)?
                    && label_parts(&d.text)?.is_none()
                    && !(is_label_cell(Some(d))?
                        && match lines.get(at + 3) {
                            Some(v) => v.kind == LineKind::Body && is_value_cell(&v.text)?,
                            None => false,
                        })
            }
            None => false,
        };
        let last = match description {
            Some(d) if describes => d,
            _ => value,
        };
        let start = label.text_start;
        let end = last.text_start + last.text.len();
        let claim = if is_duration_label(&label.text)? {
            session_claim_bounds(&value.text)?
        } else {
            None
        };
        if section_at(doc, start).apparatus && claim.is_none() {
            continue;
        }
        let mut kind = None;
        let bounds = if let Some(claim) = claim {
            kind = Some(RequirementKind::Claim);
            Some(claim)
        } else {
            let mut bounds = if bare_value().test_u(&value.text)? {
                Some(bare_value_bounds(&value.text)?)
            } else {
                single_bounds(&value.text)?
            };
            if let Some(found) = &bounds {
                if let RequirementBounds::Exact { value, unit, .. } = found {
                    let mut words = label.text.clone();
                    words.push(u16::from(b' '));
                    if describes {
                        words.extend_from_slice(&last.text);
                    }
                    if budget(&words)? {
                        bounds = Some(RequirementBounds::Range {
                            lo: None,
                            hi: Some(*value),
                            lo_exclusive: None,
                            hi_exclusive: None,
                            unit: unit.clone(),
                            hi_first: false,
                        });
                    }
                }
                kind = Some(match bounds {
                    Some(RequirementBounds::Exact { .. }) => RequirementKind::Constant,
                    _ => RequirementKind::Range,
                });
            } else if quantities_in(&value.text)?.is_empty() {
                continue;
            }
            bounds
        };
        consumed.extend(at..=last.index);
        out.push(Candidate {
            kind,
            bounds,
            ..Candidate::plain(verbatim(doc, start, end), start, end)
        });
        i = last.index + 1;
    }
    Ok(out)
}

fn bare_value_bounds(value: &[u16]) -> Result<RequirementBounds, JsError> {
    let token = re!(
        r"(?:[1-9]\d{0,2}(?:[.,]\d{3})+(?![.,]?\d)|\d+(?:[.,]\d+)?)",
        "u"
    )
    .exec_u(value)?
    .map(|m| lossy(m.as_slice(value)))
    .unwrap_or_default();
    let trimmed = trim(value);
    let approximate = re!(r"^[~≈]", "").test_u(trimmed)?;
    if trimmed.ends_with(&[u16::from(b'+')]) {
        return Ok(range(Some(parse_number(&token)?), None, None));
    }
    Ok(exact(
        parse_number(&token)?,
        tolerance_of(&token, approximate)?,
        None,
    ))
}

/// "33–38 min solo; up to 53 min when a second player joins": between the least and the most
/// any clause allows.
fn session_claim_bounds(value: &[u16]) -> Result<Option<RequirementBounds>, JsError> {
    let mut timed = Vec::new();
    for clause in value.split(|&u| u == u16::from(b';')) {
        if other_subject(clause)? {
            continue;
        }
        for quantity in quantities_in(clause)? {
            let Some(bounds) = quantity.bounds else {
                continue;
            };
            let unit = unit_of(&bounds)
                .map(|u| u.to_string_lossy())
                .unwrap_or_default();
            if ["s", "ms", "min", "h"].contains(&unit.as_str()) {
                timed.push(bounds);
            }
        }
    }
    let Some(first) = timed.first() else {
        return Ok(None);
    };
    let unit = unit_of(first).cloned();
    let mut lo: Option<f64> = None;
    let mut hi: Option<f64> = None;
    for bounds in timed.iter().filter(|b| unit_of(b) == unit.as_ref()) {
        let (low, high) = match bounds {
            RequirementBounds::Range { lo, hi, .. } => (*lo, *hi),
            RequirementBounds::Exact { value, .. } => (Some(*value), Some(*value)),
        };
        if let Some(low) = low {
            lo = Some(lo.map_or(low, |v| v.min(low)));
        }
        if let Some(high) = high {
            hi = Some(hi.map_or(high, |v| v.max(high)));
        }
    }
    Ok(Some(range(lo, hi, unit.map(sb_js::JsString::into_units))))
}

fn unit_of(bounds: &RequirementBounds) -> Option<&sb_js::JsString> {
    match bounds {
        RequirementBounds::Exact { unit, .. } | RequirementBounds::Range { unit, .. } => {
            unit.as_ref()
        }
    }
}
