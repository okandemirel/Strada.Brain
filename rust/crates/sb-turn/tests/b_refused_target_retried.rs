//! `src/agents/autonomy/refused-target-retried.test.ts`.
//!
//! The real `file_write` is in `sb-tools`, which this crate may not depend on. [`Writer`] stands
//! in: it keeps the path guard and the contained write of the real tool, both of `sb-security`,
//! and only the wording of a result is its own.

#![allow(clippy::unwrap_used)]

use std::fs;
use std::io::ErrorKind;

use async_trait::async_trait;
use sb_contracts::agent_core::routing::routing_types::{TaskComplexity, TaskCriticality};
use sb_contracts::agents::agent_state::{AgentPhase, AgentState, create_initial_state};
use sb_contracts::agents::providers::provider_core_interface::{ToolCall, ToolResult};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::TempDir;
use sb_security::agents::tools::file_write::write_file_inside_root;
use sb_security::security::path_guard::{ValidatePathOptions, validate_path};
use sb_turn::agents::orchestrator_loop_utils::record_step_results_and_check_reflection;
use sb_verify::agents::autonomy::self_verification::VerificationState;
use sb_verify::agents::autonomy::verifier_pipeline::{
    ReviewTask, VerifierPipelineDecision, VerifierPipelineParams, VerifierPipelinePlan,
    plan_verifier_pipeline,
};

/// What the loop takes from a writing tool.
#[async_trait(?Send)]
trait Writer {
    /// The result's text and whether it is an error.
    async fn write(&self, project: &str, path: &str, content: &str) -> (String, bool);
}

struct GuardedWriter;

#[async_trait(?Send)]
impl Writer for GuardedWriter {
    async fn write(&self, project: &str, path: &str, content: &str) -> (String, bool) {
        let options = ValidatePathOptions {
            allow_missing_parents: true,
            write: true,
        };
        let check = validate_path(project, path, options).await.unwrap();
        if !check.valid {
            return (format!("Error: {}", check.error.unwrap()), true);
        }
        let parent = std::path::Path::new(&check.full_path).parent().unwrap();
        if let Err(error) = fs::create_dir_all(parent) {
            let code = match error.kind() {
                ErrorKind::AlreadyExists => "EEXIST",
                ErrorKind::NotADirectory => "ENOTDIR",
                _ => panic!("unexpected: {error}"),
            };
            return (format!("Error: could not write file ({code})"), true);
        }
        write_file_inside_root(project, &check.full_path, content, false)
            .await
            .unwrap();
        let lines = content.split('\n').count();
        // The content written here is ASCII: its units are its bytes.
        let bytes = sb_js::len16(content);
        (
            format!("File written: {path} ({lines} lines, {bytes} bytes)"),
            false,
        )
    }
}

const TASK: &str = "Create notes/kappa.txt containing the word KAPPA";
const DRAFT: &str = "Wrote notes/kappa.txt.";
/// Outside the project: the guard refuses it before anything is written.
const REFUSED: &str = "../outside/kappa.txt";
/// Inside the project, under a FILE: the tool runs, and the filesystem fails it.
const FAILS_AT_RUN_TIME: &str = "README.md/kappa.txt";

/// Each call run for real, in order, and recorded as the loop records it.
async fn state_after(project: &str, calls: &[(&str, &str)]) -> AgentState {
    let mut state = AgentState {
        phase: AgentPhase::Executing,
        consequential_step_count: None,
        plan: Some(JsString::from(
            "Write the file with file_write, then report.",
        )),
        ..create_initial_state(JsString::from(TASK))
    };
    for (index, (name, path)) in calls.iter().enumerate() {
        let id = format!("call_{index}");
        let (content, is_error) = if *name == "file_write" {
            let (content, is_error) = GuardedWriter.write(project, path, "KAPPA\n").await;
            (content, is_error.then_some(true))
        } else {
            (format!("Read {path}"), None)
        };
        let mut input = Object::new();
        input.insert("path", Value::from(*path));
        let call = ToolCall {
            id: id.clone().into(),
            name: (*name).to_owned().into(),
            input: input.into(),
            provider_metadata: None,
        };
        let result = ToolResult {
            tool_call_id: id.into(),
            content: JsString::from(content.as_str()),
            is_error,
            metadata: None,
        };
        state = record_step_results_and_check_reflection(&state, &[call], &[result], 1000.0)
            .unwrap()
            .agent_state;
    }
    state
}

fn verdict_after(calls: &'static [(&'static str, &'static str)]) -> VerifierPipelinePlan {
    let sandbox = TempDir::new().unwrap();
    let project = sandbox.join("project");
    fs::create_dir(&project).unwrap();
    fs::write(
        format!("{project}/README.md"),
        "# a project with no build and no tests\n",
    )
    .unwrap();
    let state = sb_rt::run(async move { state_after(&project, calls).await }).unwrap();

    // The gate counts are per thread and each test has its own, so nothing needs resetting.
    let verification = VerificationState {
        pending_files: Vec::new(),
        touched_files: vec!["notes/kappa.txt".to_owned()],
        has_compilable_changes: false,
        last_build_ok: None,
        last_verification_at: None,
        unity_console_errors: Vec::new(),
        unity_error_resolution_attempts: 0,
        build_gate_exhausted: false,
    };
    plan_verifier_pipeline(&VerifierPipelineParams {
        prompt: &JsString::from(TASK),
        draft: &JsString::from(DRAFT),
        state: &state,
        task: &ReviewTask {
            r#type: "implementation".to_owned(),
            complexity: TaskComplexity::Simple,
            criticality: TaskCriticality::Low,
        },
        verification_state: &verification,
        build_verification_gate: None,
        conformance_gate: None,
        log_entries: &[],
        chat_id: "chat-refused-target",
        task_started_at_ms: sb_rt::date_now() - 60_000.0,
        build_tools_available: Some(true),
        available_tool_names: None,
        project_path: None,
        tools_root: None,
    })
    .unwrap()
}

fn failures(plan: &VerifierPipelinePlan) -> Vec<String> {
    plan.evidence
        .recent_failures
        .iter()
        .map(|f| f.to_string_lossy())
        .collect()
}

fn gate(plan: &VerifierPipelinePlan) -> String {
    plan.gate.clone().unwrap_or_default().to_string_lossy()
}

mod a_refused_target_then_the_same_tool_succeeds {
    use super::*;

    #[test]
    fn approves_the_refused_call_did_nothing_so_there_is_no_failing_path_to_re_run() {
        let plan = verdict_after(&[("file_write", REFUSED), ("file_write", "notes/kappa.txt")]);

        assert!(plan.evidence.recent_failures.is_empty());
        let repro = plan
            .checks
            .iter()
            .find(|c| c.name.as_str() == "targeted-repro")
            .map(|c| c.status.as_str());
        assert_eq!(repro, Some("clean"));
        assert_eq!(plan.gate, None);
        assert_eq!(plan.initial_decision, VerifierPipelineDecision::Approve);
    }
}

mod what_still_waits_for_a_verification {
    use super::*;

    #[test]
    fn a_write_that_ran_and_failed_even_when_the_next_write_succeeds() {
        let plan = verdict_after(&[
            ("file_write", FAILS_AT_RUN_TIME),
            ("file_write", "notes/kappa.txt"),
        ]);

        // /^file_write: Error: could not write file \(E[A-Z]+\)$/
        let found = failures(&plan);
        assert_eq!(found.len(), 1, "{found:?}");
        let code = found[0]
            .strip_prefix("file_write: Error: could not write file (E")
            .and_then(|rest| rest.strip_suffix(')'));
        assert!(
            code.is_some_and(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_uppercase())),
            "{found:?}"
        );
        assert_eq!(plan.initial_decision, VerifierPipelineDecision::Continue);
        assert!(gate(&plan).contains("[TARGETED VERIFICATION REQUIRED]"));
        assert!(gate(&plan).contains("[UNVERIFIED FAILURE]"));
    }

    #[test]
    fn a_refused_target_that_no_later_call_of_the_same_tool_put_right() {
        let plan = verdict_after(&[("file_write", REFUSED), ("file_read", "README.md")]);

        let found = failures(&plan);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].starts_with("file_write: Error: Path resolves outside the project directory"),
            "{found:?}"
        );
        assert_eq!(plan.initial_decision, VerifierPipelineDecision::Continue);
        assert!(gate(&plan).contains("[TARGETED VERIFICATION REQUIRED]"));
    }

    #[test]
    fn a_refused_target_whose_only_success_came_before_it() {
        let plan = verdict_after(&[("file_write", "notes/kappa.txt"), ("file_write", REFUSED)]);

        assert_eq!(plan.evidence.recent_failures.len(), 1);
        assert_eq!(plan.initial_decision, VerifierPipelineDecision::Continue);
        assert!(gate(&plan).contains("[TARGETED VERIFICATION REQUIRED]"));
    }
}
