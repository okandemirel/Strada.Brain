//! `agents/orchestrator-autonomy-tracker.ts`: the autonomy bundle each run builds for itself.

use std::rc::Rc;

use sb_codeintel::agents::dotnet_project_presence::has_dotnet_project_file;
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::AppError;
use sb_contracts::traits::ErrorLessons;
use sb_js::JsString;
use sb_log::{Meta, get_logger_safe};
use sb_verify::agents::autonomy::control_loop_tracker::{
    ControlLoopConfig, ControlLoopTracker, ToolMetadata,
};
use sb_verify::agents::autonomy::error_recovery::{
    ErrorRecoveryConfig, ErrorRecoveryEngine, ResolveTaskRunId,
};
use sb_verify::agents::autonomy::execution_journal::{ExecutionJournal, ExecutionJournalSnapshot};
use sb_verify::agents::autonomy::run_design_doc::RunDesignDoc;
use sb_verify::agents::autonomy::self_verification::SelfVerification;
use sb_verify::agents::autonomy::strada_conformance::{
    ConformanceGuardOptions, StradaConformanceGuard,
};
use sb_verify::agents::autonomy::task_planner::{TaskPlanner, TaskPlannerOptions};

pub struct AutonomyBundle {
    pub error_recovery: ErrorRecoveryEngine,
    pub task_planner: TaskPlanner,
    pub self_verification: SelfVerification,
    pub execution_journal: ExecutionJournal,
    pub control_loop_tracker: Option<ControlLoopTracker>,
    pub strada_conformance: StradaConformanceGuard,
}

/// The engine the run uses is the engine that learns.
#[derive(Clone)]
pub struct ErrorLearning {
    pub hooks: Rc<dyn ErrorLessons>,
    pub session_id: Option<String>,
    pub resolve_task_run_id: Option<ResolveTaskRunId>,
    pub user_id: Option<String>,
}

#[derive(Default)]
pub struct CreateAutonomyBundleParams {
    pub error_learning: Option<ErrorLearning>,
    pub prompt: JsString,
    pub iteration_budget: f64,
    pub strada_deps: Option<StradaDepsStatus>,
    /// Lets the conformance guard inspect a written module directory.
    pub project_path: Option<String>,
    pub design_doc: Option<RunDesignDoc>,
    pub project_world_summary: Option<JsString>,
    pub project_world_fingerprint: Option<JsString>,
    pub include_control_loop_tracker: bool,
    pub previous_journal_snapshot: Option<ExecutionJournalSnapshot>,
    pub conformance_enabled: Option<bool>,
    pub conformance_framework_paths_only: Option<bool>,
    pub loop_fingerprint_threshold: Option<f64>,
    pub loop_fingerprint_window: Option<f64>,
    pub loop_density_threshold: Option<f64>,
    pub loop_density_window: Option<f64>,
    pub loop_max_recovery_episodes: Option<f64>,
    pub loop_stale_analysis_threshold: Option<f64>,
    pub loop_hard_cap_replan: Option<f64>,
    pub loop_hard_cap_block: Option<f64>,
    pub tool_metadata: Option<ToolMetadata>,
}

/// Whether the conformance guard applies to this run: the configured switch, and never for a
/// real-tree repair (`workspacePolicy` "none").
pub fn conformance_applies_to(
    workspace_policy: Option<&str>,
    configured_enabled: Option<bool>,
) -> bool {
    configured_enabled != Some(false) && workspace_policy != Some("none")
}

pub fn create_autonomy_bundle(
    params: CreateAutonomyBundleParams,
) -> Result<AutonomyBundle, AppError> {
    let error_recovery = ErrorRecoveryEngine::new();
    if let Some(learning) = &params.error_learning {
        error_recovery.enable_learning(
            Rc::clone(&learning.hooks),
            Some(ErrorRecoveryConfig {
                enable_learning: Some(true),
                session_id: learning.session_id.clone(),
                resolve_task_run_id: learning.resolve_task_run_id.clone(),
                user_id: learning.user_id.clone(),
            }),
        )?;
    }
    // dotnet_build only when there is something for it to build.
    let build_tool_name = params
        .project_path
        .as_deref()
        .filter(|p| !p.is_empty() && has_dotnet_project_file(p))
        .map(|_| "dotnet_build".to_owned());
    let task_planner = TaskPlanner::new(TaskPlannerOptions {
        iteration_budget: Some(params.iteration_budget),
        build_tool_name,
    });
    let self_verification = SelfVerification::new();
    let mut execution_journal = ExecutionJournal::new(&params.prompt);
    if let Some(snapshot) = &params.previous_journal_snapshot {
        execution_journal.seed_from_snapshot(snapshot);
    }
    let control_loop_tracker = params.include_control_loop_tracker.then(|| {
        ControlLoopTracker::new(ControlLoopConfig {
            now: None,
            same_fingerprint_threshold: params.loop_fingerprint_threshold,
            same_fingerprint_window: params.loop_fingerprint_window,
            gate_density_threshold: params.loop_density_threshold,
            gate_density_window: params.loop_density_window,
            max_recovery_episodes: params.loop_max_recovery_episodes,
            stale_analysis_threshold: params.loop_stale_analysis_threshold,
            hard_cap_replan: params.loop_hard_cap_replan,
            hard_cap_block: params.loop_hard_cap_block,
            tool_metadata: params.tool_metadata,
        })
    });
    if let (Some(summary), Some(fingerprint)) = (
        params
            .project_world_summary
            .as_ref()
            .filter(|s| !s.is_empty()),
        params
            .project_world_fingerprint
            .as_ref()
            .filter(|s| !s.is_empty()),
    ) {
        execution_journal.attach_project_world_context(summary, fingerprint);
    }
    let project_path = params.project_path.clone();
    let strada_conformance = StradaConformanceGuard::new(
        params.strada_deps,
        ConformanceGuardOptions {
            enabled: params.conformance_enabled,
            framework_paths_only: params.conformance_framework_paths_only,
            project_path: params.project_path,
            design_doc: params.design_doc,
            ..ConformanceGuardOptions::default()
        },
    );
    strada_conformance.track_prompt(&params.prompt.to_string_lossy());
    // One line per guard, so a run that produced no gate can be told apart from a run whose
    // guards never saw the writes.
    let mut meta = Meta::new();
    meta.insert(
        "projectPath",
        project_path.unwrap_or_else(|| "(none)".to_owned()),
    );
    meta.insert("enabled", params.conformance_enabled != Some(false));
    let _ = get_logger_safe().debug("Conformance guard created", Some(meta));

    Ok(AutonomyBundle {
        error_recovery,
        task_planner,
        self_verification,
        execution_journal,
        control_loop_tracker,
        strada_conformance,
    })
}
