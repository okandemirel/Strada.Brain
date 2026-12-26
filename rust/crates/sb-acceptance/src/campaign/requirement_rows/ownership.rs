//! Each row's milestone.

use sb_js::number::to_number;
use sb_js::{JsError, JsString};

use super::PLAN_EXCLUSION_PREFIX;
use super::text::{lossy, trim, units};
use crate::campaign::campaign_storage::codec::keep_order;
use crate::campaign::gdd_scope::{heading_claimed_by, normalize_heading};
use crate::campaign::scope_types::{
    OwnershipReason, RequirementKind, RequirementRow, RequirementStatus, RowOwnership,
};

/// What ownership reads from a milestone.
#[derive(Clone, Debug, Default)]
pub struct OwnerCandidate {
    pub id: String,
    pub covered_sections: Option<Vec<JsString>>,
    pub prompt: Option<JsString>,
}

#[derive(Clone, Debug, Default)]
pub struct AssignOptions {
    /// The planner's exclusions, each "heading: reason".
    pub excluded: Vec<JsString>,
    pub final_id: Option<String>,
    pub at_ms: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OwnershipResult {
    pub rows: Vec<RequirementRow>,
    /// Row ids per owning milestone, in row order, the milestones in order of first row.
    pub by_milestone: Vec<(String, Vec<String>)>,
    /// Rows nobody claims.
    pub queued: Vec<String>,
    pub excluded: Vec<String>,
}

struct SectionReference {
    from: Vec<f64>,
    to: Vec<f64>,
    /// A range covers more than one section.
    range: bool,
    spelled: String,
}

fn section_number_parts(number: &str) -> Vec<f64> {
    number.split('.').map(to_number).collect()
}

/// A section number against one end of a reference, compared at that end's depth.
fn compare_to_end(number: &[f64], end: &[f64]) -> f64 {
    for (i, &at) in end.iter().enumerate() {
        let Some(&own) = number.get(i) else {
            return -1.0;
        };
        if own != at {
            return own - at;
        }
    }
    0.0
}

/// "§7.4", and a range "§7.4–§7.12" or "§21-23".
fn section_references(prompt: Option<&JsString>) -> Result<Vec<SectionReference>, JsError> {
    let text = prompt.map_or(&[][..], JsString::units);
    let found = re!(
        r"§{1,2}\s*(\d{1,3}(?:\.\d{1,3})*)(?:(?:\s*(?:[–—-]|to|through|thru|bis|ile|a|à|au|hasta)\s*§{1,2}\s*|[–—-])(\d{1,3}(?:\.\d{1,3})*))?",
        "gu"
    )
    .all_u(text)?;
    Ok(found
        .iter()
        .map(|m| {
            let first = m.group(text, 1).map(lossy).unwrap_or_default();
            let from = section_number_parts(&first);
            let second = m.group(text, 2).map(lossy);
            let to = second.as_deref().map(section_number_parts);
            match (second, to) {
                // A range that runs backwards is not a range.
                (Some(second), Some(to)) if compare_to_end(&to, &from) > 0.0 => SectionReference {
                    from,
                    to,
                    range: true,
                    spelled: format!("§{first}–§{second}"),
                },
                _ => SectionReference {
                    to: from.clone(),
                    from,
                    range: false,
                    spelled: format!("§{first}"),
                },
            }
        })
        .collect())
}

fn reference_covers(reference: &SectionReference, number: &[f64]) -> bool {
    compare_to_end(number, &reference.from) >= 0.0 && compare_to_end(number, &reference.to) <= 0.0
}

/// Deeper is more specific, and naming one section beats spanning several at the same depth.
fn reference_specificity(reference: &SectionReference) -> usize {
    reference.from.len().min(reference.to.len()) * 2 + usize::from(!reference.range)
}

/// Does a plan exclusion name this heading?
fn exclusion_names(item: &[u16], heading: &[u16]) -> Result<bool, JsError> {
    let named = normalize_heading(&lossy(item))?;
    let key = normalize_heading(&lossy(heading))?;
    Ok(named.encode_utf16().count() >= 4 && format!(" {key} ").contains(&format!(" {named} ")))
}

/// A rung of the planned ladder: not a coverage sprint or a final proof the system appended.
pub fn is_planned_milestone(id: &str) -> bool {
    !id.starts_with("mcov") && !id.starts_with("mfinal")
}

struct Owner {
    milestone_id: String,
    reason: OwnershipReason,
    detail: Option<JsString>,
}

impl Owner {
    fn entry(self, at_ms: f64) -> RowOwnership {
        RowOwnership {
            milestone_id: self.milestone_id,
            reason: self.reason,
            detail: self.detail,
            at_ms,
        }
    }
}

fn exclusion_of<'a>(
    row: &RequirementRow,
    exclusions: &'a [(JsString, Vec<u16>)],
) -> Result<Option<&'a JsString>, JsError> {
    if row.kind == RequirementKind::Claim {
        return Ok(None);
    }
    let headings: Vec<&JsString> = row
        .section_path
        .iter()
        .flatten()
        .chain([&row.section])
        .filter(|h| !h.units().is_empty())
        .collect();
    for (item, head) in exclusions {
        for heading in &headings {
            if exclusion_names(head, heading.units())? {
                return Ok(Some(item));
            }
        }
    }
    Ok(None)
}

fn file_under(by_milestone: &mut Vec<(String, Vec<String>)>, milestone: &str, rid: &str) {
    match by_milestone.iter_mut().find(|(id, _)| id == milestone) {
        Some((_, rids)) => rids.push(rid.to_owned()),
        None => by_milestone.push((milestone.to_owned(), vec![rid.to_owned()])),
    }
}

/// Give each row its milestone. Only the planned ladder owns rows; claims go to its last rung; a
/// row under an excluded heading is excluded; otherwise `coveredSections` decide, the most
/// specific heading first, then the prompt's `§` references. A row nobody claims is queued.
/// Rows already owned or excluded are left as they are, and the input is not changed.
pub fn assign_owners(
    rows: &[RequirementRow],
    milestones: &[OwnerCandidate],
    options: &AssignOptions,
) -> Result<OwnershipResult, JsError> {
    let planned: Vec<&OwnerCandidate> = milestones
        .iter()
        .filter(|m| is_planned_milestone(&m.id))
        .collect();
    let final_id = options
        .final_id
        .clone()
        .or_else(|| planned.last().map(|m| m.id.clone()));
    let exclusions: Vec<(JsString, Vec<u16>)> = options
        .excluded
        .iter()
        .map(|item| {
            let head = item
                .units()
                .split(|&u| u == u16::from(b':'))
                .next()
                .unwrap_or_default();
            (item.clone(), trim(head).to_vec())
        })
        .collect();
    let mut by_milestone = Vec::new();
    let mut queued = Vec::new();
    let mut excluded = Vec::new();
    let mut owned = Vec::with_capacity(rows.len());

    for row in rows {
        let mut row = row.clone();
        match row.status {
            RequirementStatus::Waived => {
                // A person's decision: its status stays, and it joins no milestone's count.
                if row.owner.is_none()
                    && exclusion_of(&row, &exclusions)?.is_none()
                    && let Some(owner) = owner_of(&row, &planned, final_id.as_deref())?
                {
                    keep_order(&mut row);
                    row.owner = Some(owner.milestone_id.clone());
                    row.ownership.push(owner.entry(options.at_ms));
                    keep_order(&mut row);
                }
            }
            RequirementStatus::Excluded => excluded.push(row.rid.clone()),
            _ => {
                if let Some(owner) = &row.owner {
                    file_under(&mut by_milestone, owner, &row.rid);
                } else if let Some(item) = exclusion_of(&row, &exclusions)? {
                    excluded.push(row.rid.clone());
                    let mut because = units(PLAN_EXCLUSION_PREFIX);
                    because.extend_from_slice(item.units());
                    row.status = RequirementStatus::Excluded;
                    keep_order(&mut row);
                    row.excluded_because = Some(JsString::from_units(because));
                    keep_order(&mut row);
                } else if let Some(owner) = owner_of(&row, &planned, final_id.as_deref())? {
                    file_under(&mut by_milestone, &owner.milestone_id, &row.rid);
                    keep_order(&mut row);
                    row.owner = Some(owner.milestone_id.clone());
                    row.ownership.push(owner.entry(options.at_ms));
                    keep_order(&mut row);
                } else {
                    queued.push(row.rid.clone());
                }
            }
        }
        owned.push(row);
    }
    // The original keys an object by milestone id: array-index keys come first, ascending.
    by_milestone.sort_by_key(|(id, _)| array_index(id).map_or((1, 0), |index| (0, index)));
    Ok(OwnershipResult {
        rows: owned,
        by_milestone,
        queued,
        excluded,
    })
}

fn array_index(key: &str) -> Option<u32> {
    let index: u32 = key.parse().ok()?;
    (index != u32::MAX && index.to_string() == key).then_some(index)
}

fn covered(milestone: &OwnerCandidate) -> &[JsString] {
    milestone.covered_sections.as_deref().unwrap_or_default()
}

fn owner_of(
    row: &RequirementRow,
    milestones: &[&OwnerCandidate],
    final_id: Option<&str>,
) -> Result<Option<Owner>, JsError> {
    if row.kind == RequirementKind::Claim {
        return Ok(final_id.map(|id| Owner {
            milestone_id: id.to_owned(),
            reason: OwnershipReason::FinalMilestone,
            detail: None,
        }));
    }
    let own_section = [row.section.clone()];
    let path: &[JsString] = match &row.section_path {
        Some(path) => path,
        None if row.section.units().is_empty() => &[],
        None => &own_section,
    };
    for heading in path.iter().rev() {
        for milestone in milestones {
            if !covered(milestone).is_empty() && heading_claimed_by(heading, covered(milestone))? {
                return Ok(Some(Owner {
                    milestone_id: milestone.id.clone(),
                    reason: OwnershipReason::CoveredSection,
                    detail: Some(heading.clone()),
                }));
            }
        }
    }
    let Some(number) = &row.section_number else {
        return Ok(None);
    };
    let number = section_number_parts(&number.to_string_lossy());
    let mut best: Option<(&str, String, usize)> = None;
    for milestone in milestones {
        if !covered(milestone).is_empty() {
            continue;
        }
        for reference in section_references(milestone.prompt.as_ref())? {
            if !reference_covers(&reference, &number) {
                continue;
            }
            let specificity = reference_specificity(&reference);
            if best.as_ref().is_none_or(|b| specificity > b.2) {
                best = Some((&milestone.id, reference.spelled, specificity));
            }
        }
    }
    Ok(best.map(|(id, spelled, _)| Owner {
        milestone_id: id.to_owned(),
        reason: OwnershipReason::SectionReference,
        detail: Some(JsString::from_units(units(&spelled))),
    }))
}
