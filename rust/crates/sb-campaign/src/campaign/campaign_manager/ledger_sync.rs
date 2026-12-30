//! A requirement's identity, what closes it, and the ledger rows a sprint carries.

use sb_acceptance::campaign::model::{Campaign, CampaignMilestone, MilestoneStatus};
use sb_acceptance::campaign::requirement_identity::{content_fingerprint, decode_requirement};
use sb_acceptance::campaign::scope_report::row_blocks;
use sb_acceptance::campaign::scope_types::{
    RequirementLedger, RequirementRow, RequirementStatus, ScopeGateMode,
};
use sb_acceptance::campaign::scope_verdict::closes_by_ledger;
use sb_js::{JsError, JsString, trim_units};

use super::coverage::{coverage_gap_of, coverage_requirement_of};
use super::retry_policy::capability_gap_work;
use crate::re::{Rx, js_regex};
use crate::units::js;

js_regex!(SPACES, r"\s+", "g");
// ", attempt 3" / " (attempt 3 of 5)" / " — try 2"
js_regex!(
    ATTEMPT_TAIL,
    r"[\s,;:—–-]*\(?\b(?:attempt|try|retry|round|pass|iteration)\b\s*#?\d+(?:\s*(?:of|\/)\s*\d+)?\)?\s*$",
    "i"
);
// a trailing timestamp or run id the reporter appended
js_regex!(
    TIME_TAIL,
    r"[\s,;:—–-]*\b(?:at|on)\s+\d{4}-\d{2}-\d{2}[T\s][\d:.]+Z?\s*$",
    "i"
);
js_regex!(
    RUN_TAIL,
    r"[\s,;:—–-]*\b(?:run|task)\s+[A-Za-z0-9_-]{6,}\s*$",
    "i"
);

/// A requirement's identity FOR CLOSURE: its own text, whitespace collapsed, case preserved.
/// An identity outranks the wording.
pub fn requirement_key(text: &JsString) -> Result<JsString, JsError> {
    let decoded = decode_requirement(text)?;
    if let Some(identity) = &decoded.identity {
        return Ok(JsString::from(format!(
            "req:{}#{}",
            identity.lineage,
            content_fingerprint(&decoded.text.to_string_lossy())?
        )));
    }
    let mut key = SPACES.sub(trim_units(text.units()), " ")?;
    key = ATTEMPT_TAIL.sub(&key, "")?;
    key = TIME_TAIL.sub(&key, "")?;
    key = RUN_TAIL.sub(&key, "")?;
    Ok(js(trim_units(&key).to_vec()))
}

/// A coverage requirement's identity: its own text, normalized, never a prefix.
pub fn gap_key(gap: &JsString) -> Result<JsString, JsError> {
    requirement_key(gap)
}

/// A REQUIREMENT ALREADY IN FLIGHT KEEPS THE IDENTITY IT HAS, including none: the audit's
/// re-listing of one comes back as the campaign's own string.
pub fn restore_legacy_wordings(
    milestones: &[CampaignMilestone],
    pending_coverage_gaps: Option<&[JsString]>,
    named: &[JsString],
) -> Result<Vec<JsString>, JsError> {
    let mut legacy: Vec<(JsString, JsString)> = Vec::new();
    let mut remember = |raw: &JsString| -> Result<(), JsError> {
        if raw.is_empty() || decode_requirement(raw)?.identity.is_some() {
            return Ok(());
        }
        let key = requirement_key(raw)?;
        if !key.is_empty() && !legacy.iter().any(|(k, _)| *k == key) {
            legacy.push((key, raw.clone()));
        }
        Ok(())
    };
    for m in milestones {
        if !m.spec.id.starts_with("mcov") {
            continue;
        }
        // ONLY WHERE IT IS IDENTIFIED: a truncated title would merge two requirements.
        let own = coverage_requirement_of(m)?;
        if own.identified {
            remember(&own.text)?;
        }
    }
    for gap in pending_coverage_gaps.unwrap_or_default() {
        remember(gap)?;
    }
    if legacy.is_empty() {
        return Ok(named.to_vec());
    }
    named
        .iter()
        .map(|item| {
            let decoded = decode_requirement(item)?;
            if decoded.identity.is_none() {
                return Ok(item.clone());
            }
            let key = requirement_key(&decoded.text)?;
            Ok(legacy
                .iter()
                .find(|(k, _)| *k == key)
                .map_or_else(|| item.clone(), |(_, raw)| raw.clone()))
        })
        .collect()
}

/// Does this sprint's recorded closure still describe the tree in front of us?
pub fn closure_holds(
    coverage_closed: Option<bool>,
    coverage_closed_revision: Option<&str>,
    revision: &str,
) -> bool {
    if coverage_closed != Some(true) {
        return false;
    }
    match coverage_closed_revision {
        Some(at) if !at.is_empty() && !revision.is_empty() => at == revision,
        _ => false,
    }
}

/// The requirement ledger that decides closure, or `None` when the closure resolver still does.
pub fn closing_ledger(
    campaign: &Campaign,
    mode: Option<ScopeGateMode>,
) -> Option<&RequirementLedger> {
    if mode != Some(ScopeGateMode::On) || campaign.requirements_unreadable == Some(true) {
        return None;
    }
    campaign.requirements.as_ref()
}

/// The identities a row answers to in the coverage record.
fn row_identities(row: &RequirementRow) -> Result<Vec<String>, JsError> {
    let mut out = vec![row.rid.clone()];
    if let Some(identity) = decode_requirement(&row.encoded)?.identity {
        out.push(identity.id);
        out.push(identity.lineage);
    }
    Ok(out)
}

/// The ledger rows a coverage sprint carries: its `requirementIds`, or the row its requirement
/// encodes, by id or by lineage.
pub fn rows_carried_by<'a>(
    ledger: &'a RequirementLedger,
    requirement_ids: Option<&[String]>,
    coverage_gap: Option<&JsString>,
) -> Result<Vec<&'a RequirementRow>, JsError> {
    let ids = requirement_ids.unwrap_or_default();
    let identity = match coverage_gap.filter(|g| !g.is_empty()) {
        Some(gap) => decode_requirement(gap)?.identity,
        None => None,
    };
    let mut rows = Vec::new();
    for row in &ledger.rows {
        let carried = ids.contains(&row.rid)
            || match &identity {
                Some(identity) => row_identities(row)?
                    .iter()
                    .any(|id| *id == identity.id || *id == identity.lineage),
                None => false,
            };
        if carried {
            rows.push(row);
        }
    }
    Ok(rows)
}

/// The rows a ledger leaves open on this revision.
pub fn open_ledger_rows<'a>(
    ledger: &'a RequirementLedger,
    revision: &str,
) -> Vec<&'a RequirementRow> {
    ledger
        .rows
        .iter()
        .filter(|row| {
            row_blocks(row)
                && (row.status == RequirementStatus::CheckFault || !closes_by_ledger(row, revision))
        })
        .collect()
}

/// Capability gaps whose repair has proven closure, cleared from the milestones that recorded
/// them.
pub fn reconcile_capability_gaps(
    milestones: &mut [CampaignMilestone],
) -> Result<Vec<JsString>, JsError> {
    struct Repair {
        key: JsString,
        at: usize,
        started_at_ms: Option<f64>,
    }
    let mut repairs = Vec::new();
    for (at, m) in milestones.iter().enumerate() {
        if !m.spec.id.starts_with("mcov") || m.status != MilestoneStatus::Green {
            continue;
        }
        // …AND THAT DOES NOT STILL REPORT IT.
        if let Some(gap) = &m.evidence.capability_gap
            && gap_key(&capability_gap_work(gap))? == gap_key(&coverage_gap_of(m)?)?
        {
            continue;
        }
        repairs.push(Repair {
            key: gap_key(&coverage_gap_of(m)?)?,
            at,
            started_at_ms: m.evidence.attempt_started_at_ms,
        });
    }
    if repairs.is_empty() {
        return Ok(Vec::new());
    }
    let mut reconciled = Vec::new();
    for (at, m) in milestones.iter_mut().enumerate() {
        let Some(gap) = m.evidence.capability_gap.clone() else {
            continue;
        };
        let key = gap_key(&capability_gap_work(&gap))?;
        // A REPAIR CLOSES WHAT CAME BEFORE IT: by the clock when both sides carry one.
        let reported_at = m.evidence.attempt_started_at_ms;
        let closes = repairs.iter().any(|r| {
            r.key == key
                && match (r.started_at_ms, reported_at) {
                    (Some(started), Some(reported)) => started > reported,
                    _ => r.at > at,
                }
        });
        if !closes {
            continue;
        }
        reconciled.push(gap);
        m.evidence.capability_gap = None;
    }
    Ok(reconciled)
}
