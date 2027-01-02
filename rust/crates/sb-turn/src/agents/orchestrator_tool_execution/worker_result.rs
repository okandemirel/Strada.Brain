//! `tr.metadata?.["workerResult"] as WorkerRunResult`: the delegated worker's result as the
//! tool's metadata carries it. TypeScript casts; here the fields are read, and a missing or
//! foreign one reads as empty.

use sb_contracts::agents::supervisor::supervisor_types::{
    ArtifactKind, ReviewSeverity, ReviewSource, VerificationStatus, WorkerArtifactMetadata,
    WorkerReviewFinding, WorkerRunResult, WorkerRunStatus, WorkerToolTrace,
    WorkerVerificationResult,
};
use sb_js::JsString;
use sb_js::json::Value;

fn text(value: &Value, key: &str) -> JsString {
    value
        .get(key)
        .and_then(Value::as_str)
        .cloned()
        .unwrap_or_default()
}

fn maybe_text(value: &Value, key: &str) -> Option<JsString> {
    value.get(key).and_then(Value::as_str).cloned()
}

fn word(value: &Value, key: &str) -> String {
    text(value, key).to_string_lossy()
}

fn maybe_word(value: &Value, key: &str) -> Option<String> {
    maybe_text(value, key).map(|v| v.to_string_lossy())
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value.get(key).and_then(Value::as_array).unwrap_or_default()
}

fn number(value: &Value, key: &str) -> f64 {
    value
        .get(key)
        .and_then(Value::as_number)
        .unwrap_or_default()
}

/// `None` where the metadata holds no object.
pub fn worker_result_from_value(value: &Value) -> Option<WorkerRunResult> {
    value.as_object()?;
    Some(WorkerRunResult {
        // Only `completed` counts as done; any other text reads as failed.
        status: WorkerRunStatus::parse(&word(value, "status")).unwrap_or(WorkerRunStatus::Failed),
        final_summary: text(value, "finalSummary"),
        visible_response: text(value, "visibleResponse"),
        provider: word(value, "provider"),
        model: maybe_word(value, "model"),
        catalog_version: word(value, "catalogVersion"),
        assignment_version: number(value, "assignmentVersion"),
        workspace_id: maybe_word(value, "workspaceId"),
        touched_files: list(value, "touchedFiles")
            .iter()
            .filter_map(Value::as_str)
            .map(JsString::to_string_lossy)
            .collect(),
        tool_trace: list(value, "toolTrace")
            .iter()
            .map(|entry| WorkerToolTrace {
                tool_name: word(entry, "toolName"),
                tool_call_id: entry.get("toolCallId").cloned(),
                success: entry.get("success").and_then(Value::as_bool) == Some(true),
                summary: text(entry, "summary"),
                timestamp: number(entry, "timestamp"),
                workspace_id: maybe_word(entry, "workspaceId"),
                args: maybe_text(entry, "args"),
            })
            .collect(),
        verification_results: list(value, "verificationResults")
            .iter()
            .map(|entry| WorkerVerificationResult {
                name: word(entry, "name"),
                status: VerificationStatus::parse(&word(entry, "status"))
                    .unwrap_or(VerificationStatus::NotApplicable),
                summary: text(entry, "summary"),
            })
            .collect(),
        review_findings: list(value, "reviewFindings")
            .iter()
            .map(|entry| WorkerReviewFinding {
                source: ReviewSource::parse(&word(entry, "source"))
                    .unwrap_or(ReviewSource::CodeReview),
                severity: ReviewSeverity::parse(&word(entry, "severity"))
                    .unwrap_or(ReviewSeverity::Info),
                message: text(entry, "message"),
            })
            .collect(),
        artifacts: list(value, "artifacts")
            .iter()
            .map(|entry| WorkerArtifactMetadata {
                kind: ArtifactKind::parse(&word(entry, "kind")).unwrap_or(ArtifactKind::Result),
                summary: text(entry, "summary"),
                path: maybe_word(entry, "path"),
            })
            .collect(),
        reason: maybe_text(value, "reason"),
    })
}
