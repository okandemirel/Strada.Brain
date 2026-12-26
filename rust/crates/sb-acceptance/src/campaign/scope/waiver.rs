//! `scope-report.ts`: waivers.

use std::collections::{HashMap, HashSet};

use sb_js::{JsError, JsString};

use super::{lower, trimmed};
use crate::campaign::campaign_storage::codec::keep_order;
use crate::campaign::model::Campaign;
use crate::campaign::requirement_identity::decode_requirement;
use crate::campaign::scope_types::{
    RequirementLedger, RequirementRow, RequirementStatus, RowWaiver,
};

/// "G-04", "g04" and "G4" are one label.
fn label_key(label: &JsString) -> Result<Vec<u16>, JsError> {
    let upper = upper(label.units());
    let joined = re!(r"[\s_-]+", "g").replace_u(&upper, "")?;
    re!(r"(\D)0+(?=\d)", "g").replace_u(&joined, "$1")
}

/// `toUpperCase()`, half a surrogate pair kept where it stands.
fn upper(units: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(units.len());
    let mut valid = String::new();
    for unit in char::decode_utf16(units.iter().copied()) {
        match unit {
            Ok(c) => valid.push(c),
            Err(half) => {
                out.extend(sb_js::to_upper_case(&valid).encode_utf16());
                valid.clear();
                out.push(half.unpaired_surrogate());
            }
        }
    }
    out.extend(sb_js::to_upper_case(&valid).encode_utf16());
    out
}

fn section_target() -> crate::re::Pattern {
    re!(r"^§\s*(\d+(?:\.\d+)*)\.?$", "u")
}

/// The places in `ledger.rows` a waiver names, and how it named them.
fn named(ledger: &RequirementLedger, target: &JsString) -> Result<(Vec<usize>, JsString), JsError> {
    let t = trimmed(target);
    let found = |keep: &dyn Fn(&RequirementRow) -> bool| -> Vec<usize> {
        (0..ledger.rows.len())
            .filter(|&i| ledger.rows.get(i).is_some_and(keep))
            .collect()
    };
    if let Some(section) = section_target().exec_u(t.units())? {
        let n = JsString::from_units(section.group(t.units(), 1).unwrap_or_default().to_vec());
        let under: Vec<u16> = n.units().iter().copied().chain([u16::from(b'.')]).collect();
        let rows = found(&|r| {
            r.section_number
                .as_ref()
                .is_some_and(|s| *s == n || s.units().starts_with(&under))
        });
        return Ok((rows, cat!("section §", n)));
    }
    let wanted = lower(&t);
    let by_id = found(&|r| lower(&r.rid.as_str().into()) == wanted);
    if let Some(row) = by_id.first().and_then(|&i| ledger.rows.get(i)) {
        let how = cat!("row ", row.rid);
        return Ok((by_id, how));
    }
    let key = label_key(&t)?;
    let mut rows = Vec::new();
    if !key.is_empty() {
        for (i, row) in ledger.rows.iter().enumerate() {
            if let Some(label) = &row.label
                && label_key(label)? == key
            {
                rows.push(i);
            }
        }
    }
    Ok((rows, cat!("label ", t)))
}

/// The rows a waiver names: `§7.4` is that section and every subsection under it; otherwise a row
/// id or the GDD's own label.
pub fn rows_named_by<'a>(
    ledger: &'a RequirementLedger,
    target: &JsString,
) -> Result<(Vec<&'a RequirementRow>, JsString), JsError> {
    let (at, how) = named(ledger, target)?;
    Ok((at.iter().filter_map(|&i| ledger.rows.get(i)).collect(), how))
}

/// Which identities a row answers to in the coverage queue: its id, and its lineage.
fn identities_of(row: &RequirementRow) -> Result<Vec<String>, JsError> {
    let mut out = vec![row.rid.clone()];
    if let Some(identity) = decode_requirement(&row.encoded)?.identity {
        out.extend([identity.id, identity.lineage]);
    }
    Ok(out)
}

/// Drop every queued coverage gap that is a waived row. Returns how many were dropped.
pub fn dequeue_waived(campaign: &mut Campaign) -> Result<usize, JsError> {
    let waived: Vec<&RequirementRow> = campaign
        .requirements
        .iter()
        .flat_map(|l| &l.rows)
        .filter(|r| r.status == RequirementStatus::Waived)
        .collect();
    let Some(queue) = &campaign.delivery.pending_coverage_gaps else {
        return Ok(0);
    };
    if queue.is_empty() || waived.is_empty() {
        return Ok(0);
    }
    let mut ids = HashSet::new();
    for row in waived {
        ids.extend(identities_of(row)?);
    }
    let mut kept = Vec::new();
    for gap in queue {
        let identity = decode_requirement(gap)?.identity;
        if identity.is_none_or(|i| !ids.contains(&i.id) && !ids.contains(&i.lineage)) {
            kept.push(gap.clone());
        }
    }
    let dropped = queue.len() - kept.len();
    if dropped > 0 {
        campaign.delivery.pending_coverage_gaps = Some(kept);
    }
    Ok(dropped)
}

/// Keep a person's waivers through a save from a copy that was read before them.
pub fn carry_waivers(
    stored: Option<&RequirementLedger>,
    saving: &mut Campaign,
) -> Result<(), JsError> {
    let (Some(stored), Some(ledger)) = (stored, saving.requirements.as_mut()) else {
        return Ok(());
    };
    let waived: HashMap<&str, &Option<RowWaiver>> = stored
        .rows
        .iter()
        .filter(|r| r.status == RequirementStatus::Waived && r.waiver.is_some())
        .map(|r| (r.rid.as_str(), &r.waiver))
        .collect();
    if waived.is_empty() {
        return Ok(());
    }
    for row in &mut ledger.rows {
        if let Some(&decided) = waived.get(row.rid.as_str())
            && row.status != RequirementStatus::Waived
        {
            row.status = RequirementStatus::Waived;
            row.waiver.clone_from(decided);
            keep_order(row);
        }
    }
    dequeue_waived(saving)?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub struct WaiverOutcome {
    pub how: JsString,
    pub waived: Vec<RequirementRow>,
    /// Matched, and already out of judgement.
    pub untouched: Vec<RequirementRow>,
    pub dequeued: usize,
}

#[derive(Clone, Debug)]
pub struct WaiverRequest {
    pub target: JsString,
    pub reason: JsString,
    pub user_id: String,
    pub at_ms: f64,
}

/// Mark the named rows waived, and take them out of the coverage queue.
pub fn apply_waiver(
    campaign: &mut Campaign,
    request: &WaiverRequest,
) -> Result<WaiverOutcome, JsError> {
    let mut out = WaiverOutcome {
        how: request.target.clone(),
        waived: Vec::new(),
        untouched: Vec::new(),
        dequeued: 0,
    };
    let Some(ledger) = campaign.requirements.as_mut() else {
        return Ok(out);
    };
    let (at, how) = named(ledger, &request.target)?;
    out.how = how;
    for i in at {
        let Some(row) = ledger.rows.get_mut(i) else {
            continue;
        };
        if matches!(
            row.status,
            RequirementStatus::Waived | RequirementStatus::Excluded
        ) {
            out.untouched.push(row.clone());
            continue;
        }
        row.status = RequirementStatus::Waived;
        row.waiver = Some(RowWaiver {
            user_id: request.user_id.clone(),
            at_ms: request.at_ms,
            reason: request.reason.clone(),
        });
        keep_order(row);
        out.waived.push(row.clone());
    }
    out.dequeued = dequeue_waived(campaign)?;
    Ok(out)
}
