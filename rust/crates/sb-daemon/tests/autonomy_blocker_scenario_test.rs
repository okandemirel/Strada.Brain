//! `tests/integration/autonomy-blocker-scenario.test.ts`: the run that got stuck editing game
//! files, and the gates that must not have stopped it.

#![allow(clippy::unwrap_used)]

use std::collections::HashSet;
use std::rc::Rc;

use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::agent_core::routing::routing_types::{TaskComplexity, TaskCriticality};
use sb_contracts::agents::agent_state::{AgentPhase, AgentState, StepResult};
use sb_contracts::agents::providers::provider_core_interface::ToolResult;
use sb_daemon::daemon::security::approval_queue::ApprovalQueue;
use sb_daemon::daemon::security::daemon_security_policy::{DaemonSecurityPolicy, PermissionResult};
use sb_js::JsString;
use sb_js::json::Object;
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_replay::TempDir;
use sb_turn::agents::orchestrator_autonomy_tracker::{
    CreateAutonomyBundleParams, create_autonomy_bundle,
};
use sb_verify::agents::autonomy::completion_review::ReviewLogEntry;
use sb_verify::agents::autonomy::control_loop_tracker::{
    ControlLoopConfig, ControlLoopGateEvent, ControlLoopGateKind, ControlLoopTracker,
};
use sb_verify::agents::autonomy::loop_recovery_review::{
    LOOP_RECOVERY_REVIEW_SYSTEM_PROMPT, LoopRecoveryBrief, LoopRecoveryReviewOptions,
    build_loop_recovery_review_request,
};
use sb_verify::agents::autonomy::self_verification::SelfVerification;
use sb_verify::agents::autonomy::strada_conformance::{
    ConformanceGuardOptions, StradaConformanceGuard,
};
use sb_verify::agents::autonomy::verifier_pipeline::{
    ReviewTask, VerifierCheckStatus, VerifierName, VerifierPipelineDecision,
    VerifierPipelineParams, VerifierPipelinePlan, plan_verifier_pipeline,
};

const GAME_FILES: [&str; 6] = [
    "Assets/Game/LevelEditor/Runtime/Services/LevelSolver.cs",
    "Assets/Game/LevelEditor/Runtime/Services/PatternGenerator.cs",
    "Assets/Game/LevelEditor/Runtime/Services/DifficultyCalculator.cs",
    "Assets/Game/LevelEditor/Editor/Windows/UnifiedLevelGeneratorWindow.cs",
    "Assets/Game/Modules/GameCore/Systems/ArrowInputSystem.cs",
    "Assets/Game/Modules/GameCore/Systems/ArrowMovementSystem.cs",
];

fn strada_deps() -> StradaDepsStatus {
    StradaDepsStatus {
        core_installed: true,
        core_path: Some("Packages/com.strada.core".into()),
        modules_installed: true,
        modules_path: Some("Packages/com.strada.modules".into()),
        ..StradaDepsStatus::default()
    }
}

fn guard() -> StradaConformanceGuard {
    StradaConformanceGuard::new(Some(strada_deps()), ConformanceGuardOptions::default())
}

fn input(key: &str, value: &str) -> Object {
    let mut object = Object::new();
    object.insert(key, value);
    object
}

fn call(guard: &StradaConformanceGuard, tool: &str, args: &Object, output: &str) {
    guard
        .track_tool_call(tool, args, false, &output.into(), None)
        .unwrap();
}

fn verified(verification: &mut SelfVerification, tool: &str, args: &Object, id: &str, text: &str) {
    let result = ToolResult {
        tool_call_id: id.to_owned(),
        content: text.into(),
        is_error: Some(false),
        metadata: None,
    };
    verification.track(tool, args, &result).unwrap();
}

fn step(tool: &str, summary: &str, ago: f64) -> StepResult {
    StepResult {
        tool_name: tool.to_owned(),
        success: true,
        summary: summary.into(),
        timestamp: sb_rt::date_now() - ago,
        error_category: None,
        input_signature: None,
        target_path: None,
        command: None,
    }
}

fn state(step_results: Vec<StepResult>) -> AgentState {
    AgentState {
        phase: AgentPhase::Executing,
        task_description: "Fix the level editor freeze bug".into(),
        iteration: 5.0,
        plan: Some("Edit LevelSolver and PatternGenerator to fix the freeze".into()),
        step_results,
        consequential_step_count: None,
        failed_approaches: Vec::new(),
        reflection_count: 0.0,
        last_reflection: None,
        consecutive_errors: 0.0,
        learned_insights: Vec::new(),
        reflection_override_count: 0.0,
        loop_detection_blocked: false,
    }
}

struct Verdict<'a> {
    prompt: &'a str,
    draft: &'a str,
    state: AgentState,
    build_gate: Option<JsString>,
    conformance_gate: Option<JsString>,
    log: Vec<ReviewLogEntry>,
    chat_id: &'a str,
    build_tools_available: Option<bool>,
}

fn plan(verification: &SelfVerification, v: Verdict<'_>) -> VerifierPipelinePlan {
    plan_verifier_pipeline(&VerifierPipelineParams {
        prompt: &v.prompt.into(),
        draft: &v.draft.into(),
        state: &v.state,
        task: &ReviewTask {
            r#type: "implementation".to_owned(),
            complexity: TaskComplexity::Moderate,
            criticality: TaskCriticality::Medium,
        },
        verification_state: &verification.get_state(),
        build_verification_gate: v.build_gate.as_ref(),
        conformance_gate: v.conformance_gate.as_ref(),
        log_entries: &v.log,
        chat_id: v.chat_id,
        task_started_at_ms: sb_rt::date_now() - 5000.0,
        build_tools_available: v.build_tools_available,
        available_tool_names: None,
        project_path: None,
        tools_root: None,
    })
    .unwrap()
}

fn gate(kind: ControlLoopGateKind, reason: &str, iteration: u32) -> ControlLoopGateEvent {
    ControlLoopGateEvent {
        kind,
        reason: Some(reason.into()),
        gate: None,
        iteration: f64::from(iteration),
    }
}

fn tracker(stale: Option<f64>) -> ControlLoopTracker {
    ControlLoopTracker::new(ControlLoopConfig {
        stale_analysis_threshold: stale,
        ..ControlLoopConfig::default()
    })
}

fn policy(
    dir: &TempDir,
    lookup: fn(&str) -> Option<bool>,
    full_autonomy: bool,
) -> DaemonSecurityPolicy {
    let storage = Rc::new(DaemonStorage::new(
        sb_sqlite::Db::spawn().unwrap(),
        dir.join("daemon.db"),
    ));
    storage.initialize().unwrap();
    let queue = Rc::new(ApprovalQueue::new(storage, 30.0, None));
    DaemonSecurityPolicy::new(Box::new(lookup), queue, HashSet::new(), full_autonomy)
}

#[test]
fn conformance_guard_does_not_trigger_when_editing_game_cs_files_the_fix() {
    let guard = guard();
    for file in GAME_FILES {
        call(&guard, "file_edit", &input("path", file), "ok");
    }
    let data = "Assets/Game/LevelEditor/Runtime/Data/LevelData.cs";
    call(&guard, "file_read", &input("path", data), "");
    let mut search = input("pattern", "LevelSolver");
    search.insert("path", "Assets/Game");
    call(&guard, "grep_search", &search, "matches");

    assert!(!guard.needs_conformance_review());
    assert_eq!(guard.get_prompt().unwrap(), None);
}

#[test]
fn conformance_guard_does_trigger_when_editing_actual_framework_files() {
    let guard = guard();
    let framework = "Packages/com.strada.core/Runtime/Systems/BaseSystem.cs";
    call(&guard, "file_edit", &input("path", framework), "ok");

    assert!(guard.needs_conformance_review());
    let prompt = guard.get_prompt().unwrap().unwrap();
    assert!(prompt.contains("[STRADA CONFORMANCE REQUIRED]"));

    let readme = "Packages/com.strada.core/README.md";
    call(&guard, "file_read", &input("path", readme), "docs");
    assert!(!guard.needs_conformance_review());
}

#[test]
fn verifier_pipeline_does_not_inject_conformance_gate_for_game_files() {
    let guard = guard();
    let mut verification = SelfVerification::new();
    for file in GAME_FILES {
        call(&guard, "file_edit", &input("path", file), "ok");
        verified(
            &mut verification,
            "file_edit",
            &input("path", file),
            "t1",
            "ok",
        );
    }
    verified(
        &mut verification,
        "dotnet_build",
        &Object::new(),
        "t2",
        "Build succeeded",
    );

    let conformance_gate = guard.get_prompt().unwrap();
    let build_gate = verification
        .needs_verification()
        .then(|| verification.get_prompt().unwrap());
    assert_eq!(conformance_gate, None);
    assert_eq!(build_gate, None);

    let plan = plan(
        &verification,
        Verdict {
            prompt: "Fix the level editor freeze",
            draft: "Fixed LevelSolver and PatternGenerator. Build passes.\nDONE",
            state: state(Vec::new()),
            build_gate,
            conformance_gate: None,
            log: Vec::new(),
            chat_id: "test-scenario",
            build_tools_available: None,
        },
    );
    let conformance = plan
        .checks
        .iter()
        .find(|c| c.name == VerifierName::Conformance);
    assert_ne!(
        conformance.map(|c| c.status),
        Some(VerifierCheckStatus::Issues)
    );
    assert!(
        !plan
            .summary
            .contains("Static verifier checks still require more work")
    );
}

#[test]
fn keeps_the_generic_15_event_tolerance_for_reflection_gates() {
    let mut tracker = tracker(Some(100.0));
    let event = |i| {
        let mut event = gate(
            ControlLoopGateKind::ReflectionContinue,
            "Need another planning pass",
            i,
        );
        event.gate = Some("[REFLECTION: CONTINUE]".into());
        event
    };
    for i in 1..=14 {
        assert_eq!(tracker.record_gate(event(i)).unwrap(), None);
    }
    let trigger = tracker.record_gate(event(15)).unwrap().unwrap();
    assert_eq!(trigger.reason, "same_fingerprint_repeated");
}

#[test]
fn allows_19_mixed_gate_events_without_density_trigger() {
    use ControlLoopGateKind as Kind;
    let mut tracker = tracker(Some(100.0));
    let kinds = [
        Kind::VerifierContinue,
        Kind::ClarificationInternalContinue,
        Kind::VisibilityInternalContinue,
        Kind::VerifierReplan,
    ];
    for i in 1..=19_u32 {
        let kind = kinds[i as usize % kinds.len()];
        let result = tracker.record_gate(gate(kind, &format!("reason-{i}"), i));
        assert_eq!(result.unwrap(), None);
    }
    let trigger = tracker
        .record_gate(gate(Kind::VerifierContinue, "reason-20", 20))
        .unwrap()
        .unwrap();
    assert_eq!(trigger.reason, "internal_gate_density");
}

#[test]
fn stale_analysis_triggers_after_3_consecutive_gates_without_tool_execution() {
    let mut tracker = tracker(None);
    let event = |i| {
        gate(
            ControlLoopGateKind::ClarificationInternalContinue,
            "Clarification kept internal",
            i,
        )
    };
    for i in 1..=2 {
        assert_eq!(tracker.record_gate(event(i)).unwrap(), None);
    }
    let trigger = tracker.record_gate(event(3)).unwrap().unwrap();
    assert_eq!(trigger.reason, "stale_analysis_loop");
}

#[test]
fn max_recovery_episodes_defaults_to_5() {
    assert_eq!(tracker(None).max_recovery_episodes(), 5.0);
}

#[test]
fn loop_recovery_review_system_prompt_discourages_blocked_in_daemon_mode() {
    for part in [
        "absolute last resort",
        "daemon or autonomous mode",
        "strongly prefer replan_local",
    ] {
        assert!(LOOP_RECOVERY_REVIEW_SYSTEM_PROMPT.contains(part), "{part}");
    }
}

#[test]
fn build_loop_recovery_review_request_includes_daemon_context() {
    let request = build_loop_recovery_review_request(
        &LoopRecoveryBrief {
            fingerprint: "verifier_continue:conformance_gate".into(),
            latest_reason: None,
            verifier_summary: None,
            required_actions: vec!["Run verification".into()],
            recent_tool_summaries: vec!["file_edit: ok".into()],
            touched_files: vec!["Assets/Game/LevelSolver.cs".into()],
            recent_user_facing_progress: Vec::new(),
            recovery_episode: 3.0,
            available_delegations: vec!["delegate_code_review".into()],
        },
        Some(&LoopRecoveryReviewOptions {
            daemon_mode: true,
            max_recovery_episodes: Some(5.0),
        }),
    )
    .to_string_lossy();
    assert!(request.contains("Daemon/autonomous mode: YES"));
    assert!(request.contains("Max recovery episodes: 5"));
    assert!(request.contains("prefer replan over blocked"));
}

#[test]
fn daemon_security_policy_allows_all_tools_with_full_autonomy_true() {
    let dir = TempDir::new().unwrap();
    let policy = policy(
        &dir,
        |name| match name {
            "file_read" => Some(true),
            "file_write" | "shell_exec" | "git_commit" | "git_push" => Some(false),
            _ => None,
        },
        true,
    );
    for tool in [
        "file_write",
        "shell_exec",
        "git_commit",
        "git_push",
        "file_read",
        "unknown_tool",
    ] {
        assert_eq!(
            policy.check_permission(tool),
            PermissionResult::Allow,
            "{tool}"
        );
    }
}

#[test]
fn daemon_security_policy_queues_write_tools_with_full_autonomy_false_default() {
    let dir = TempDir::new().unwrap();
    let policy = policy(&dir, |name| (name == "file_write").then_some(false), false);
    assert_eq!(
        policy.check_permission("file_write"),
        PermissionResult::Queue
    );
}

#[test]
fn passes_conformance_options_through_to_strada_conformance_guard() {
    let bundle = create_autonomy_bundle(CreateAutonomyBundleParams {
        prompt: "Fix game bug".into(),
        iteration_budget: 50.0,
        strada_deps: Some(strada_deps()),
        conformance_enabled: Some(true),
        conformance_framework_paths_only: Some(true),
        include_control_loop_tracker: true,
        loop_fingerprint_threshold: Some(10.0),
        loop_fingerprint_window: Some(30.0),
        loop_density_threshold: Some(15.0),
        loop_density_window: Some(50.0),
        loop_max_recovery_episodes: Some(8.0),
        loop_stale_analysis_threshold: Some(100.0),
        ..CreateAutonomyBundleParams::default()
    })
    .unwrap();

    call(
        &bundle.strada_conformance,
        "file_edit",
        &input("path", "Assets/Game/Foo.cs"),
        "",
    );
    assert!(!bundle.strada_conformance.needs_conformance_review());

    let mut tracker = bundle.control_loop_tracker.unwrap();
    assert_eq!(tracker.max_recovery_episodes(), 8.0);
    let event = |i| gate(ControlLoopGateKind::VerifierContinue, "test", i);
    for i in 1..=9 {
        assert_eq!(tracker.record_gate(event(i)).unwrap(), None);
    }
    assert!(tracker.record_gate(event(10)).unwrap().is_some());
}

#[test]
fn c_editing_without_build_tools_hard_blocks_instead_of_silently_passing() {
    let mut verification = SelfVerification::new();
    for file in GAME_FILES {
        verified(
            &mut verification,
            "file_edit",
            &input("path", file),
            "t1",
            "ok",
        );
    }
    assert!(verification.get_state().has_compilable_changes);

    let build_gate = verification
        .needs_verification()
        .then(|| verification.get_prompt().unwrap());
    let mut meta = Object::new();
    meta.insert("chatId", "test-cs");
    let plan = plan(
        &verification,
        Verdict {
            prompt: "Fix ArrowMovementSystem freeze",
            draft: "Fixed ArrowMovementSystem.cs and ArrowInputSystem.cs.\nDONE",
            state: state(vec![
                step("file_read", "Read ArrowMovementSystem.cs", 500.0),
                step("file_edit", "Updated ArrowMovementSystem.cs", 400.0),
                step("file_read", "Read ArrowInputSystem.cs", 300.0),
                step("file_edit", "Updated ArrowInputSystem.cs", 200.0),
            ]),
            build_gate,
            conformance_gate: None,
            log: vec![ReviewLogEntry {
                timestamp: "2026-01-01T00:00:00.000Z".to_owned(),
                timestamp_ms: None,
                level: "warn".to_owned(),
                message: "Unity project not in build path".into(),
                meta: Some(meta),
            }],
            chat_id: "test-cs",
            build_tools_available: Some(false),
        },
    );
    let build = plan
        .checks
        .iter()
        .find(|c| c.name == VerifierName::Build)
        .unwrap();
    assert_eq!(build.status, VerifierCheckStatus::Issues);
    assert!(
        build
            .gate
            .as_ref()
            .unwrap()
            .to_string_lossy()
            .contains("VERIFICATION TOOLING UNAVAILABLE")
    );
    assert_eq!(plan.initial_decision, VerifierPipelineDecision::Continue);
    assert_eq!(plan.build_tools_available, Some(false));
}

#[test]
fn disabled_conformance_never_triggers_even_for_framework_files() {
    let bundle = create_autonomy_bundle(CreateAutonomyBundleParams {
        prompt: "Fix framework bug".into(),
        iteration_budget: 50.0,
        strada_deps: Some(strada_deps()),
        conformance_enabled: Some(false),
        ..CreateAutonomyBundleParams::default()
    })
    .unwrap();
    call(
        &bundle.strada_conformance,
        "file_edit",
        &input("path", "Packages/com.strada.core/Runtime/Foo.cs"),
        "",
    );
    assert!(!bundle.strada_conformance.needs_conformance_review());
}
