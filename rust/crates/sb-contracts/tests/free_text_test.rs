//! Text cut from what a model, a tool or a provider said can end in half a surrogate pair. The
//! fields that carry such text hold it as it is.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::cell::RefCell;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::*;
use sb_contracts::agents::providers::provider_preferences::ProviderSelectionMode;
use sb_contracts::agents::providers::provider_types::ProviderActiveInfo;
use sb_contracts::agents::supervisor::supervisor_types::{WorkerRunResult, WorkerRunStatus};
use sb_contracts::common::fetch_with_retry::RateLimitDiagnostics;
use sb_contracts::daemon::real_tree_guardian::{
    PlayVerdict, RealTreeGuardianSnapshot, TreeVerdict,
};
use sb_contracts::learning::hooks::error_learning_hooks::*;
use sb_contracts::supervisor::supervisor_types::{NodeResult, NodeStatus};
use sb_contracts::tasks::orchestrator_contract::{ITaskManager, TaskLink, TaskSummary};
use sb_contracts::tasks::test_verdict::TaskTestVerdict;
use sb_contracts::utils::diff_generator::{DiffStats, FileDiff};
use sb_js::JsString;
use sb_js::json::Value;

/// "ok" and an emoji, cut after three units.
fn cut() -> JsString {
    let cut = JsString::from("ok😀").slice(0, Some(3));
    assert_eq!(cut.units(), [0x6f, 0x6b, 0xd83d]);
    cut
}

const TASK: TaskClassification = TaskClassification {
    r#type: TaskType::Analysis,
    complexity: TaskComplexity::Simple,
    criticality: TaskCriticality::Low,
};

#[test]
fn routing_and_consensus_records() {
    let reviewed = OriginalOutput {
        text: Some(cut()),
        tool_calls: None,
    };
    let verdict = ConsensusResult {
        agreed: false,
        strategy: ConsensusStrategy::Review,
        original_provider: "a".to_owned(),
        review_provider: None,
        reasoning: reviewed.text,
        usages: None,
        unanswered: None,
    };
    let outcome = PhaseOutcome {
        provider: "a".to_owned(),
        model: None,
        model_unconfirmed: None,
        role: ExecutionRole::Reviewer,
        phase: ExecutionPhase::ConsensusReview,
        source: ExecutionTraceSource::ConsensusReview,
        status: PhaseOutcomeStatus::Continued,
        reason: verdict.reasoning.unwrap(),
        task: TASK,
        timestamp: 1.0,
        identity_key: None,
        chat_id: None,
        task_run_id: None,
        telemetry: None,
        awaits_owner: None,
    };
    let score = PhaseScore {
        provider: outcome.provider,
        role: outcome.role,
        phase: outcome.phase,
        sample_size: 1.0,
        score: 0.5,
        approved_count: 0.0,
        continued_count: 1.0,
        replanned_count: 0.0,
        blocked_count: 0.0,
        failed_count: 0.0,
        verifier_sample_size: 0.0,
        verifier_clean_rate: 0.0,
        verdict_sample_size: 0.0,
        verdict_score: 0.0,
        rollback_rate: 0.0,
        avg_retry_count: 0.0,
        avg_token_cost: 0.0,
        repeated_failure_count: 0.0,
        repeated_world_context_count: 0.0,
        latest_timestamp: outcome.timestamp,
        latest_reason: outcome.reason,
        identity_key: None,
    };
    assert_eq!(score.latest_reason, cut());
}

#[test]
fn a_stopped_worker_and_its_node() {
    let worker = WorkerRunResult {
        status: WorkerRunStatus::Blocked,
        final_summary: JsString::new(),
        visible_response: JsString::new(),
        provider: "a".to_owned(),
        model: None,
        catalog_version: "v".to_owned(),
        assignment_version: 1.0,
        workspace_id: None,
        touched_files: Vec::new(),
        tool_trace: Vec::new(),
        verification_results: Vec::new(),
        review_findings: Vec::new(),
        artifacts: Vec::new(),
        reason: Some(cut()),
    };
    let node = NodeResult {
        node_id: "n".to_owned(),
        status: NodeStatus::Failed,
        output: worker.reason.clone().unwrap(),
        blocked_reason: worker.reason,
        artifacts: Vec::new(),
        tool_results: Vec::new(),
        provider: "a".to_owned(),
        model: "m".to_owned(),
        cost: 0.0,
        duration: 0.0,
        terminal_key: None,
        infrastructure_fault: None,
    };
    assert_eq!(node.blocked_reason, Some(node.output));
}

#[test]
fn verdicts_and_provider_answers() {
    let verdict = TaskTestVerdict {
        detail: cut(),
        asset_sourcing_blind: Some(cut()),
        ..Default::default()
    };
    assert_eq!(verdict.asset_sourcing_blind, Some(cut()));
    let snapshot = RealTreeGuardianSnapshot {
        project_root: "/p".to_owned(),
        last_verdict: TreeVerdict::Red,
        last_checked_at: 0.0,
        last_error_count: None,
        last_detail: verdict.detail.clone(),
        fix_task_id: None,
        fix_task_started_at: 0.0,
        fix_attempts: 0.0,
        max_fix_attempts: 0.0,
        best_error_count: None,
        attempts_without_progress: 0.0,
        escalated: false,
        blind_streak: 0.0,
        next_verify_at: 0.0,
        last_play_verdict: PlayVerdict::Failed,
        last_play_detail: verdict.detail,
        last_played_at: 0.0,
        play_fix_attempts: 0.0,
    };
    assert_eq!(snapshot.last_detail, cut());
    assert_eq!(snapshot.last_play_detail, cut());

    let limited = RateLimitDiagnostics {
        headers: Vec::new(),
        body: cut(),
    };
    let info = ProviderActiveInfo {
        provider_name: "a".to_owned(),
        model: "m".to_owned(),
        is_default: true,
        selection_mode: ProviderSelectionMode::StradaHardPin,
        execution_policy_note: String::new(),
        health_status: None,
        health_error: Some(limited.body),
    };
    assert_eq!(info.health_error, Some(cut()));
}

#[test]
fn a_tool_error_and_its_resolution() {
    let resolution = ResolutionContext {
        error_context: ErrorContext {
            tool_name: "t".to_owned(),
            error_output: cut(),
            analysis: ErrorAnalysis {
                has_errors: true,
                error_count: 1.0,
                summary: cut(),
                recovery_injection: cut(),
                learned_solutions: Some(cut()),
            },
            session_id: "s".to_owned(),
            task_run_id: None,
            user_id: None,
            timestamp: 0.0,
            file_path: None,
            metadata: None,
        },
        action: cut(),
        success: true,
        resolution_tool: None,
        resolution_time_ms: None,
        attempts: None,
        applied_instinct_ids: None,
        task_run_id: None,
        correlation_id: None,
        derivation: None,
    };
    let error = &resolution.error_context;
    assert_eq!(resolution.action, error.error_output);
    assert_eq!(error.analysis.summary, error.analysis.recovery_injection);
    assert_eq!(error.analysis.learned_solutions, Some(cut()));
}

#[test]
fn a_diff_of_written_content() {
    let diff = FileDiff {
        old_path: "a".to_owned(),
        new_path: "a".to_owned(),
        diff: cut(),
        stats: DiffStats::default(),
        is_new: false,
        is_deleted: false,
        is_rename: false,
    };
    assert_eq!(diff.diff, cut());
}

/// Keeps what it is told, as a task row does.
#[derive(Default)]
struct Manager(RefCell<Vec<JsString>>);

impl Manager {
    fn keep(&self, text: &JsString) -> Result<(), AppError> {
        self.0.borrow_mut().push(text.clone());
        Ok(())
    }
}

impl ITaskManager for Manager {
    fn update_status(&self, _: &str, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn complete(&self, _: &str, result: &JsString) -> Result<(), AppError> {
        self.keep(result)
    }
    fn fail(&self, _: &str, error: &JsString) -> Result<(), AppError> {
        self.keep(error)
    }
    fn block(&self, _: &str, reason: &JsString) -> Result<(), AppError> {
        self.keep(reason)
    }
    fn append_task_notice(&self, _: &str, notice: &JsString) -> Result<(), AppError> {
        self.keep(notice)
    }
    fn attach_goal_root(&self, _: &str, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn retry_goal_root(&self, _: &str, _: Option<&str>) -> Result<Value, AppError> {
        Ok(Value::Null)
    }
    fn retry_task(&self, _: &str) -> Result<Value, AppError> {
        Ok(Value::Null)
    }
    fn list_stuck_executing(&self, _: f64) -> Result<Vec<Value>, AppError> {
        Ok(Vec::new())
    }
    fn list_tasks(&self, chat_id: &str, _: f64) -> Result<Vec<TaskSummary>, AppError> {
        let row = |prompt: &JsString| TaskSummary {
            id: "task_1".to_owned(),
            status: "completed".to_owned(),
            chat_id: chat_id.to_owned(),
            prompt: prompt.clone(),
        };
        Ok(self.0.borrow().iter().map(row).collect())
    }
    fn replan_goal_root(
        &self,
        _: &str,
        failure_reasons: Option<&[JsString]>,
    ) -> Result<Value, AppError> {
        for reason in failure_reasons.unwrap_or_default() {
            self.keep(reason)?;
        }
        Ok(Value::Null)
    }
    fn get_status(&self, _: &str) -> Result<Option<TaskLink>, AppError> {
        Ok(None)
    }
    fn has_active_foreground_tasks(&self, _: Option<&[String]>) -> Result<bool, AppError> {
        Ok(false)
    }
}

#[test]
fn a_task_settles_with_the_text_it_was_given() {
    let manager = Manager::default();
    manager.complete("task_1", &cut()).unwrap();
    manager.fail("task_1", &cut()).unwrap();
    manager.block("task_1", &cut()).unwrap();
    manager.append_task_notice("task_1", &cut()).unwrap();
    manager.replan_goal_root("g", Some(&[cut()])).unwrap();
    let rows = manager.list_tasks("c", 10.0).unwrap();
    assert_eq!(rows.len(), 5);
    assert!(rows.iter().all(|row| row.prompt == cut()));
}
