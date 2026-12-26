//! The snapshot as `JSON.stringify` sees it: the portal reads this document.

use sb_js::json::{Object, Value};

use super::snapshot::{
    CampaignStatusSnapshot, ClaimSummary, MilestoneStatusSnapshot, ScopeGateWiring,
    TaskStatusSnapshot,
};
use crate::campaign::campaign_storage::repo::{independent_review_value, plan_coverage_value};
use crate::campaign::scope_report::RowCounts;

fn object<const N: usize>(properties: [(&str, Value); N]) -> Object {
    let mut object = Object::new();
    for (key, value) in properties {
        // An `undefined` property is one `JSON.stringify` leaves out.
        if !matches!(value, Value::Undefined) {
            object.insert(key, value);
        }
    }
    object
}

fn optional<T: Into<Value>>(value: Option<T>) -> Value {
    value.map_or(Value::Undefined, Into::into)
}

fn count(n: usize) -> Value {
    #[allow(clippy::cast_precision_loss)] // counts of lines and rows
    Value::Number(n as f64)
}

fn list<T: Clone + Into<Value>>(items: &[T]) -> Value {
    Value::Array(items.iter().cloned().map(Into::into).collect())
}

fn row_counts(c: &RowCounts) -> Object {
    object([
        ("total", count(c.total)),
        ("passing", count(c.passing)),
        ("failing", count(c.failing)),
        ("checkFault", count(c.check_fault)),
        ("unmeasured", count(c.unmeasured)),
        ("open", count(c.open)),
        ("waived", count(c.waived)),
        ("excluded", count(c.excluded)),
        ("disclosed", count(c.disclosed)),
    ])
}

fn claims(c: &ClaimSummary) -> Value {
    Value::Object(object([
        ("met", count(c.met)),
        ("notMet", count(c.not_met)),
        ("unmeasured", count(c.unmeasured)),
        ("firstNotMet", optional(c.first_not_met.clone())),
    ]))
}

impl MilestoneStatusSnapshot {
    pub fn to_value(&self) -> Value {
        let parked = self.parked.as_ref().map(|p| {
            Value::Object(object([
                ("reasons", list(&p.reasons)),
                ("queued", count(p.queued)),
            ]))
        });
        Value::Object(object([
            ("id", self.id.as_str().into()),
            ("title", self.title.clone().into()),
            ("status", self.status.as_str().into()),
            ("attempts", self.attempts.into()),
            ("maxAttempts", self.max_attempts.into()),
            ("taskId", optional(self.task_id.as_deref())),
            ("startedAtMs", optional(self.started_at_ms)),
            ("timeBoxEscalations", self.time_box_escalations.into()),
            (
                "compileVerdict",
                optional(self.compile_verdict_document.clone()),
            ),
            (
                "placeholderArtAtStart",
                optional(self.placeholder_art_document.clone()),
            ),
            ("structureRefused", self.structure_refused.into()),
            (
                "lastStructureFinding",
                optional(self.last_structure_finding.clone()),
            ),
            ("resultExcerpt", optional(self.result_excerpt.clone())),
            ("visualAcceptance", self.visual_acceptance.clone().into()),
            ("playthrough", optional(self.playthrough.clone())),
            ("build", optional(self.build.clone())),
            (
                "gddClaims",
                self.gdd_claims.as_ref().map_or(Value::Undefined, claims),
            ),
            (
                "proofsMissing",
                self.proofs_missing
                    .as_ref()
                    .map_or(Value::Undefined, |p| list(p)),
            ),
            ("coverageClosed", optional(self.coverage_closed)),
            (
                "rows",
                self.rows
                    .as_ref()
                    .map_or(Value::Undefined, |r| Value::Object(row_counts(r))),
            ),
            ("parked", optional(parked)),
            ("scopeVerdict", optional(self.scope_verdict.clone())),
            (
                "judgementBasis",
                optional(self.judgement_basis.map(|b| b.as_str())),
            ),
        ]))
    }
}

impl TaskStatusSnapshot {
    pub fn to_value(&self) -> Value {
        Value::Object(object([
            ("id", self.id.as_str().into()),
            ("title", self.title.clone().into()),
            ("status", self.status.as_str().into()),
            ("createdAt", self.created_at.into()),
            ("updatedAt", self.updated_at.into()),
            ("lastProgress", optional(self.last_progress.clone())),
            ("lastProgressAt", optional(self.last_progress_at)),
        ]))
    }
}

fn scope_gate(g: &ScopeGateWiring) -> Value {
    Value::Object(object([
        ("mode", g.mode.as_str().into()),
        (
            "writer",
            g.writer.as_deref().map_or(Value::Null, Into::into),
        ),
        ("runner", g.runner.into()),
    ]))
}

impl CampaignStatusSnapshot {
    pub fn to_value(&self) -> Value {
        let requirements = self.requirements.as_ref().map(|r| {
            let mut out = row_counts(&r.rows);
            out.insert("queued", count(r.queued));
            Value::Object(out)
        });
        let milestones = self
            .milestones
            .iter()
            .map(MilestoneStatusSnapshot::to_value)
            .collect();
        let tasks = self
            .active_tasks
            .iter()
            .map(TaskStatusSnapshot::to_value)
            .collect();
        Value::Object(object([
            ("id", self.id.as_str().into()),
            ("chatId", self.chat_id.as_str().into()),
            ("channelType", self.channel_type.as_str().into()),
            ("state", self.state.as_str().into()),
            ("projectRoot", self.project_root.as_str().into()),
            ("gddPath", optional(self.gdd_path.as_deref())),
            ("createdAt", self.created_at.into()),
            ("updatedAt", self.updated_at.into()),
            ("currentMilestone", self.current_milestone.into()),
            ("milestones", Value::Array(milestones)),
            ("milestoneTimeBoxMs", self.milestone_time_box_ms.into()),
            ("deliveryReported", self.delivery_reported.into()),
            ("autoReviveAt", optional(self.auto_revive_at)),
            ("lastError", optional(self.last_error.clone())),
            ("revivable", self.revivable.into()),
            (
                "currentTask",
                optional(self.current_task.as_ref().map(TaskStatusSnapshot::to_value)),
            ),
            ("activeTasks", Value::Array(tasks)),
            (
                "independentReview",
                optional(
                    self.independent_review
                        .as_ref()
                        .map(independent_review_value),
                ),
            ),
            (
                "planCoverage",
                optional(self.plan_coverage.as_ref().map(plan_coverage_value)),
            ),
            (
                "scopeGate",
                optional(self.scope_gate.as_ref().map(scope_gate)),
            ),
            ("requirements", optional(requirements)),
            (
                "requirementsUnreadable",
                optional(self.requirements_unreadable),
            ),
        ]))
    }
}
