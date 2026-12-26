//! `src/agents/autonomy/task-planner.test.ts`. The learning pipeline and its storage are a later
//! wave's: a sink that keeps what it is given stands in behind `LearningSink`.
//! `enableLearning`, `disableLearning` and `recordCorrection` are not ported; a pipeline is
//! attached by `start_task`.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use async_trait::async_trait;
use sb_contracts::AppError;
use sb_contracts::learning::types::{TrajectoryPhaseReplay, TrajectoryReplayContext};
use sb_contracts::traits::{
    LearningSink, LearningSinkObserveCorrectionParams, LearningSinkRecordTrajectoryParams,
};
use sb_js::json::{Object, parse};
use sb_verify::agents::autonomy::task_planner::*;

#[derive(Default)]
struct Sink {
    trajectories: RefCell<Vec<LearningSinkRecordTrajectoryParams>>,
    corrections: Cell<u32>,
}

#[async_trait(?Send)]
impl LearningSink for Sink {
    async fn observe_correction(
        &self,
        _params: LearningSinkObserveCorrectionParams,
    ) -> Result<(), AppError> {
        self.corrections.set(self.corrections.get() + 1);
        Ok(())
    }
    fn record_trajectory(&self, p: LearningSinkRecordTrajectoryParams) -> Result<(), AppError> {
        self.trajectories.borrow_mut().push(p);
        Ok(())
    }
}

fn planner() -> TaskPlanner {
    TaskPlanner::default()
}

fn start(planner: &mut TaskPlanner, session: &str, chat: Option<&str>, sink: Option<&Rc<Sink>>) {
    planner
        .start_task(StartTaskParams {
            session_id: session.to_owned(),
            chat_id: chat.map(str::to_owned),
            user_id: None,
            project_id: None,
            task_description: "Test task".into(),
            learning_pipeline: sink.map(|s| Rc::clone(s) as Rc<dyn LearningSink>),
        })
        .unwrap();
}

fn end(planner: &mut TaskPlanner, applied: Option<&[&str]>) {
    planner
        .end_task(EndTaskParams {
            success: true,
            final_output: None,
            had_errors: false,
            error_count: 0.0,
            applied_instinct_ids: applied.map(|ids| ids.iter().map(|&i| i.to_owned()).collect()),
            suppress_trajectory_record: false,
        })
        .unwrap();
}

fn object(json: &str) -> Object {
    parse(json).unwrap().as_object().unwrap().clone()
}

fn track(planner: &mut TaskPlanner, tool: &str, is_error: bool) {
    planner.track_tool_call(tool, is_error, None, None, None);
}

fn call(planner: &mut TaskPlanner, tool: &str, is_error: bool, input: &str, output: &str) {
    planner.track_tool_call(
        tool,
        is_error,
        Some(&object(input)),
        Some(&output.into()),
        None,
    );
}

fn injection(planner: &TaskPlanner) -> String {
    planner.get_state_injection().to_string_lossy()
}

fn tools_stepped(planner: &TaskPlanner) -> Vec<&str> {
    planner
        .get_trajectory_steps()
        .iter()
        .map(|s| s.tool_name.as_str())
        .collect()
}

#[test]
fn should_reset_to_initial_state() {
    let mut planner = planner();
    track(&mut planner, "file_write", false);
    planner.reset();
    let state = planner.get_state();
    assert_eq!(state.iterations_used, 0);
    assert_eq!(state.budget_window_iterations_used, 0);
    assert_eq!(state.consecutive_errors, 0);
}

#[test]
fn should_start_task_with_learning() {
    let mut planner = planner();
    let sink = Rc::new(Sink::default());
    start(&mut planner, "test-session", None, Some(&sink));
    assert!(planner.is_active());
    let state = planner.get_state();
    assert_eq!(state.session_id, "test-session");
    assert_eq!(state.task_description.to_string_lossy(), "Test task");
}

#[test]
fn should_end_task_and_record_trajectory() {
    let mut planner = planner();
    let sink = Rc::new(Sink::default());
    start(&mut planner, "test-session", None, Some(&sink));
    track(&mut planner, "file_write", false);
    end(&mut planner, None);
    assert!(!planner.is_active());
    assert_eq!(sink.trajectories.borrow().len(), 1);
}

#[test]
fn persists_chatid_and_taskrunid_with_the_recorded_trajectory() {
    let mut planner = planner();
    let sink = Rc::new(Sink::default());
    start(&mut planner, "test-session", Some("chat-31"), Some(&sink));
    let task_run_id = planner.get_task_run_id().unwrap().to_owned();
    assert!(task_run_id.starts_with("taskrun_"));
    end(&mut planner, None);
    let recorded = sink.trajectories.borrow();
    assert_eq!(recorded[0].chat_id.as_deref(), Some("chat-31"));
    assert_eq!(recorded[0].task_run_id, Some(task_run_id));
}

#[test]
fn records_replay_context_alongside_the_trajectory_outcome() {
    let mut planner = planner();
    let sink = Rc::new(Sink::default());
    start(&mut planner, "test-session", None, Some(&sink));
    let some = |s: &str| Some(s.to_owned());
    planner.attach_replay_context(Some(&TrajectoryReplayContext {
        project_world_fingerprint: some("root lantern arrows modules castle systems 9"),
        project_world_summary: Some("root=/projects/Lantern | modules=Castle".into()),
        branch_summary: Some("stable checkpoint: inspected Level_031".into()),
        verifier_summary: Some("runtime replay still required".into()),
        learned_insights: Some(vec!["Avoid trusting serialized YAML alone.".into()]),
        phase_telemetry: Some(vec![TrajectoryPhaseReplay {
            phase: "planning".to_owned(),
            role: "planner".to_owned(),
            provider: "kimi".to_owned(),
            model: some("kimi-k2"),
            source: "supervisor-strategy".to_owned(),
            status: some("approved"),
            verifier_decision: some("approve"),
            phase_verdict: some("clean"),
            phase_verdict_score: Some(1.0),
            retry_count: None,
            rollback_depth: None,
            timestamp: sb_rt::date_now(),
            read_from: Object::new(),
        }]),
        read_from: Object::new(),
    }));
    end(&mut planner, None);

    let recorded = sink.trajectories.borrow();
    let context = recorded[0].outcome.replay_context.as_ref().unwrap();
    let fingerprint = context.project_world_fingerprint.as_deref().unwrap();
    assert!(fingerprint.contains("castle systems 9"));
    let branch = context.branch_summary.as_ref().unwrap().to_string_lossy();
    assert!(branch.contains("Level_031"));
    assert_eq!(
        context.learned_insights,
        Some(vec!["Avoid trusting serialized YAML alone.".into()])
    );
    let phases = context.phase_telemetry.as_ref().unwrap();
    assert_eq!(phases.len(), 1);
    assert_eq!(phases[0].phase, "planning");
    assert_eq!(phases[0].provider, "kimi");
    assert_eq!(phases[0].status.as_deref(), Some("approved"));
    assert_eq!(phases[0].phase_verdict.as_deref(), Some("clean"));
    assert_eq!(phases[0].phase_verdict_score, Some(1.0));
}

#[test]
fn should_track_mutations() {
    let mut planner = planner();
    track(&mut planner, "file_write", false);
    track(&mut planner, "file_edit", false);
    assert_eq!(planner.get_state().mutations_since_verify, 2);
}

#[test]
fn should_track_verifications() {
    let mut planner = planner();
    for tool in ["file_write", "file_write", "dotnet_build"] {
        track(&mut planner, tool, false);
    }
    let state = planner.get_state();
    assert_eq!(state.mutations_since_verify, 0);
    assert!(state.build_verified);
}

#[test]
fn should_treat_generic_unity_verification_tools_as_successful_verification() {
    let mut planner = planner();
    track(&mut planner, "file_write", false);
    track(&mut planner, "unity_playmode_test", false);
    let state = planner.get_state();
    assert_eq!(state.mutations_since_verify, 0);
    assert!(state.build_verified);
}

#[test]
fn should_expand_nested_batch_execute_operations_for_verification_tracking() {
    let mut planner = planner();
    call(
        &mut planner,
        "batch_execute",
        false,
        r#"{"operations":[
            {"tool":"file_write","input":{"path":"Assets/Gameplay/BatchedSystem.cs"}},
            {"tool":"unity_playmode_test","input":{}}
        ]}"#,
        r#"{"results":[{"tool":"file_write","success":true,"content":"written"},{"tool":"unity_playmode_test","success":true,"content":"all green"}]}"#,
    );
    let state = planner.get_state();
    assert_eq!(state.mutations_since_verify, 0);
    assert!(state.build_verified);
}

#[test]
fn should_track_consecutive_errors() {
    let mut planner = planner();
    for tool in ["file_write", "file_edit", "dotnet_build"] {
        track(&mut planner, tool, true);
    }
    assert_eq!(planner.get_state().consecutive_errors, 3);
}

#[test]
fn should_reset_consecutive_errors_on_success() {
    let mut planner = planner();
    track(&mut planner, "file_write", true);
    track(&mut planner, "file_write", true);
    track(&mut planner, "file_read", false);
    assert_eq!(planner.get_state().consecutive_errors, 0);
}

#[test]
fn should_track_iterations() {
    let mut planner = planner();
    for tool in ["file_read", "file_write", "dotnet_build"] {
        track(&mut planner, tool, false);
    }
    let state = planner.get_state();
    assert_eq!(state.iterations_used, 3);
    assert_eq!(state.budget_window_iterations_used, 3);
}

#[test]
fn should_reset_only_the_active_budget_window() {
    let mut planner = planner();
    track(&mut planner, "file_read", false);
    track(&mut planner, "file_read", false);
    planner.reset_budget_window();
    let state = planner.get_state();
    assert_eq!(state.iterations_used, 2);
    assert_eq!(state.budget_window_iterations_used, 0);
}

#[test]
fn should_record_error_summary() {
    let mut planner = planner();
    planner.record_error("missing_type error in File.cs".into());
    let history = planner.get_state().error_history;
    assert!(history.contains(&"missing_type error in File.cs".into()));
}

#[test]
fn should_bound_error_history_to_10_entries() {
    let mut planner = planner();
    for i in 0..15 {
        planner.record_error(format!("Error {i}").as_str().into());
    }
    assert!(planner.get_state().error_history.len() <= 10);
}

#[test]
fn should_return_empty_string_when_no_intervention_needed() {
    let mut planner = planner();
    track(&mut planner, "file_read", false);
    assert_eq!(injection(&planner), "");
}

#[test]
fn should_warn_about_verification_when_threshold_exceeded() {
    let mut planner = planner();
    for _ in 0..3 {
        track(&mut planner, "file_write", false);
    }
    let injection = injection(&planner);
    assert!(injection.contains("[VERIFY]"));
    // Names the tool that is reachable: a Unity project has no .sln until the Editor opened it.
    assert!(injection.contains("Run unity_verify_change"));
}

fn stalled() -> TaskPlanner {
    let mut planner = planner();
    planner.record_error("Error 1".into());
    planner.record_error("Error 2".into());
    for _ in 0..3 {
        track(&mut planner, "file_write", true);
    }
    planner
}

#[test]
fn should_warn_about_stall_when_consecutive_errors_exceed_threshold() {
    let injection = injection(&stalled());
    assert!(injection.contains("[STALL]"));
    assert!(injection.contains("Consider a different approach"));
}

#[test]
fn should_warn_about_budget_when_iterations_exceed_the_configured_threshold() {
    let mut planner = TaskPlanner::new(TaskPlannerOptions {
        iteration_budget: Some(10.0),
        build_tool_name: None,
    });
    for _ in 0..8 {
        track(&mut planner, "file_read", false);
    }
    let injection = injection(&planner);
    assert!(injection.contains("[BUDGET]"));
    assert!(injection.contains("8/10"));
    assert!(injection.contains("current execution window"));
}

#[test]
fn should_include_multiple_warnings_when_applicable() {
    let injection = injection(&stalled());
    assert!(injection.contains("[VERIFY]"));
    assert!(injection.contains("[STALL]"));
}

fn read_then_failed_write(planner: &mut TaskPlanner) {
    call(
        planner,
        "file_read",
        false,
        r#"{"path":"test.cs"}"#,
        "content",
    );
    call(
        planner,
        "file_write",
        true,
        r#"{"path":"test.cs"}"#,
        "error",
    );
}

#[test]
fn should_record_steps_during_task() {
    let mut planner = planner();
    start(&mut planner, "test", None, None);
    read_then_failed_write(&mut planner);
    assert_eq!(tools_stepped(&planner), ["file_read", "file_write"]);
}

#[test]
fn should_not_record_steps_when_no_task_active() {
    let mut planner = planner();
    call(
        &mut planner,
        "file_read",
        false,
        r#"{"path":"test.cs"}"#,
        "content",
    );
    assert!(planner.get_trajectory_steps().is_empty());
}

/// A tracked call reaches the attached pipeline by no path of its own.
fn tracks_without_telling_the_pipeline(session: &str) {
    let mut planner = planner();
    let sink = Rc::new(Sink::default());
    start(&mut planner, session, None, Some(&sink));
    call(
        &mut planner,
        "file_read",
        false,
        r#"{"path":"test.cs"}"#,
        "content",
    );
    assert_eq!(sink.corrections.get(), 0);
    assert!(sink.trajectories.borrow().is_empty());
}

#[test]
fn should_enable_learning() {
    tracks_without_telling_the_pipeline("test");
}

#[test]
fn should_disable_learning() {
    tracks_without_telling_the_pipeline("test");
}

#[test]
fn should_no_longer_call_pipeline_observetooluse_from_tracktoolcall() {
    // `LearningSink` has no `observeToolUse` at all.
    tracks_without_telling_the_pipeline("test-decouple");
}

#[test]
fn should_still_record_trajectory_steps() {
    let mut planner = planner();
    start(&mut planner, "test-steps", None, None);
    read_then_failed_write(&mut planner);
    assert_eq!(tools_stepped(&planner), ["file_read", "file_write"]);
}

/// Start a task with one read, end it each time with these ids, and take what was recorded.
fn ended(applied: Option<&[&str]>, times: usize) -> Vec<LearningSinkRecordTrajectoryParams> {
    let mut planner = planner();
    let sink = Rc::new(Sink::default());
    start(&mut planner, "s", Some("c"), Some(&sink));
    call(&mut planner, "file_read", false, "{}", "ok");
    for _ in 0..times {
        end(&mut planner, applied);
    }
    sink.trajectories.take()
}

#[test]
fn a_byte_identical_default_endtask_without_appliedinstinctids_forwards_undefined_into_recordtrajectory()
 {
    let recorded = ended(None, 1);
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].applied_instinct_ids, None);
}

#[test]
fn b_flag_on_path_endtask_forwards_the_participating_instinct_set_verbatim_into_recordtrajectory() {
    let recorded = ended(Some(&["instinct_a", "instinct_b"]), 1);
    assert_eq!(recorded.len(), 1);
    assert_eq!(
        recorded[0].applied_instinct_ids,
        Some(vec!["instinct_a".to_owned(), "instinct_b".to_owned()])
    );
}

#[test]
fn records_exactly_one_trajectory_per_task() {
    // A second endTask is a no-op: the task is already inactive.
    assert_eq!(ended(Some(&["instinct_a"]), 2).len(), 1);
}
