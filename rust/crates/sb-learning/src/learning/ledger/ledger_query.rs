//! The reading half of the ledger.

use sb_contracts::learning::types::{
    Instinct, InstinctStatus, InstinctType, RuntimeArtifactState, ScopeType,
};
use sb_js::json::Value;
use sb_js::{ErrorKind, JsError, JsString, sort_by};

use super::stored::{at_least, counter, greater, minus, number_of, plus, string_of, truthy};
use crate::host::date_now;
use crate::learning::storage::learning_storage::{
    CreditFilter, CreditSplit, ExposureFilter, InstinctFilter, LearningStorage,
    LearningStorageError, LifecycleFilter, StoredCredit, StoredScope,
};
use crate::text::{includes, lower, slice_end, trimmed};

/// What a ledger call throws.
#[derive(Debug, thiserror::Error)]
pub enum LedgerError {
    #[error("{0}")]
    Storage(#[from] LearningStorageError),
    #[error("{}", .0.message)]
    Js(#[from] JsError),
}

impl LedgerError {
    /// `error.name`.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Storage(e) => e.name(),
            Self::Js(e) => match e.kind {
                ErrorKind::SyntaxError => "SyntaxError",
                ErrorKind::TypeError => "TypeError",
                ErrorKind::RangeError => "RangeError",
            },
        }
    }
}

/// The statuses a run can still be shown.
const RETRIEVABLE: [&str; 3] = ["active", "proposed", "permanent"];

/// Feedback types that count against a piece of guidance.
fn negative_feedback(kind: &str) -> bool {
    kind == "thumbs_down" || kind == "correction"
}

#[derive(Clone, Debug, PartialEq)]
pub struct LedgerOrigin {
    /// The time, as the row holds it.
    pub created_at: Value,
    /// The session the rule was learned in, when it was recorded.
    pub origin_session_id: Option<String>,
    /// The trajectories it was generalised from: the list, as the row holds it.
    pub source_trajectory_ids: Value,
    /// Who owns a user-scoped rule.
    pub owner: Option<String>,
    pub scope_type: Option<ScopeType>,
    /// True when it was seeded at startup rather than learned.
    pub seeded: bool,
    pub scopes: Vec<StoredScope>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LedgerFeedback {
    pub thumbs_up: f64,
    pub thumbs_down: f64,
    pub teaching: f64,
    pub correction: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LedgerEvidence {
    /// Runs/outcomes that went its way, and against it; the first as the counters
    /// hold it.
    pub r#for: Value,
    pub against: f64,
    /// Runs shown the rule that did not use it: not in `against`.
    pub shown_not_applied: f64,
    pub confidence: f64,
    pub bayesian_alpha: f64,
    pub bayesian_beta: f64,
    pub feedback: LedgerFeedback,
    /// Earliest dated evidence against it, as its row holds it.
    pub first_negative_at: Option<Value>,
    pub last_negative_at: Option<Value>,
    /// Negative evidence is counted but nothing is dated.
    pub negative_evidence_undated: bool,
    /// Nothing has been measured either way.
    pub unmeasured: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LedgerTransition {
    pub from_status: InstinctStatus,
    pub to_status: InstinctStatus,
    pub reason: JsString,
    pub confidence_at_transition: f64,
    pub at: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LiveArtifact {
    pub id: String,
    pub name: JsString,
    pub state: RuntimeArtifactState,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LedgerEffect {
    /// Can a run still be shown this guidance right now?
    pub in_effect: bool,
    /// Why it is (or is no longer) in effect.
    pub why: JsString,
    pub retired_at: Option<Value>,
    pub retired_reason: Option<JsString>,
    /// Generated artifacts still carrying the guidance.
    pub live_artifacts: Vec<LiveArtifact>,
    /// First dated evidence against it to the status change.
    pub ms_from_first_negative_to_retirement: Option<f64>,
    /// First dated evidence against it to the moment every carrier stopped.
    pub ms_from_first_negative_to_no_effect: Option<f64>,
    /// When the last carrier stopped.
    pub no_effect_at: Option<Value>,
    /// Why the time-to-no-effect measure could not be completed.
    pub no_effect_pending_reason: Option<JsString>,
    /// Still in effect with evidence against it: for how long.
    pub ms_wrong_and_still_in_effect: Option<f64>,
    /// Runs shown the guidance after the retirement.
    pub runs_after_retirement: f64,
    /// Shown before the retirement, settled after.
    pub runs_settled_after_retirement_exposed_before: f64,
    /// Settled after the retirement with no recorded exposure time.
    pub runs_after_retirement_exposure_unknown: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InstinctLedgerEntry {
    pub id: String,
    pub name: JsString,
    pub r#type: InstinctType,
    pub status: InstinctStatus,
    pub trigger: JsString,
    pub action: JsString,
    pub origin: LedgerOrigin,
    pub evidence: LedgerEvidence,
    /// The runs that applied it, newest first (bounded).
    pub runs: Vec<StoredCredit>,
    /// The runs shown it that did not use it.
    pub shown_not_applied: Vec<StoredCredit>,
    /// Every status change, oldest first.
    pub timeline: Vec<LedgerTransition>,
    pub effect: LedgerEffect,
}

/// Is this status one a run can still be shown?
pub fn is_retrievable_status(status: &str) -> bool {
    RETRIEVABLE.contains(&status)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LedgerOptions {
    pub run_limit: Option<f64>,
    pub now: Option<f64>,
}

fn non_empty(text: &Option<String>) -> Option<String> {
    text.clone().filter(|t| !t.is_empty())
}

/// `.sort((a, b) => a - b)`.
fn ascending(a: &Value, b: &Value) -> f64 {
    minus(a, b).unwrap_or(f64::NAN)
}

/// `Math.max(0, now - first)`.
fn since(now: f64, first: &Value) -> Result<f64, JsError> {
    Ok(greater(0.0, now - number_of(first)?))
}

/// `a.map((x) => `${x.name} (${x.state})`).join(", ")`.
fn carriers(artifacts: &[LiveArtifact]) -> JsString {
    let mut out = JsString::new();
    for (i, a) in artifacts.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        out.push(&a.name);
        out.push_str(&format!(" ({})", a.state));
    }
    out
}

fn live_artifacts(
    storage: &LearningStorage,
    instinct_id: &str,
) -> Result<Vec<LiveArtifact>, LearningStorageError> {
    Ok(storage
        .get_runtime_artifacts_by_source_instinct(instinct_id)?
        .into_iter()
        .filter(|a| matches!(a.state.as_str(), "active" | "shadow"))
        .map(|a| LiveArtifact {
            id: a.id.to_string(),
            name: a.name,
            state: a.state,
        })
        .collect())
}

/// The whole record for one piece of guidance.
pub fn build_instinct_ledger(
    storage: &LearningStorage,
    instinct_id: &str,
    options: LedgerOptions,
) -> Result<Option<InstinctLedgerEntry>, LedgerError> {
    let Some(instinct) = storage.get_instinct(instinct_id)? else {
        return Ok(None);
    };
    let stored = storage.get_stored_origin(instinct_id)?.unwrap_or_default();
    let now = options.now.unwrap_or_else(date_now);
    let run_limit = options.run_limit.unwrap_or(50.0);
    let of_instinct = |limit| CreditFilter {
        instinct_id: Some(instinct_id.to_owned()),
        limit,
        ..CreditFilter::default()
    };

    let credits = storage.get_stored_credits(&of_instinct(Some(run_limit)))?;
    // A failed application and a misfire are different facts.
    let all_credits = storage.get_stored_credits(&of_instinct(None))?;
    let all_failures: Vec<_> = all_credits
        .iter()
        .filter(|c| !c.success && c.applied)
        .collect();
    let all_misfires: Vec<_> = all_credits.iter().filter(|c| !c.applied).collect();
    let feedback = storage.get_stored_feedback_by_instinct(instinct_id)?;
    let mut logs = storage.get_stored_lifecycle_logs(&LifecycleFilter {
        instinct_id: Some(instinct_id.to_owned()),
        ..LifecycleFilter::default()
    })?;
    sort_by(&mut logs, |(_, a), (_, b)| ascending(a, b));

    let mut counts = LedgerFeedback::default();
    for (row, _) in &feedback {
        match row.r#type.as_str() {
            "thumbs_up" => counts.thumbs_up += 1.0,
            "thumbs_down" => counts.thumbs_down += 1.0,
            "teaching" => counts.teaching += 1.0,
            "correction" => counts.correction += 1.0,
            _ => {}
        }
    }

    let mut negative_dates: Vec<Value> = all_failures
        .iter()
        .chain(&all_misfires)
        .map(|c| c.timestamp.clone())
        .chain(
            feedback
                .iter()
                .filter(|(f, _)| negative_feedback(&f.r#type))
                .map(|(_, created_at)| created_at.clone()),
        )
        .collect();
    sort_by(&mut negative_dates, ascending);

    let against = counter(&instinct.stats, "timesFailed");
    let for_count = counter(&instinct.stats, "timesApplied");
    let counted_against = greater(
        greater(number_of(&against)?, all_failures.len() as f64),
        counts.thumbs_down + counts.correction,
    );
    let unmeasured =
        for_count == Value::Number(0.0) && counted_against == 0.0 && credits.is_empty();
    let evidence = LedgerEvidence {
        r#for: for_count,
        against: counted_against,
        shown_not_applied: all_misfires.len() as f64,
        confidence: instinct.confidence,
        bayesian_alpha: instinct.bayesian_alpha.unwrap_or(1.0),
        bayesian_beta: instinct.bayesian_beta.unwrap_or(1.0),
        feedback: counts,
        first_negative_at: negative_dates.first().cloned(),
        last_negative_at: negative_dates.last().cloned(),
        negative_evidence_undated: counted_against > 0.0 && negative_dates.is_empty(),
        unmeasured,
    };

    let artifacts = live_artifacts(storage, instinct_id)?;

    let retirement = logs
        .iter()
        .rev()
        .find(|(l, _)| matches!(l.to_status.as_str(), "deprecated" | "quarantined"));
    let status = instinct.status.clone();
    let status_retrievable = is_retrievable_status(status.as_str());
    let retired_at = (!status_retrievable)
        .then(|| retirement.map_or_else(|| stored.updated_at.clone(), |(_, at)| at.clone()));
    // A run shown the guidance after the retirement is a leak; one shown before and settled
    // after is a queue hop; one with no exposure time cannot be placed.
    let across = match &retired_at {
        None => CreditSplit::default(),
        Some(at) => storage.count_instinct_credits_across_stored(instinct_id, at.clone())?,
    };

    let in_effect = status_retrievable || !artifacts.is_empty();
    let why = if status_retrievable {
        JsString::from(format!("status '{status}' is still offered to runs").as_str())
    } else if !artifacts.is_empty() {
        let mut why = JsString::from(
            format!(
                "the rule is '{status}', but {} generated artifact(s) still carry its guidance: ",
                artifacts.len()
            )
            .as_str(),
        );
        why.push(&carriers(&artifacts));
        why
    } else {
        JsString::from(format!("status '{status}' is never offered to a run").as_str())
    };

    let no_effect = measure_no_effect(
        storage,
        instinct_id,
        &status,
        retired_at.as_ref(),
        &artifacts,
    )?;

    let first = evidence.first_negative_at.as_ref();
    let since_first = |at: Option<&Value>| -> Result<Option<f64>, JsError> {
        match (at, first) {
            (Some(at), Some(first)) if at_least(at, first)? => Ok(Some(minus(at, first)?)),
            _ => Ok(None),
        }
    };
    let effect = LedgerEffect {
        in_effect,
        why,
        retired_reason: retirement
            .map(|(r, _)| r.reason.clone())
            .filter(|r| !r.is_empty()),
        ms_from_first_negative_to_retirement: since_first(retired_at.as_ref())?,
        ms_from_first_negative_to_no_effect: since_first(no_effect.at.as_ref())?,
        no_effect_at: no_effect.at,
        no_effect_pending_reason: no_effect.pending_reason,
        ms_wrong_and_still_in_effect: first
            .filter(|_| in_effect)
            .map(|f| since(now, f))
            .transpose()?,
        retired_at,
        live_artifacts: artifacts,
        runs_after_retirement: across.exposed_after,
        runs_settled_after_retirement_exposed_before: across.settled_after_exposed_before,
        runs_after_retirement_exposure_unknown: across.exposure_unknown,
    };

    let (runs, shown_not_applied): (Vec<_>, Vec<_>) = credits.into_iter().partition(|c| c.applied);
    let origin = LedgerOrigin {
        created_at: stored.created_at,
        origin_session_id: non_empty(&instinct.origin_session_id),
        source_trajectory_ids: stored.source_trajectory_ids,
        owner: non_empty(&instinct.user_id),
        scope_type: instinct
            .scope_type
            .clone()
            .filter(|s| !s.as_str().is_empty()),
        seeded: instinct.seed == Some(true),
        scopes: storage.get_stored_instinct_scopes(instinct_id)?,
    };
    Ok(Some(InstinctLedgerEntry {
        id: instinct.id.to_string(),
        name: instinct.name,
        r#type: instinct.r#type,
        status,
        trigger: instinct.trigger_pattern,
        action: instinct.action,
        origin,
        evidence,
        runs,
        shown_not_applied,
        timeline: logs
            .into_iter()
            .map(|(l, at)| LedgerTransition {
                from_status: l.from_status,
                to_status: l.to_status,
                reason: l.reason,
                confidence_at_transition: l.confidence_at_transition,
                at,
            })
            .collect(),
        effect,
    }))
}

struct NoEffect {
    at: Option<Value>,
    pending_reason: Option<JsString>,
}

/// When the last carrier of the guidance (its status, or a generated artifact) stopped; while one
/// is live, why there is no such moment.
fn measure_no_effect(
    storage: &LearningStorage,
    instinct_id: &str,
    status: &InstinctStatus,
    retired_at: Option<&Value>,
    artifacts: &[LiveArtifact],
) -> Result<NoEffect, LedgerError> {
    let pending = |reason: JsString| {
        Ok(NoEffect {
            at: None,
            pending_reason: Some(reason),
        })
    };
    if is_retrievable_status(status.as_str()) {
        return pending(
            format!("the rule's status '{status}' is still offered to runs")
                .as_str()
                .into(),
        );
    }
    if !artifacts.is_empty() {
        let mut reason = JsString::from(
            format!(
                "{} generated artifact(s) still carry the guidance: ",
                artifacts.len()
            )
            .as_str(),
        );
        reason.push(&carriers(artifacts));
        return pending(reason);
    }
    let Some(retired_at) = retired_at else {
        return pending("the moment the rule stopped being offered is not recorded".into());
    };
    let mut last = retired_at.clone();
    for (_, [retired, rejected, updated]) in
        storage.get_stored_artifacts_by_source_instinct(instinct_id)?
    {
        // A column that is `0`, NULL or an empty text is left out of the artifact.
        let stopped = [retired, rejected]
            .into_iter()
            .find(truthy)
            .unwrap_or(updated);
        if let Value::Number(at) = stopped
            && at > number_of(&last)?
        {
            last = stopped;
        }
    }
    Ok(NoEffect {
        at: Some(last),
        pending_reason: None,
    })
}

/// One rule's share of the exposure coverage.
#[derive(Clone, Debug, PartialEq)]
pub struct ExposureCoverageRow {
    pub instinct_id: String,
    /// Exposures recorded in the window.
    pub shown: f64,
    /// How many of them anything ever judged.
    pub judged: f64,
    pub unjudged: f64,
    pub first_shown_at: f64,
    pub last_shown_at: f64,
}

/// How much of the guidance this installation shows is ever judged.
#[derive(Clone, Debug, PartialEq)]
pub struct ExposureCoverage {
    /// False when no exposure was recorded in the window.
    pub measured: bool,
    pub shown: f64,
    pub judged: f64,
    pub unjudged: f64,
    /// Window start; `None` for everything on record.
    pub since: Option<f64>,
    pub until: f64,
    /// How long exposure rows are kept.
    pub retention_days: Option<f64>,
    /// The requested window starts before retention keeps rows.
    pub window_exceeds_retention: bool,
    pub per_instinct: Vec<ExposureCoverageRow>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CoverageOptions {
    pub since_ms: Option<f64>,
    pub now: Option<f64>,
    pub retention_days: Option<f64>,
}

/// The denominator of the misfire measurement: exposures, and how many were judged.
pub fn exposure_coverage(
    storage: &LearningStorage,
    options: CoverageOptions,
) -> Result<ExposureCoverage, LedgerError> {
    let now = options.now.unwrap_or_else(date_now);
    let rows: Vec<ExposureCoverageRow> = storage
        .get_exposure_coverage(&ExposureFilter {
            since: options.since_ms,
            until: Some(now),
            instinct_id: None,
        })?
        .into_iter()
        .map(|r| ExposureCoverageRow {
            unjudged: r.shown - r.judged,
            instinct_id: r.instinct_id,
            shown: r.shown,
            judged: r.judged,
            first_shown_at: r.first_shown_at,
            last_shown_at: r.last_shown_at,
        })
        .collect();
    let shown = rows.iter().fold(0.0, |sum, r| sum + r.shown);
    let judged = rows.iter().fold(0.0, |sum, r| sum + r.judged);
    // A window is only as long as retention.
    let retained_from = options.retention_days.map(|days| now - days * 86_400_000.0);
    let window_exceeds_retention =
        retained_from.is_some_and(|from| options.since_ms.is_none_or(|since| since < from));
    Ok(ExposureCoverage {
        measured: shown > 0.0,
        shown,
        judged,
        unjudged: shown - judged,
        since: options.since_ms,
        until: now,
        retention_days: options.retention_days,
        window_exceeds_retention,
        per_instinct: rows,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct SuspectGuidance {
    pub id: String,
    pub name: JsString,
    pub status: InstinctStatus,
    pub confidence: f64,
    /// Runs it influenced that failed, and how many in all.
    pub failed_runs: f64,
    pub total_runs: f64,
    /// Runs shown it that did not use it.
    pub shown_not_applied: f64,
    pub negative_feedback: f64,
    pub last_failure_at: Option<Value>,
    pub ms_wrong_and_still_in_effect: Option<f64>,
    /// Why it is on this list.
    pub why: String,
    /// Ranking score: higher is more suspect.
    pub score: Value,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SuspectOptions {
    pub limit: Option<f64>,
    pub now: Option<f64>,
    pub include_retired: Option<bool>,
}

fn all_instincts(storage: &LearningStorage) -> Result<Vec<Instinct>, LearningStorageError> {
    storage.get_instincts(&InstinctFilter::default())
}

/// The guidance most likely to be wrong and still in effect, ranked by the runs it influenced
/// that failed.
pub fn find_suspect_guidance(
    storage: &LearningStorage,
    options: SuspectOptions,
) -> Result<Vec<SuspectGuidance>, LedgerError> {
    let now = options.now.unwrap_or_else(date_now);
    let limit = options.limit.unwrap_or(10.0);
    let mut rows = Vec::new();

    for instinct in all_instincts(storage)? {
        let id = instinct.id.to_string();
        let retrievable = is_retrievable_status(instinct.status.as_str());
        let artifacts = live_artifacts(storage, &id)?;
        let in_effect = retrievable || !artifacts.is_empty();
        if !in_effect && options.include_retired != Some(true) {
            continue;
        }

        let credits = storage.get_stored_credits(&CreditFilter {
            instinct_id: Some(id.clone()),
            ..CreditFilter::default()
        })?;
        // A failed application and a misfire are different facts.
        let failed: Vec<_> = credits.iter().filter(|c| !c.success && c.applied).collect();
        let misfired: Vec<_> = credits.iter().filter(|c| !c.applied).collect();
        let feedback = storage.get_stored_feedback_by_instinct(&id)?;
        let negative: Vec<Value> = feedback
            .iter()
            .filter(|(f, _)| negative_feedback(&f.r#type))
            .map(|(_, created_at)| created_at.clone())
            .collect();
        let counted_failures = counter(&instinct.stats, "timesFailed");
        if failed.is_empty()
            && misfired.is_empty()
            && negative.is_empty()
            && counted_failures == Value::Number(0.0)
        {
            continue;
        }

        let last_failure_at = failed.first().map(|c| c.timestamp.clone());
        let mut dates: Vec<Value> = failed
            .iter()
            .map(|c| c.timestamp.clone())
            // A misfire is dated evidence too.
            .chain(
                misfired
                    .iter()
                    .map(|c| c.exposed_at.clone().unwrap_or_else(|| c.timestamp.clone())),
            )
            .chain(negative.iter().cloned())
            .collect();
        sort_by(&mut dates, ascending);
        let first_negative = dates.first();
        let score =
            failed.len() as f64 * 10.0 + negative.len() as f64 * 5.0 + misfired.len() as f64 * 3.0;
        let score = plus(
            &plus(&score.into(), &counted_failures)?,
            &instinct.confidence.into(),
        )?;
        // What sorting makes of it.
        let rank = number_of(&score)?;
        let mut parts: Vec<String> = Vec::new();
        if !failed.is_empty() {
            parts.push(format!(
                "{} of the {} run(s) it influenced failed",
                failed.len(),
                credits.len()
            ));
        }
        if !negative.is_empty() {
            parts.push(format!(
                "{} negative correction(s)/thumbs-down",
                negative.len()
            ));
        }
        if !misfired.is_empty() {
            parts.push(format!(
                "shown to {} run(s) that did not use it (wasted attempts, action never tried)",
                misfired.len()
            ));
        }
        if failed.is_empty() && number_of(&counted_failures)? > 0.0 {
            parts.push(format!(
                "{} failure(s) counted before the credit ledger existed (undated)",
                string_of(&counted_failures)?
            ));
        }
        if !retrievable && !artifacts.is_empty() {
            parts.push(format!(
                "retired, but {} generated artifact(s) still carry it",
                artifacts.len()
            ));
        }
        rows.push((
            rank,
            SuspectGuidance {
                id,
                name: instinct.name,
                status: instinct.status,
                confidence: instinct.confidence,
                failed_runs: failed.len() as f64,
                total_runs: credits.len() as f64,
                shown_not_applied: misfired.len() as f64,
                negative_feedback: negative.len() as f64,
                last_failure_at,
                ms_wrong_and_still_in_effect: first_negative.map(|f| since(now, f)).transpose()?,
                why: parts.join("; "),
                score,
            },
        ));
    }

    sort_by(&mut rows, |(rank_a, a), (rank_b, b)| {
        let by_score = rank_b - rank_a;
        // `||` takes the second comparison when the first is 0 or NaN.
        if by_score != 0.0 && !by_score.is_nan() {
            by_score
        } else {
            b.failed_runs - a.failed_runs
        }
    });
    rows.truncate(slice_end(limit, rows.len()));
    Ok(rows.into_iter().map(|(_, row)| row).collect())
}

/// What `searchGuidance` returns of a rule.
#[derive(Clone, Debug, PartialEq)]
pub struct GuidanceMatch {
    pub id: String,
    pub name: JsString,
    pub status: InstinctStatus,
    pub confidence: f64,
    pub trigger: JsString,
    pub action: JsString,
}

/// Find guidance by a substring of its name, trigger or action.
pub fn search_guidance(
    storage: &LearningStorage,
    query: &JsString,
    limit: Option<f64>,
) -> Result<Vec<GuidanceMatch>, LedgerError> {
    let needle = lower(&trimmed(query));
    if needle.is_empty() {
        return Ok(Vec::new());
    }
    let mut found: Vec<GuidanceMatch> = all_instincts(storage)?
        .into_iter()
        .filter(|i| {
            includes(&lower(&i.name), &needle)
                || includes(&lower(&i.trigger_pattern), &needle)
                || includes(&lower(&i.action), &needle)
        })
        .map(|i| GuidanceMatch {
            id: i.id.to_string(),
            name: i.name,
            status: i.status,
            confidence: i.confidence,
            trigger: i.trigger_pattern,
            action: i.action,
        })
        .collect();
    found.truncate(slice_end(limit.unwrap_or(20.0), found.len()));
    Ok(found)
}
