//! What a completion review reads and answers.

use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::LogEntry;

use super::super::completion_review_answers::FailureAnswer;
use super::super::self_verification::VerificationState;

/// A log line as the review reads it: a line may lack its millisecond stamp, and its level is
/// read as text.
#[derive(Clone, Debug, PartialEq)]
pub struct ReviewLogEntry {
    pub timestamp: String,
    pub timestamp_ms: Option<f64>,
    pub level: String,
    pub message: JsString,
    pub meta: Option<Object>,
}

impl From<&LogEntry> for ReviewLogEntry {
    fn from(entry: &LogEntry) -> Self {
        Self {
            timestamp: entry.timestamp.clone(),
            timestamp_ms: Some(entry.timestamp_ms),
            level: entry.level.name().to_owned(),
            message: entry.message.clone(),
            meta: entry.meta.clone(),
        }
    }
}

impl ReviewLogEntry {
    /// `entry.meta?.[key]`, where it is a string.
    pub(crate) fn meta_text(&self, key: &str) -> Option<&JsString> {
        match self.meta.as_ref()?.get(key)? {
            Value::String(text) => Some(text),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CompletionReviewEvidence {
    pub touched_files: Vec<String>,
    pub recent_failures: Vec<JsString>,
    /// Every open failure was answered by a later success: what is missing is a verification,
    /// not a repair. False when nothing failed.
    pub recent_failures_retried_ok: bool,
    /// Each open failure and the success that answered it, oldest first, when all of them were
    /// answered.
    pub recent_failure_answers: Option<Vec<FailureAnswer>>,
    pub recent_log_issues: Vec<ReviewLogEntry>,
    pub recent_steps: Vec<JsString>,
    pub total_step_count: usize,
    pub inspection_step_count: usize,
    pub verification_step_count: usize,
    pub mutation_step_count: usize,
    pub verification_state: VerificationState,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompletionReviews {
    pub security: Option<JsString>,
    pub code: Option<JsString>,
    pub simplify: Option<JsString>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompletionReviewDecision {
    /// `approve`, `continue`, `replan` or `fail`.
    pub decision: Option<String>,
    pub summary: Option<JsString>,
    pub findings: Option<Vec<JsString>>,
    pub required_actions: Option<Vec<JsString>>,
    /// `verified`, `partial` or `unverified`.
    pub closure_status: Option<String>,
    pub open_investigations: Option<Vec<JsString>>,
    pub reviews: Option<CompletionReviews>,
    pub log_status: Option<JsString>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionReviewStageName {
    Code,
    Simplify,
    Security,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionReviewStageStatus {
    Clean,
    Issues,
    NotApplicable,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CompletionReviewStageResult {
    pub stage: CompletionReviewStageName,
    pub status: CompletionReviewStageStatus,
    pub summary: Option<JsString>,
    pub findings: Option<Vec<JsString>>,
    pub required_actions: Option<Vec<JsString>>,
    pub open_investigations: Option<Vec<JsString>>,
}
