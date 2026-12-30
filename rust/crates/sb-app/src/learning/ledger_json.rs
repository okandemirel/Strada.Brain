//! `JSON.stringify` of what the ledger returns: the members in the order the original builds
//! its objects, an absent one left out.

use sb_js::JsString;
use sb_js::json::Value;
use sb_learning::learning::ledger::{
    ExposureCoverage, GuidanceMatch, InstinctLedgerEntry, LiveArtifact, RetireGuidanceResult,
    SuspectGuidance,
};
use sb_learning::learning::storage::learning_storage::{InstinctCreditRecord, InstinctScope};

fn object<const N: usize>(members: [(&str, Value); N]) -> Value {
    Value::Object(
        members
            .into_iter()
            .filter(|(_, value)| *value != Value::Undefined)
            .collect(),
    )
}

fn optional<T>(value: Option<T>, of: impl FnOnce(T) -> Value) -> Value {
    value.map_or(Value::Undefined, of)
}

/// A member the original sets to `null` when the column is.
fn nullable(value: Option<&String>) -> Value {
    value.map_or(Value::Null, |v| v.as_str().into())
}

fn array<T>(items: &[T], of: impl Fn(&T) -> Value) -> Value {
    Value::Array(items.iter().map(of).collect())
}

fn text(value: &JsString) -> Value {
    value.clone().into()
}

pub fn suspects(rows: &[SuspectGuidance]) -> Value {
    array(rows, |r| {
        object([
            ("id", r.id.as_str().into()),
            ("name", text(&r.name)),
            ("status", r.status.as_str().into()),
            ("confidence", r.confidence.into()),
            ("failedRuns", r.failed_runs.into()),
            ("totalRuns", r.total_runs.into()),
            ("shownNotApplied", r.shown_not_applied.into()),
            ("negativeFeedback", r.negative_feedback.into()),
            ("lastFailureAt", optional(r.last_failure_at, Value::from)),
            (
                "msWrongAndStillInEffect",
                optional(r.ms_wrong_and_still_in_effect, Value::from),
            ),
            ("why", r.why.as_str().into()),
            ("score", r.score.into()),
        ])
    })
}

pub fn matches(rows: &[GuidanceMatch]) -> Value {
    array(rows, |r| {
        object([
            ("id", r.id.as_str().into()),
            ("name", text(&r.name)),
            ("status", r.status.as_str().into()),
            ("confidence", r.confidence.into()),
            ("trigger", text(&r.trigger)),
            ("action", text(&r.action)),
        ])
    })
}

pub fn coverage(c: &ExposureCoverage) -> Value {
    object([
        ("measured", c.measured.into()),
        ("shown", c.shown.into()),
        ("judged", c.judged.into()),
        ("unjudged", c.unjudged.into()),
        ("since", optional(c.since, Value::from)),
        ("until", c.until.into()),
        ("retentionDays", optional(c.retention_days, Value::from)),
        ("windowExceedsRetention", c.window_exceeds_retention.into()),
        (
            "perInstinct",
            array(&c.per_instinct, |r| {
                object([
                    ("instinctId", r.instinct_id.as_str().into()),
                    ("shown", r.shown.into()),
                    ("judged", r.judged.into()),
                    ("firstShownAt", r.first_shown_at.into()),
                    ("lastShownAt", r.last_shown_at.into()),
                    ("unjudged", r.unjudged.into()),
                ])
            }),
        ),
    ])
}

fn credit(r: &InstinctCreditRecord) -> Value {
    object([
        ("instinctId", r.instinct_id.as_str().into()),
        ("sessionId", r.session_id.as_str().into()),
        ("taskRunId", optional(r.task_run_id.as_deref(), Value::from)),
        ("success", r.success.into()),
        ("verdictScore", r.verdict_score.into()),
        ("source", r.source.as_str().into()),
        ("confidenceBefore", r.confidence_before.into()),
        ("confidenceAfter", r.confidence_after.into()),
        ("statusAt", r.status_at.as_str().into()),
        ("timestamp", r.timestamp.into()),
        ("exposedAt", optional(r.exposed_at, Value::from)),
        ("applied", r.applied.into()),
    ])
}

fn scope(s: &InstinctScope) -> Value {
    object([
        ("instinctId", s.instinct_id.as_str().into()),
        ("projectPath", s.project_path.as_str().into()),
        ("scopeType", nullable(s.scope_type.as_ref())),
        ("userId", nullable(s.user_id.as_ref())),
        ("createdAt", s.created_at.into()),
    ])
}

fn artifact(a: &LiveArtifact) -> Value {
    object([
        ("id", a.id.as_str().into()),
        ("name", text(&a.name)),
        ("state", a.state.as_str().into()),
    ])
}

pub fn entry(e: &InstinctLedgerEntry) -> Value {
    let (origin, evidence, effect) = (&e.origin, &e.evidence, &e.effect);
    let feedback = &evidence.feedback;
    object([
        ("id", e.id.as_str().into()),
        ("name", text(&e.name)),
        ("type", e.r#type.as_str().into()),
        ("status", e.status.as_str().into()),
        ("trigger", text(&e.trigger)),
        ("action", text(&e.action)),
        (
            "origin",
            object([
                ("createdAt", origin.created_at.into()),
                (
                    "originSessionId",
                    optional(origin.origin_session_id.as_deref(), Value::from),
                ),
                (
                    "sourceTrajectoryIds",
                    array(&origin.source_trajectory_ids, |id| id.as_str().into()),
                ),
                ("owner", optional(origin.owner.as_deref(), Value::from)),
                (
                    "scopeType",
                    optional(origin.scope_type.as_ref(), |s| s.as_str().into()),
                ),
                ("seeded", origin.seeded.into()),
                ("scopes", array(&origin.scopes, scope)),
            ]),
        ),
        (
            "evidence",
            object([
                ("for", evidence.r#for.into()),
                ("against", evidence.against.into()),
                ("shownNotApplied", evidence.shown_not_applied.into()),
                ("confidence", evidence.confidence.into()),
                ("bayesianAlpha", evidence.bayesian_alpha.into()),
                ("bayesianBeta", evidence.bayesian_beta.into()),
                (
                    "feedback",
                    object([
                        ("thumbsUp", feedback.thumbs_up.into()),
                        ("thumbsDown", feedback.thumbs_down.into()),
                        ("teaching", feedback.teaching.into()),
                        ("correction", feedback.correction.into()),
                    ]),
                ),
                (
                    "firstNegativeAt",
                    optional(evidence.first_negative_at, Value::from),
                ),
                (
                    "lastNegativeAt",
                    optional(evidence.last_negative_at, Value::from),
                ),
                (
                    "negativeEvidenceUndated",
                    evidence.negative_evidence_undated.into(),
                ),
                ("unmeasured", evidence.unmeasured.into()),
            ]),
        ),
        ("runs", array(&e.runs, credit)),
        ("shownNotApplied", array(&e.shown_not_applied, credit)),
        (
            "timeline",
            array(&e.timeline, |t| {
                object([
                    ("fromStatus", t.from_status.as_str().into()),
                    ("toStatus", t.to_status.as_str().into()),
                    ("reason", text(&t.reason)),
                    ("confidenceAtTransition", t.confidence_at_transition.into()),
                    ("at", t.at.into()),
                ])
            }),
        ),
        (
            "effect",
            object([
                ("inEffect", effect.in_effect.into()),
                ("why", text(&effect.why)),
                ("retiredAt", optional(effect.retired_at, Value::from)),
                (
                    "retiredReason",
                    optional(effect.retired_reason.as_ref(), text),
                ),
                ("liveArtifacts", array(&effect.live_artifacts, artifact)),
                (
                    "msFromFirstNegativeToRetirement",
                    optional(effect.ms_from_first_negative_to_retirement, Value::from),
                ),
                ("noEffectAt", optional(effect.no_effect_at, Value::from)),
                (
                    "noEffectPendingReason",
                    optional(effect.no_effect_pending_reason.as_ref(), text),
                ),
                (
                    "msFromFirstNegativeToNoEffect",
                    optional(effect.ms_from_first_negative_to_no_effect, Value::from),
                ),
                (
                    "msWrongAndStillInEffect",
                    optional(effect.ms_wrong_and_still_in_effect, Value::from),
                ),
                ("runsAfterRetirement", effect.runs_after_retirement.into()),
                (
                    "runsSettledAfterRetirementExposedBefore",
                    effect.runs_settled_after_retirement_exposed_before.into(),
                ),
                (
                    "runsAfterRetirementExposureUnknown",
                    effect.runs_after_retirement_exposure_unknown.into(),
                ),
            ]),
        ),
    ])
}

pub fn retired(r: &RetireGuidanceResult) -> Value {
    object([
        ("ok", r.ok.into()),
        ("detail", r.detail.as_str().into()),
        ("entry", optional(r.entry.as_ref(), entry)),
    ])
}
