//! What a candidate is, and the numbered series the document defines only in part.

use std::collections::HashSet;

use sb_js::number::to_number;
use sb_js::{JsError, JsString, to_lower_case};

use super::document::{Document, SectionRecord};
use super::extract::Candidate;
use super::extract::labels::label_parts;
use super::quantity::number_re;
use super::text::{collapse_space, lossy, split_space, units};
use super::vocabulary::{aspiration_path, aspiration_text, business_section_name};
use crate::campaign::scope_types::{NumberingGap, RequirementBounds, RequirementKind};

pub(super) struct Classified {
    pub kind: RequirementKind,
    pub excluded_because: Option<JsString>,
}

impl Classified {
    fn of(kind: RequirementKind) -> Classified {
        Classified {
            kind,
            excluded_because: None,
        }
    }
}

pub(super) fn classify(
    doc: &Document,
    candidate: &Candidate,
    section: &SectionRecord,
) -> Result<Classified, JsError> {
    if candidate.kind == Some(RequirementKind::Claim) {
        return Ok(Classified::of(RequirementKind::Claim));
    }
    let vocabulary = &doc.vocabulary;
    let text = &candidate.text;
    let text_aspiration = match candidate.label {
        None => aspiration_text()
            .exec_u(text)?
            .map(|m| m.as_slice(text).to_vec()),
        Some(_) => None,
    };
    let mut path_aspiration = None;
    for heading in section.path.iter().chain([&section.section]) {
        let found = aspiration_path().exec_u(heading.units())?;
        if path_aspiration.is_none() {
            path_aspiration = found.map(|m| m.as_slice(heading.units()).to_vec());
        }
    }
    let own_section = if vocabulary.player.test(text)? {
        None
    } else {
        business_section_name(section.section.units())?
    };
    if let Some(word) = text_aspiration.or(path_aspiration).or(own_section) {
        let reason = format!(
            "aspiration ({}): a business or process goal, not a rule the game can be tested against",
            to_lower_case(&lossy(&word))
        );
        return Ok(Classified {
            kind: RequirementKind::Aspiration,
            excluded_because: Some(JsString::from_units(units(&reason))),
        });
    }
    if let Some(kind) = candidate.kind
        && kind != RequirementKind::Flow
    {
        return Ok(Classified::of(kind));
    }
    let words = split_space(text);
    let skip = usize::from(candidate.label.is_some());
    let body: Vec<&[u16]> = words
        .iter()
        .skip(skip)
        .copied()
        .filter(|w| *w != [u16::from(b'|')])
        .collect();
    let early = body[..body.len().min(6)].join(&u16::from(b' '));
    if vocabulary.input.test(text)?
        && (vocabulary.player.test(text)? || vocabulary.input.test(&early)?)
    {
        return Ok(Classified::of(RequirementKind::Input));
    }
    if candidate.kind == Some(RequirementKind::Flow) {
        return Ok(Classified::of(RequirementKind::Flow));
    }
    let numbered = !number_re().all_u(text)?.is_empty();
    if candidate.label.is_none() && !numbered && vocabulary.judgement.test(text)? {
        return Ok(Classified::of(RequirementKind::Judgement));
    }
    if candidate.label.is_none()
        && let Some(bounds) = &candidate.bounds
    {
        return Ok(Classified::of(match bounds {
            RequirementBounds::Exact { .. } => RequirementKind::Constant,
            RequirementBounds::Range { .. } => RequirementKind::Range,
        }));
    }
    Ok(Classified::of(RequirementKind::Rule))
}

struct Series {
    name: String,
    numbers: HashSet<i64>,
    width: usize,
}

/// A numbered series the document defines only in part: a stated span the definitions stop short
/// of, or holes in a series that is otherwise complete.
pub(super) fn numbering_gaps_of(
    doc: &Document,
    labels: &[&[u16]],
) -> Result<Vec<NumberingGap>, JsError> {
    let mut defined: Vec<Series> = Vec::new();
    for label in labels {
        let Some(parts) = label_parts(label)? else {
            continue;
        };
        let number = parts.number as i64;
        match defined.iter_mut().find(|s| s.name == parts.series) {
            Some(series) => {
                series.numbers.insert(number);
            }
            None => defined.push(Series {
                name: parts.series,
                numbers: HashSet::from([number]),
                width: parts.width,
            }),
        }
    }
    let text = &doc.text;
    let mut gaps = Vec::new();
    for Series {
        name: series,
        numbers,
        width,
    } in defined
    {
        let max = numbers.iter().copied().max().unwrap_or(0);
        let min = numbers.iter().copied().min().unwrap_or(0);
        let dense = numbers.len() >= 2 && numbers.len() as f64 / (max - min + 1) as f64 >= 0.5;
        let mut missing = HashSet::new();
        let mut stated: Vec<String> = Vec::new();
        let ranges = re!(
            r"(?<![\p{L}\p{N}])([A-Z]{1,4}-?)(\d{1,3})\s*(?:…|\.{2,3}|–|—|-|to|through|thru|ile|bis)\s*(?:([A-Z]{1,4}-?))?(\d{1,3})(?![\p{N}])",
            "gu"
        );
        for m in ranges.all_u(text)? {
            let group = |i: usize| m.group(text, i).map(lossy);
            if group(1).as_deref() != Some(series.as_str()) || group(3).is_some_and(|g| g != series)
            {
                continue;
            }
            let lo = to_number(&group(2).unwrap_or_default()) as i64;
            let hi = to_number(&group(4).unwrap_or_default()) as i64;
            if !numbers.contains(&lo) || hi <= max || hi - lo > 500 {
                continue;
            }
            missing.extend(max + 1..=hi);
            stated.push(lossy(&collapse_space(m.as_slice(text))));
        }
        if dense {
            missing.extend((min..=max).filter(|n| !numbers.contains(n)));
            let mentions = re!(
                r"(?<![\p{L}\p{N}])([A-Z]{1,4}-?)(\d{1,3})(?![\p{N}.])",
                "gu"
            );
            for m in mentions.all_u(text)? {
                let group = |i: usize| m.group(text, i).map(lossy).unwrap_or_default();
                let n = to_number(&group(2)) as i64;
                if group(1) == series && !numbers.contains(&n) && n > max && n <= max * 2 + 10 {
                    missing.insert(n);
                }
            }
        }
        if missing.is_empty() {
            continue;
        }
        let name = |n: i64| format!("{series}{n:0width$}");
        let mut sorted: Vec<i64> = missing.into_iter().collect();
        sorted.sort_unstable();
        let names: Vec<String> = sorted.iter().map(|&n| name(n)).collect();
        let mut unique: Vec<String> = Vec::new();
        for s in stated {
            if !unique.contains(&s) {
                unique.push(s);
            }
        }
        let named = if unique.is_empty() {
            String::new()
        } else {
            format!("; the document names {}", unique.join(", "))
        };
        let detail = format!(
            "{} {series}* label(s) defined ({}…{}){named}; {} {} never defined",
            numbers.len(),
            name(min),
            name(max),
            names.join(", "),
            if sorted.len() == 1 { "is" } else { "are" },
        );
        let js = |s: &str| JsString::from_units(units(s));
        gaps.push(NumberingGap {
            series: js(&series),
            missing: names.iter().map(|n| js(n)).collect(),
            detail: js(&detail),
        });
    }
    Ok(gaps)
}
