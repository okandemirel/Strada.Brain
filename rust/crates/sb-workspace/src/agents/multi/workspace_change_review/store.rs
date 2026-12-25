//! Reading and writing the records and the decisions kept beside them.

use std::fs;

use sb_js::dir::{Kind, read_dir_sorted};
use sb_js::json::{self, Object, Value};
use sb_js::{JsString, path, sort_by};
use sb_log::logger::{Meta, MetaValue, get_logger_safe};
use sb_rt::agents::multi::project_mutation_queue::with_project_mutation;
use sb_rt::{date_now, start};

use super::model::{
    ChangeReviewRecord, ChangeReviewStatus, change_review_dir, change_review_root, history_of,
    is_review_id, untrusted_change,
};
use crate::error::Result;
use crate::fsx;

const RECORD_FILE: &str = "review.json";
const DECISION_FILE: &str = "decision.json";

/// Eight hex digits no other writer of the same file has.
pub(super) fn short_id() -> String {
    let mut bytes = [0_u8; 4];
    if getrandom::fill(&mut bytes).is_err() {
        bytes = std::process::id().to_le_bytes();
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Write `value` to `<dir>/<name>` through a temporary file and a rename.
fn write_atomically(dir: &str, name: &str, value: &Value) -> Result<()> {
    fsx::make_dirs(dir)?;
    let target = path::join(&[dir, name]);
    let tmp = format!("{target}.{}.tmp", short_id());
    fs::write(&tmp, json::stringify_pretty(value, "  ")?)
        .map_err(|e| fsx::error(&e, "open", &tmp))?;
    fs::rename(&tmp, &target).map_err(|e| fsx::error2(&e, "rename", &tmp, &target))?;
    Ok(())
}

/// Write the record, atomically: it is the only thing that says where a user's previous bytes
/// are kept.
pub fn write_change_review(record: &ChangeReviewRecord) -> Result<()> {
    let dir = change_review_dir(&record.project_root, &record.review_id)?;
    write_atomically(&dir, RECORD_FILE, &record.to_value())
}

/// The record of `review_id`, or nothing where there is none that reads.
pub fn read_change_review(project_root: &str, review_id: &str) -> Option<ChangeReviewRecord> {
    let dir = change_review_dir(project_root, review_id).ok()?;
    let text = fsx::read_text(&path::join(&[&dir, RECORD_FILE])).ok()?;
    let raw = json::parse(&text).ok()?;
    if raw.get("version").and_then(Value::as_number) != Some(1.0) {
        return None;
    }
    let recorded = raw.get("reviewId")?.as_str()?.clone();
    let changes = raw.get("changes")?.as_array()?;
    // The record travels with the project directory: the caller's root, not the recorded one.
    let root = fsx::resolve(&[project_root]);
    let mut kept = Vec::new();
    for change in changes {
        kept.extend(untrusted_change(&root, review_id, change).ok()?);
    }
    let string = |key: &str| -> Option<JsString> { raw.get(key)?.as_str().cloned() };
    let number = |key: &str| raw.get(key).and_then(Value::as_number);
    Some(ChangeReviewRecord {
        lease_id: string("leaseId").unwrap_or_else(|| recorded.clone()),
        review_id: recorded.to_string_lossy(),
        project_root: root,
        label: string("label"),
        task_id: string("taskId"),
        created_at: number("createdAt").unwrap_or(0.0),
        changes: kept,
        history: history_of(raw.get("history")),
        status: ChangeReviewStatus::parse(raw.get("status")).unwrap_or(ChangeReviewStatus::Open),
        resolved_at: number("resolvedAt"),
    })
}

/// Every review this project holds, newest first.
pub fn list_change_reviews(project_root: &str) -> Vec<ChangeReviewRecord> {
    let Ok(entries) = read_dir_sorted(change_review_root(project_root)) else {
        return Vec::new();
    };
    let mut records: Vec<ChangeReviewRecord> = entries
        .iter()
        .filter(|e| e.kind == Kind::Directory && is_review_id(&e.name))
        .filter_map(|e| read_change_review(project_root, &e.name))
        .collect();
    sort_by(&mut records, |a, b| b.created_at - a.created_at);
    records
}

/// "Keep what the run did." The record stays; this only records the decision.
pub fn keep_changes(project_root: &str, review_id: &str) -> Result<Option<ChangeReviewRecord>> {
    let Some(mut record) = read_change_review(project_root, review_id) else {
        return Ok(None);
    };
    record.status = ChangeReviewStatus::Kept;
    record.resolved_at = Some(date_now());
    write_change_review(&record)?;
    Ok(Some(record))
}

/// [`keep_changes`], queued behind whatever else is mutating this project.
pub async fn keep_changes_exclusive(
    project_root: String,
    review_id: String,
) -> Result<Option<ChangeReviewRecord>> {
    let root = project_root.clone();
    // `return withProjectMutation(...)`.
    start(async move {
        with_project_mutation(&root, move || async move {
            keep_changes(&project_root, &review_id)
        })
        .await
    })
    .await
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Keep,
    Undo,
}

impl Decision {
    pub fn as_str(self) -> &'static str {
        match self {
            Decision::Keep => "keep",
            Decision::Undo => "undo",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecordedDecision {
    pub path: String,
    pub decision: Decision,
    /// The object as a record read back holds it, other keys and all; `None` for a new one.
    pub raw: Option<Object>,
}

/// What was decided about a review, and what the caller was told; `version` is always 1.
#[derive(Clone, Debug, PartialEq)]
pub struct RecordedDecisionOutcome {
    pub review_id: String,
    pub at: f64,
    /// Exactly what was asked for, so a retry can be matched against it.
    pub decisions: Vec<RecordedDecision>,
    pub on_blocked: Option<super::OnBlocked>,
    /// The answer that was sent, verbatim; [`Value::Undefined`] where there was none.
    pub response: Value,
}

/// Persist the answer a decision got.
pub fn write_decision_outcome(project_root: &str, outcome: &RecordedDecisionOutcome) -> Result<()> {
    let dir = change_review_dir(project_root, &outcome.review_id)?;
    let decisions = outcome
        .decisions
        .iter()
        .map(|d| {
            if let Some(raw) = &d.raw {
                return Value::Object(raw.clone());
            }
            let mut o = Object::new();
            o.insert("path", d.path.as_str());
            o.insert("decision", d.decision.as_str());
            Value::Object(o)
        })
        .collect();
    let mut o = Object::new();
    o.insert("version", 1.0);
    o.insert("reviewId", outcome.review_id.as_str());
    o.insert("at", outcome.at);
    o.insert("decisions", Value::Array(decisions));
    if let Some(on_blocked) = outcome.on_blocked {
        o.insert("onBlocked", on_blocked.as_str());
    }
    o.insert("response", outcome.response.clone());
    write_atomically(&dir, DECISION_FILE, &Value::Object(o))
}

pub fn read_decision_outcome(
    project_root: &str,
    review_id: &str,
) -> Option<RecordedDecisionOutcome> {
    let dir = change_review_dir(project_root, review_id).ok()?;
    let text = fsx::read_text(&path::join(&[&dir, DECISION_FILE])).ok()?;
    let raw = json::parse(&text).ok()?;
    if raw.get("version").and_then(Value::as_number) != Some(1.0) {
        return None;
    }
    let review_id = raw.get("reviewId")?.as_str()?.to_string_lossy();
    let mut decisions = Vec::new();
    for d in raw.get("decisions")?.as_array()? {
        // `d?.path` of null is undefined, so null is dropped with the rest.
        let text = |key: &str| Some(d.get(key)?.as_str()?.to_string_lossy());
        let decision = match text("decision").as_deref() {
            Some("keep") => Decision::Keep,
            Some("undo") => Decision::Undo,
            _ => continue,
        };
        if let Some(path) = text("path") {
            decisions.push(RecordedDecision {
                path,
                decision,
                raw: d.as_object().cloned(),
            });
        }
    }
    Some(RecordedDecisionOutcome {
        review_id,
        at: raw.get("at").and_then(Value::as_number).unwrap_or(0.0),
        decisions,
        on_blocked: raw
            .get("onBlocked")
            .and_then(Value::as_str)
            .and_then(|s| super::OnBlocked::parse(&s.to_string_lossy())),
        response: raw.get("response").cloned().unwrap_or(Value::Undefined),
    })
}

/// Drop a review and everything it keeps.
pub fn discard_change_review(project_root: &str, review_id: &str) -> Result<()> {
    fsx::remove_tree(&change_review_dir(project_root, review_id)?)?;
    Ok(())
}

/// How many runs' worth of undo material a project keeps.
pub const MAX_CHANGE_REVIEWS: usize = 20;

/// Retire the oldest reviews beyond `keep`, with the copies they hold.
pub fn prune_change_reviews(project_root: &str, keep: usize) -> Result<usize> {
    let reviews = list_change_reviews(project_root);
    if reviews.len() <= keep {
        return Ok(0);
    }
    let mut removed = 0;
    for review in reviews.iter().skip(keep) {
        // A review that cannot be removed is not worth failing anything over.
        if discard_change_review(project_root, &review.review_id).is_ok() {
            removed += 1;
        }
    }
    if removed > 0 {
        let meta: Meta = [
            ("removed", MetaValue::from(removed as f64)),
            ("kept", MetaValue::from(reviews.len().min(keep) as f64)),
        ]
        .into_iter()
        .collect();
        get_logger_safe().info("Retired old change reviews", Some(meta))?;
    }
    Ok(removed)
}
