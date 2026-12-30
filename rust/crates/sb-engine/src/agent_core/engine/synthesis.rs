//! `engine/synthesis.ts`: the terminal state and the run's effects, projected into the fields of
//! the run result.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::multi::workspace_lease_manager::WorkspaceLease;
use sb_contracts::agents::supervisor::supervisor_types::{
    ArtifactKind, ReviewSeverity, ReviewSource, VerificationStatus, WorkerArtifactMetadata,
    WorkerReviewFinding, WorkerToolTrace, WorkerVerificationResult,
};
use sb_js::JsString;
use sb_providers::agents::providers::provider_manager::ProviderManager;
use sb_providers::agents::providers::selection::task_aware_provider::TaskAwareSeats;
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::RoutingProviders;
use sb_verify::agents::autonomy::completion_review::{
    CompletionReviewStageName, CompletionReviewStageStatus,
};
use sb_verify::agents::autonomy::verifier_pipeline::{
    VerifierCheckStatus, VerifierName, VerifierPipelineDecision, VerifierPipelineResult,
};

use crate::agent_core::engine::engine_deps::EngineRunContext;
use crate::agent_core::runner::orchestrator_port::{
    AgentRunResultProjection, ResultProjectionParams,
};

/// `EngineProviderManager`: what the engine asks of the provider manager.
pub trait EngineProviderManager: RoutingProviders {
    /// `getCatalogSnapshot?.(identityKey)`'s assignment version.
    fn get_catalog_snapshot(&self, _identity_key: &str) -> Result<Option<f64>, AppError> {
        Ok(None)
    }

    /// What a worker turn asks of the manager; a manager with none of it by default.
    fn task_aware_seats(&self) -> &dyn TaskAwareSeats {
        &NoSeats
    }
}

struct NoSeats;

impl TaskAwareSeats for NoSeats {}

impl EngineProviderManager for ProviderManager {
    fn task_aware_seats(&self) -> &dyn TaskAwareSeats {
        self
    }

    fn get_catalog_snapshot(&self, identity_key: &str) -> Result<Option<f64>, AppError> {
        Ok(Some(
            ProviderManager::get_catalog_snapshot(self, Some(identity_key))?.assignment_version,
        ))
    }
}

/// `SynthesisDeps`.
pub trait SynthesisDeps {
    fn provider_manager(&self) -> Rc<dyn EngineProviderManager>;
}

pub fn to_worker_verification_results(
    result: Option<&VerifierPipelineResult>,
) -> Vec<WorkerVerificationResult> {
    let Some(result) = result else {
        return Vec::new();
    };
    result
        .checks
        .iter()
        .map(|check| WorkerVerificationResult {
            name: check.name.as_str().to_owned(),
            status: match check.status {
                VerifierCheckStatus::Clean => VerificationStatus::Clean,
                VerifierCheckStatus::Issues => VerificationStatus::Issues,
                VerifierCheckStatus::NotApplicable => VerificationStatus::NotApplicable,
            },
            summary: check.summary.clone(),
        })
        .collect()
}

pub fn to_worker_review_findings(
    result: Option<&VerifierPipelineResult>,
) -> Vec<WorkerReviewFinding> {
    let Some(result) = result else {
        return Vec::new();
    };
    let mut findings = Vec::new();
    for check in &result.checks {
        if check.status == VerifierCheckStatus::Issues {
            findings.push(WorkerReviewFinding {
                source: if check.name == VerifierName::CompletionReview {
                    ReviewSource::CompletionReview
                } else {
                    ReviewSource::Integration
                },
                severity: if check.gate.as_ref().is_some_and(|gate| !gate.is_empty()) {
                    ReviewSeverity::Error
                } else {
                    ReviewSeverity::Warning
                },
                message: check.summary.clone(),
            });
        }
    }

    let review_decision = result.review_decision.as_ref();
    if let Some(reviews) = review_decision.and_then(|d| d.reviews.as_ref()) {
        for (value, source) in [
            (&reviews.code, ReviewSource::CodeReview),
            (&reviews.simplify, ReviewSource::Simplify),
            (&reviews.security, ReviewSource::SecurityReview),
        ] {
            if value.as_ref().is_some_and(|v| v == "issues") {
                findings.push(WorkerReviewFinding {
                    source,
                    severity: ReviewSeverity::Error,
                    message: JsString::from(format!(
                        "{} found issues during completion review.",
                        source.as_str()
                    )),
                });
            }
        }
    }

    for finding in review_decision
        .and_then(|d| d.findings.as_ref())
        .into_iter()
        .flatten()
    {
        findings.push(WorkerReviewFinding {
            source: ReviewSource::CompletionReview,
            severity: if result.decision == VerifierPipelineDecision::Approve {
                ReviewSeverity::Info
            } else {
                ReviewSeverity::Warning
            },
            message: finding.clone(),
        });
    }

    for stage_result in result.stage_results.iter().flatten() {
        let source = match stage_result.stage {
            CompletionReviewStageName::Code => ReviewSource::CodeReview,
            CompletionReviewStageName::Simplify => ReviewSource::Simplify,
            CompletionReviewStageName::Security => ReviewSource::SecurityReview,
        };
        for finding in stage_result.findings.iter().flatten() {
            findings.push(WorkerReviewFinding {
                source,
                severity: if stage_result.status == CompletionReviewStageStatus::Issues {
                    ReviewSeverity::Warning
                } else {
                    ReviewSeverity::Info
                },
                message: finding.clone(),
            });
        }
    }

    findings
}

pub fn build_worker_artifacts(
    workspace_lease: Option<&dyn WorkspaceLease>,
    workspace_lease_retained: Option<bool>,
    touched_files: &[String],
    final_summary: &JsString,
) -> Vec<WorkerArtifactMetadata> {
    let mut artifacts = Vec::new();
    if let Some(lease) = workspace_lease {
        artifacts.push(WorkerArtifactMetadata {
            kind: ArtifactKind::Workspace,
            summary: JsString::from(format!(
                "Worker executed in isolated workspace {}.",
                lease.id()
            )),
            path: (workspace_lease_retained != Some(false)).then(|| lease.path()),
        });
    }
    if !touched_files.is_empty() {
        artifacts.push(WorkerArtifactMetadata {
            kind: ArtifactKind::Patch,
            summary: JsString::from(format!("Touched {} file(s).", touched_files.len())),
            path: None,
        });
    }
    artifacts.push(WorkerArtifactMetadata {
        kind: ArtifactKind::Result,
        summary: final_summary.clone(),
        path: None,
    });
    artifacts
}

pub fn build_result_projection(
    deps: &dyn SynthesisDeps,
    params: &ResultProjectionParams,
    run_ctx: &EngineRunContext,
) -> Result<AgentRunResultProjection, AppError> {
    let manager = deps.provider_manager();
    let info = manager.get_active_info(&run_ctx.identity_key)?;
    let snapshot = manager.get_catalog_snapshot(&run_ctx.identity_key)?;
    let mut all_touched_files: Vec<String> = Vec::new();
    let verification = run_ctx.self_verification.borrow().get_state();
    let child_files: Vec<String> = run_ctx
        .worker_collector
        .iter()
        .flat_map(|collector| {
            collector
                .borrow()
                .child_worker_results
                .iter()
                .flat_map(|r| r.touched_files.clone())
                .collect::<Vec<_>>()
        })
        .collect();
    for file in params
        .touched_files
        .iter()
        .chain(&verification.touched_files)
        .chain(&child_files)
    {
        if !all_touched_files.contains(file) {
            all_touched_files.push(file.clone());
        }
    }
    let assignment = run_ctx.last_assignment.borrow().clone();
    let verifier_result = run_ctx
        .worker_collector
        .as_ref()
        .and_then(|c| c.borrow().verifier_result.clone());
    let lease = run_ctx.workspace_lease.as_deref();
    Ok(AgentRunResultProjection {
        provider: assignment
            .as_ref()
            .map(|a| a.provider_name.clone())
            .or_else(|| info.as_ref().and_then(|i| i.provider_name.clone()))
            .unwrap_or_else(|| "unknown".to_owned()),
        model: assignment
            .as_ref()
            .and_then(|a| a.model_id.clone())
            .or_else(|| info.as_ref().and_then(|i| i.model.clone())),
        // The catalog exposes only the assignment version.
        catalog_version: snapshot
            .map_or_else(|| "unknown".to_owned(), sb_js::number::number_to_string),
        assignment_version: snapshot.unwrap_or(0.0),
        workspace_id: lease.map(|l| l.id()),
        tool_trace: params
            .tool_trace
            .iter()
            .map(|t| WorkerToolTrace {
                tool_name: t.tool_name.clone(),
                tool_call_id: Some(t.tool_call_id.clone()),
                success: t.success,
                summary: t.result_text.clone().unwrap_or_default(),
                args: t.args.clone(),
                timestamp: 0.0,
                workspace_id: None,
            })
            .collect(),
        verification_results: to_worker_verification_results(verifier_result.as_ref()),
        review_findings: to_worker_review_findings(verifier_result.as_ref()),
        artifacts: build_worker_artifacts(
            lease,
            run_ctx.workspace_lease_retained,
            &all_touched_files,
            &params.r#final.summary,
        ),
        touched_files: all_touched_files,
    })
}
