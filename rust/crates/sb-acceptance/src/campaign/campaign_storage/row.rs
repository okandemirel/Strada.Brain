//! A stored row as a campaign. A damaged JSON column costs what it says in the original and
//! never the row.

use sb_js::json::{self, Object, Value};
use sb_js::{JsString, sort_by};
use std::sync::Arc;

use super::codec;
use super::records::{StoredCampaign, StoredRaw};
use crate::campaign::campaign_report_parsers::{
    is_record, parse_independent_review, parse_plan_coverage,
};
use crate::campaign::model::{
    ArtifactPerf, Campaign, CampaignState, DeliveryState, StartedFrom, StoredEntry,
    VerifiedSessions,
};
use crate::campaign::scope_types::{
    REQUIREMENT_KINDS, REQUIREMENT_STATUSES, RequirementLedger, RequirementStatus,
};

pub(super) fn text(row: &Object, key: &str) -> Option<JsString> {
    row.get(key).and_then(Value::as_str).cloned()
}

pub(super) fn string(row: &Object, key: &str) -> String {
    text(row, key).map_or_else(String::new, |s| s.to_string_lossy())
}

pub(super) fn number(row: &Object, key: &str) -> Option<f64> {
    row.get(key).and_then(Value::as_number)
}

fn is_blank(raw: &JsString) -> bool {
    sb_js::trim(&raw.to_string_lossy()).is_empty()
}

fn finite(value: Option<&Value>) -> bool {
    value.and_then(Value::as_number).is_some_and(f64::is_finite)
}

/// `/^[0-9a-f]{64}$/`.
fn is_digest(text: &JsString) -> bool {
    text.units().len() == 64
        && text
            .units()
            .iter()
            .all(|&u| matches!(u8::try_from(u), Ok(b'0'..=b'9' | b'a'..=b'f')))
}

fn whole_from_one(value: &Value) -> Option<f64> {
    value
        .as_number()
        .filter(|n| n.is_finite() && n.fract() == 0.0 && *n >= 1.0)
}

fn read_indices(value: Option<&Value>) -> Option<Vec<f64>> {
    let mut indices: Vec<f64> = Vec::new();
    for entry in value?.as_array()? {
        let entry = whole_from_one(entry)?;
        if !indices.contains(&entry) {
            indices.push(entry);
        }
    }
    sort_by(&mut indices, |a, b| a - b);
    Some(indices)
}

/// The entries of `value` under a digest that `read` makes something of.
fn by_digest<T>(
    value: Option<&Value>,
    read: impl Fn(&Value) -> Option<T>,
) -> Option<Vec<(String, T)>> {
    let entries: Vec<(String, T)> = value?
        .as_object()?
        .iter()
        .filter(|(digest, _)| is_digest(digest))
        .filter_map(|(digest, v)| Some((digest.to_string_lossy(), read(v)?)))
        .collect();
    (!entries.is_empty()).then_some(entries)
}

fn perf(value: &Value) -> Option<ArtifactPerf> {
    let p = value.as_object()?;
    let num = |key: &str| {
        p.get(key)
            .and_then(Value::as_number)
            .filter(|n| n.is_finite())
    };
    let entry = ArtifactPerf {
        avg_fps: num("avgFps"),
        worst_frame_ms: num("worstFrameMs"),
        boot_seconds: num("bootSeconds"),
    };
    (entry != ArtifactPerf::default()).then_some(entry)
}

/// Session coverage accumulated across runs, or nothing: a row it cannot read is no coverage.
fn parse_verified_sessions(raw: Option<&JsString>) -> Option<VerifiedSessions> {
    let raw = raw.filter(|r| !is_blank(r))?;
    let doc = json::parse_js(raw).ok()?;
    let artifact = doc
        .get("artifact")
        .and_then(Value::as_str)
        .filter(|a| !a.units().is_empty())?
        .to_string_lossy();
    let indices = read_indices(doc.get("indices")).filter(|i| !i.is_empty())?;
    Some(VerifiedSessions {
        artifact,
        indices,
        // A malformed entry drops that entry, never the row.
        by_artifact: by_digest(doc.get("byArtifact"), |list| {
            read_indices(Some(list)).filter(|i| !i.is_empty())
        }),
        catalogue_by_artifact: by_digest(doc.get("catalogueByArtifact"), whole_from_one),
        perf_by_artifact: by_digest(doc.get("perfByArtifact"), perf),
    })
}

/// Row ids whose system-written check could not be made to work, in ledger order. A fault
/// persists only as `status: "check-fault"`.
pub fn check_faults_of(ledger: Option<&RequirementLedger>) -> Vec<String> {
    ledger.map_or_else(Vec::new, |ledger| {
        ledger
            .rows
            .iter()
            .filter(|row| row.status == RequirementStatus::CheckFault)
            .map(|row| row.rid.clone())
            .collect()
    })
}

enum StoredLedger {
    None,
    Unreadable,
    Read(Value),
}

/// The stored ledger, or nothing. An unreadable ledger is not an absent one: it is read whole
/// or not at all.
fn parse_requirement_ledger(raw: Option<&JsString>) -> StoredLedger {
    let Some(raw) = raw.filter(|r| !is_blank(r)) else {
        return StoredLedger::None;
    };
    match json::parse_js(raw) {
        Ok(parsed) if is_readable_ledger(&parsed) => StoredLedger::Read(parsed),
        _ => StoredLedger::Unreadable,
    }
}

fn is_readable_ledger(value: &Value) -> bool {
    if !is_record(value) || value.get("version").and_then(Value::as_number) != Some(1.0) {
        return false;
    }
    if value.get("gddSha256").and_then(Value::as_str).is_none() || !finite(value.get("gddRevision"))
    {
        return false;
    }
    if !finite(value.get("extractedAtMs")) || !finite(value.get("llmAdded")) {
        return false;
    }
    let Some(overflow) = value.get("overflow").filter(|o| is_record(o)) else {
        return false;
    };
    if !finite(overflow.get("count"))
        || overflow.get("sections").and_then(Value::as_array).is_none()
    {
        return false;
    }
    let rows = value.get("rows").and_then(Value::as_array);
    let (Some(_), Some(rows)) = (value.get("numberingGaps").and_then(Value::as_array), rows) else {
        return false;
    };
    let mut rids = std::collections::HashSet::new();
    // Results, budgets and waivers are all keyed by rid: two rows sharing one is damage.
    rows.iter().all(|row| {
        is_readable_row(row)
            && row
                .get("rid")
                .and_then(Value::as_str)
                .is_some_and(|rid| rids.insert(rid))
    })
}

fn is_readable_row(row: &Value) -> bool {
    let has_text = |key: &str| row.get(key).and_then(Value::as_str).is_some();
    let one_of = |key: &str, known: &[&str]| {
        row.get(key)
            .and_then(Value::as_str)
            .and_then(JsString::to_utf8)
            .is_some_and(|v| known.contains(&v.as_str()))
    };
    is_record(row)
        && row
            .get("rid")
            .and_then(Value::as_str)
            .is_some_and(|rid| !rid.units().is_empty())
        && has_text("encoded")
        && has_text("text")
        && has_text("section")
        && one_of("kind", &REQUIREMENT_KINDS.map(|k| k.as_str()))
        && one_of("status", &REQUIREMENT_STATUSES.map(|s| s.as_str()))
        && row.get("ownership").and_then(Value::as_array).is_some()
        && row.get("checks").and_then(Value::as_array).is_some()
}

/// The gap queue as stored: a JSON array of strings, or nothing at all. An unreadable queue is
/// not an empty one.
fn parse_gap_queue(raw: Option<&JsString>) -> (Option<Vec<JsString>>, bool) {
    let Some(raw) = raw.filter(|r| !is_blank(r)) else {
        return (None, false);
    };
    let Ok(parsed) = json::parse_js(raw) else {
        return (None, true);
    };
    let Some(entries) = parsed.as_array() else {
        return (None, true);
    };
    let items: Vec<JsString> = entries
        .iter()
        .filter_map(Value::as_str)
        .filter(|x| !is_blank(x))
        .cloned()
        .collect();
    if items.is_empty() {
        return (None, !entries.is_empty());
    }
    // Some entries usable and some not is still a partial loss.
    let partial = items.len() < entries.len();
    (Some(items), partial)
}

/// The number columns the original reads as they are.
const NUMBER_COLUMNS: [&str; 14] = [
    "draft_attempts",
    "current_milestone",
    "created_at",
    "updated_at",
    "auto_revive_at",
    "draft_deferred_since",
    "unmeasurable_revives",
    "implementation_revives",
    "delivery_revives",
    "delivery_rounds_total",
    "stop_requested_at",
    "stop_generation",
    "gdd_revision",
    "scope_gate_since",
];

pub(super) fn row_to_campaign(row: &Object) -> StoredCampaign {
    // A corrupt ladder must not kill resume: it is read as empty.
    let stored_milestones = text(row, "milestones_json")
        .and_then(|raw| json::parse_js(&raw).ok())
        .filter(|parsed| parsed.as_array().is_some());
    let milestones = stored_milestones
        .as_ref()
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|entry| {
                    let mut milestone = codec::decode_milestone(entry);
                    milestone.stored = StoredEntry(Some(Arc::new(entry.clone())));
                    milestone
                })
                .collect()
        })
        .unwrap_or_default();

    let (pending_coverage_gaps, queue_unreadable) =
        parse_gap_queue(text(row, "pending_coverage_gaps").as_ref());
    // The stored flag or this load's own reading: a row damaged once stays flagged across
    // saves until an audit re-establishes the requirements.
    let queue_unreadable =
        queue_unreadable || number(row, "coverage_queue_unreadable") == Some(1.0);

    let (stored_ledger, requirements_unreadable) =
        match parse_requirement_ledger(text(row, "requirements_json").as_ref()) {
            StoredLedger::None => (None, false),
            StoredLedger::Unreadable => (None, true),
            StoredLedger::Read(value) => (Some(value), false),
        };
    let requirements = stored_ledger.as_ref().map(codec::decode_ledger);
    let faults = check_faults_of(requirements.as_ref());

    // A truthy column: present and not empty.
    let filled = |key: &str| text(row, key).filter(|t| !t.units().is_empty());

    let campaign = Campaign {
        id: string(row, "id"),
        chat_id: string(row, "chat_id"),
        channel_type: string(row, "channel_type"),
        user_id: string(row, "user_id"),
        conversation_id: text(row, "conversation_id").map(|s| s.to_string_lossy()),
        project_root: string(row, "project_root"),
        // Only a hand edit writes a state outside the list; it reads as failed.
        state: CampaignState::parse(&string(row, "state")).unwrap_or(CampaignState::Failed),
        idea_text: text(row, "idea_text"),
        started_from: StartedFrom::parse(&string(row, "started_from")),
        gdd_path: text(row, "gdd_path").map(|s| s.to_string_lossy()),
        gdd_to_confirm: (number(row, "gdd_to_confirm") == Some(1.0)).then_some(true),
        plan_coverage: filled("plan_coverage").and_then(|raw| parse_plan_coverage(&raw)),
        gdd_text: text(row, "gdd_text"),
        gdd_sha256: text(row, "gdd_sha256").map(|s| s.to_string_lossy()),
        gdd_revision: number(row, "gdd_revision"),
        draft_task_id: text(row, "draft_task_id").map(|s| s.to_string_lossy()),
        draft_attempts: number(row, "draft_attempts").unwrap_or(0.0),
        draft_deferred_since: number(row, "draft_deferred_since"),
        milestones,
        current_milestone: number(row, "current_milestone").unwrap_or(0.0),
        created_at: number(row, "created_at").unwrap_or(0.0),
        updated_at: number(row, "updated_at").unwrap_or(0.0),
        last_error: text(row, "last_error"),
        auto_revive_at: number(row, "auto_revive_at"),
        stop_requested_at: number(row, "stop_requested_at"),
        stop_generation: number(row, "stop_generation"),
        requirements,
        requirements_unreadable: requirements_unreadable.then_some(true),
        check_faults: (!faults.is_empty()).then_some(faults),
        scope_gate_since: number(row, "scope_gate_since"),
        delivery: DeliveryState {
            unmeasurable_revives: number(row, "unmeasurable_revives"),
            implementation_revives: number(row, "implementation_revives"),
            pending_coverage_gaps,
            delivery_revives: number(row, "delivery_revives"),
            delivery_rounds_total: number(row, "delivery_rounds_total"),
            delivery_proofs_signature: text(row, "delivery_proofs_signature"),
            delivery_reported: Some(number(row, "delivery_reported") == Some(1.0)),
            // The independent opinion, so a boot resend has the review to resend.
            independent_review: filled("independent_review")
                .and_then(|raw| parse_independent_review(&raw)),
            coverage_audit_note: text(row, "coverage_audit_note"),
            coverage_queue_unreadable: queue_unreadable.then_some(true),
            // Coverage accumulated across runs, keyed by the artifact it was measured on.
            verified_sessions: parse_verified_sessions(text(row, "verified_sessions").as_ref()),
        },
    };
    StoredCampaign {
        campaign,
        raw: StoredRaw {
            requirements: stored_ledger,
            columns: NUMBER_COLUMNS
                .iter()
                .filter_map(|&name| {
                    let value = row.get(name).filter(|v| v.as_str().is_some())?;
                    Some((name, value.clone()))
                })
                .collect(),
        },
    }
}
