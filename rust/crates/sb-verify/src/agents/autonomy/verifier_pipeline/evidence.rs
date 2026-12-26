//! What a verdict reads and answers.

use std::ops::Deref;

use sb_contracts::agent_core::routing::routing_types::{
    TaskClassification, TaskComplexity, TaskCriticality,
};
use sb_contracts::agents::agent_state::AgentState;
use sb_js::{JsError, JsString};

use super::draft_language::is_terminal_failure_report;
use crate::agents::autonomy::completion::claims::{summary_signature, verification_step_verdict};
use crate::agents::autonomy::completion::evidence::last;
use crate::agents::autonomy::completion_review::{
    CompletionEvidenceParams, CompletionReviewDecision, CompletionReviewEvidence,
    CompletionReviewStageResult, ReviewLogEntry, collect_completion_review_evidence,
    is_mutation_tool_name,
};
use crate::agents::autonomy::review_text::js;
use crate::agents::autonomy::self_verification::{OutputVerdict, VerificationState};
use crate::agents::autonomy::verifier_pipeline_unverifiable::{
    ToolsRoot, UnverifiableDecision, VerificationToolingRecord,
};

/// A task's classification, its type as text: the classifier's own vocabulary carries
/// `implementation` beside the routing union's names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewTask {
    pub r#type: String,
    pub complexity: TaskComplexity,
    pub criticality: TaskCriticality,
}

impl From<TaskClassification> for ReviewTask {
    fn from(task: TaskClassification) -> Self {
        Self {
            r#type: task.r#type.as_str().to_owned(),
            complexity: task.complexity,
            criticality: task.criticality,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerifierName {
    Build,
    TargetedRepro,
    Conformance,
    Logs,
    CompletionReview,
    UnityConsole,
    SameErrorRepeat,
    UnverifiableFailure,
    UnverifiedFailure,
}

impl VerifierName {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Build => "build",
            Self::TargetedRepro => "targeted-repro",
            Self::Conformance => "conformance",
            Self::Logs => "logs",
            Self::CompletionReview => "completion-review",
            Self::UnityConsole => "unity-console",
            Self::SameErrorRepeat => "same-error-repeat",
            Self::UnverifiableFailure => "unverifiable-failure",
            Self::UnverifiedFailure => "unverified-failure",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerifierCheckStatus {
    Clean,
    Issues,
    NotApplicable,
}

impl VerifierCheckStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::Issues => "issues",
            Self::NotApplicable => "not_applicable",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerifierPipelineDecision {
    Approve,
    Continue,
    Replan,
}

impl VerifierPipelineDecision {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Continue => "continue",
            Self::Replan => "replan",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct VerifierCheck {
    pub name: VerifierName,
    /// A gating check that has asked its fill: the pipeline replans instead of asking again.
    pub escalate: Option<bool>,
    pub status: VerifierCheckStatus,
    pub summary: JsString,
    pub gate: Option<JsString>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VerifierPipelineEvidence {
    pub review: CompletionReviewEvidence,
    pub task: ReviewTask,
    pub has_terminal_failure_report: bool,
    pub conformance_required: bool,
    pub consecutive_same_errors: usize,
    pub repeated_error_signature: Option<JsString>,
    /// What the run's tool registry said about verification: `Some(None)` when it could not be
    /// measured, `None` when no failure was open.
    pub verification_tooling: Option<Option<VerificationToolingRecord>>,
    /// Every input of the unverifiable-failure exit and what it decided; set when a failure is
    /// open.
    pub unverifiable_decision: Option<UnverifiableDecision>,
}

impl Deref for VerifierPipelineEvidence {
    type Target = CompletionReviewEvidence;

    fn deref(&self) -> &CompletionReviewEvidence {
        &self.review
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct VerifierPipelinePlan {
    pub evidence: VerifierPipelineEvidence,
    pub checks: Vec<VerifierCheck>,
    pub review_required: bool,
    pub initial_decision: VerifierPipelineDecision,
    pub gate: Option<JsString>,
    pub summary: String,
    pub build_tools_available: Option<bool>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VerifierPipelineResult {
    pub decision: VerifierPipelineDecision,
    pub gate: Option<JsString>,
    pub summary: JsString,
    pub checks: Vec<VerifierCheck>,
    pub evidence: VerifierPipelineEvidence,
    pub review_decision: Option<CompletionReviewDecision>,
    pub stage_results: Option<Vec<CompletionReviewStageResult>>,
}

pub struct VerifierPipelineParams<'a> {
    pub prompt: &'a JsString,
    pub draft: &'a JsString,
    pub state: &'a AgentState,
    pub task: &'a ReviewTask,
    pub verification_state: &'a VerificationState,
    pub build_verification_gate: Option<&'a JsString>,
    pub conformance_gate: Option<&'a JsString>,
    pub log_entries: &'a [ReviewLogEntry],
    pub chat_id: &'a str,
    pub task_started_at_ms: f64,
    pub build_tools_available: Option<bool>,
    /// The tools this run was offered: the record "nothing here can verify" is read from.
    pub available_tool_names: Option<&'a [String]>,
    /// The orchestrator's project root: the tree read when `tools_root` is not passed.
    pub project_path: Option<&'a str>,
    /// Where the run's tools write: the tree the exit reads and measures paths in.
    pub tools_root: Option<&'a ToolsRoot>,
}

/// The evidence of one verdict, before the unverifiable-failure exit is read.
/// `project_path` is the root a failed write is measured in.
pub fn collect_verifier_pipeline_evidence(
    params: &VerifierPipelineParams<'_>,
    project_path: Option<&str>,
) -> Result<VerifierPipelineEvidence, JsError> {
    // The same error, counted since the last repair: a successful change or verification ends
    // the streak; a successful read repaired nothing, nor did a check without a passing verdict.
    let mut since_repair = Vec::new();
    for step in params.state.step_results.iter().rev() {
        if step.success
            && (is_mutation_tool_name(&step.tool_name)
                || verification_step_verdict(step)? == Some(OutputVerdict::Passed))
        {
            break;
        }
        if !step.success {
            since_repair.push(step);
        }
    }
    since_repair.reverse();
    let recent = last(&since_repair, 5);

    let mut consecutive_same_errors = 0;
    let mut repeated_error_signature = None;
    if recent.len() >= 2 {
        let signatures: Vec<JsString> = recent
            .iter()
            .map(|s| js!(s.tool_name, ":", summary_signature(&s.summary)))
            .collect();
        if let Some((latest, earlier)) = signatures.split_last() {
            consecutive_same_errors = 1 + earlier.iter().rev().take_while(|s| *s == latest).count();
            if consecutive_same_errors >= 2 {
                repeated_error_signature = Some(latest.clone());
            }
        }
    }

    let review = collect_completion_review_evidence(&CompletionEvidenceParams {
        state: params.state,
        verification_state: params.verification_state,
        log_entries: params.log_entries,
        chat_id: params.chat_id,
        task_started_at_ms: params.task_started_at_ms,
        project_path,
    })?;
    Ok(VerifierPipelineEvidence {
        review,
        task: params.task.clone(),
        has_terminal_failure_report: is_terminal_failure_report(Some(params.draft), false)?,
        conformance_required: params.conformance_gate.is_some_and(|g| !g.is_empty()),
        consecutive_same_errors,
        repeated_error_signature,
        verification_tooling: None,
        unverifiable_decision: None,
    })
}
