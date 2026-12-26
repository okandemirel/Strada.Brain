//! `src/agents/autonomy/mutation-classifier.test.ts`.

#![allow(clippy::unwrap_used)]

mod b_common;

use b_common::{Nothing, object, run_call};
use sb_contracts::agent_core::routing::routing_types::{TaskComplexity, TaskCriticality};
use sb_contracts::agents::agent_state::{AgentPhase, AgentState, StepResult, create_initial_state};
use sb_contracts::agents::providers::provider_core_interface::ToolResult;
use sb_js::JsString;
use sb_verify::agents::autonomy::progress_assessment::{
    BehavioralSnapshot, BuildBehavioralSnapshotParams, build_behavioral_snapshot,
    stuck_verdict_contradicted_by,
};
use sb_verify::agents::autonomy::self_verification::{SelfVerification, VerificationState};
use sb_verify::agents::autonomy::task_planner::{TaskPlanner, TaskPlannerOptions};
use sb_verify::agents::autonomy::verifier_pipeline::{
    ReviewTask, VerifierPipelineParams, plan_verifier_pipeline,
};

fn js(text: &str) -> JsString {
    JsString::from(text)
}

fn state(tools: &[&str]) -> AgentState {
    let now = sb_rt::date_now();
    let steps = tools
        .iter()
        .enumerate()
        .map(|(i, tool)| StepResult {
            tool_name: (*tool).to_owned(),
            success: true,
            summary: js(&format!("{tool} ok")),
            timestamp: now - 1000.0 + i as f64,
            error_category: None,
            input_signature: None,
            target_path: None,
            command: None,
        })
        .collect();
    AgentState {
        phase: AgentPhase::Executing,
        iteration: 2.0,
        step_results: steps,
        ..create_initial_state(js("Generate the scarecrow sprite and bind it"))
    }
}

mod work_done_through_any_writer_is_work_evidence_aut_6 {
    use super::*;

    fn counts_as_work(tools: &[&str]) {
        // The gate counts are per thread and each test has its own, so nothing needs resetting.
        let state = state(tools);
        let verification = VerificationState {
            pending_files: Vec::new(),
            touched_files: Vec::new(),
            has_compilable_changes: false,
            last_build_ok: None,
            last_verification_at: None,
            unity_console_errors: Vec::new(),
            unity_error_resolution_attempts: 0,
            build_gate_exhausted: false,
        };
        let chat = format!("chat-{}", tools.join("-"));
        let plan = plan_verifier_pipeline(&VerifierPipelineParams {
            prompt: &js("Generate the scarecrow sprite and bind it to the scarecrow prefab"),
            draft: &js("Generated the scarecrow sprite and bound it.\nDONE"),
            state: &state,
            task: &ReviewTask {
                r#type: "code-generation".to_owned(),
                complexity: TaskComplexity::Moderate,
                criticality: TaskCriticality::Medium,
            },
            verification_state: &verification,
            build_verification_gate: None,
            conformance_gate: None,
            log_entries: &[],
            chat_id: &chat,
            task_started_at_ms: sb_rt::date_now() - 5000.0,
            build_tools_available: None,
            available_tool_names: None,
            project_path: None,
            tools_root: None,
        })
        .unwrap();
        let gate = plan.gate.unwrap_or_default().to_string_lossy();
        assert!(!gate.contains("NO WORK EVIDENCE"), "{gate}");
        assert_eq!(plan.evidence.mutation_step_count, tools.len());
    }

    #[test]
    fn unity_generate_sprite_unity_bind_sprite() {
        counts_as_work(&["unity_generate_sprite", "unity_bind_sprite"]);
    }

    #[test]
    fn file_create() {
        counts_as_work(&["file_create"]);
    }

    #[test]
    fn unity_scene_build() {
        counts_as_work(&["unity_scene_build"]);
    }

    #[test]
    fn file_delete_directory() {
        counts_as_work(&["file_delete_directory"]);
    }
}

mod shell_reads_are_not_edits_aut_13 {
    use super::*;

    fn snapshot(state: &AgentState) -> BehavioralSnapshot {
        build_behavioral_snapshot(&BuildBehavioralSnapshotParams {
            prompt: &js("Fix the board"),
            state,
            touched_file_count: 0.0,
            consecutive_text_only_gates: 0.0,
            task_started_at_ms: sb_rt::date_now() - 60.0 * 60_000.0,
            draft_excerpt: &js(""),
        })
        .unwrap()
    }

    fn contradiction(state: &AgentState, snapshot: &BehavioralSnapshot) -> Option<String> {
        let steps: Vec<(&str, bool)> = state
            .step_results
            .iter()
            .map(|s| (s.tool_name.as_str(), s.success))
            .collect();
        stuck_verdict_contradicted_by(
            snapshot.time_since_last_mutation_ms,
            snapshot.mutation_step_count,
            &steps,
        )
    }

    #[test]
    fn six_successful_shell_exec_reads_do_not_veto_a_stuck_verdict() {
        let shell_loop = state(&["shell_exec"; 6]);
        let snapshot = snapshot(&shell_loop);
        assert_eq!(snapshot.mutation_step_count, 0);
        assert_eq!(contradiction(&shell_loop, &snapshot), None);
    }

    #[test]
    fn guard_a_real_edit_still_vetoes_it() {
        let edited = state(&["shell_exec", "file_edit"]);
        let snapshot = snapshot(&edited);
        let why = contradiction(&edited, &snapshot).unwrap_or_default();
        assert!(why.contains("file_edit"), "{why}");
    }
}

mod every_way_a_script_changes_arms_the_compile_gate_aut_16 {
    use super::*;

    fn tracked(tool: &str, input: &str) -> SelfVerification {
        let ok = ToolResult {
            tool_call_id: "t".to_owned(),
            content: js("done"),
            is_error: Some(false),
            metadata: None,
        };
        let mut verifier = SelfVerification::new();
        verifier.track(tool, &object(input), &ok).unwrap();
        verifier
    }

    fn shell(command: &str) -> bool {
        let mut input = sb_js::json::Object::new();
        input.insert("command", sb_js::json::Value::from(command));
        let text = sb_js::json::stringify(&sb_js::json::Value::Object(input)).unwrap();
        tracked("shell_exec", &text).needs_verification()
    }

    #[test]
    fn a_rename_of_a_cs_to_b_cs() {
        let verifier = tracked(
            "file_rename",
            r#"{"old_path":"Assets/Scripts/A.cs","new_path":"Assets/Scripts/B.cs"}"#,
        );
        assert!(verifier.needs_verification());
        assert_eq!(
            verifier.get_state().pending_files,
            ["Assets/Scripts/A.cs", "Assets/Scripts/B.cs"]
        );
    }

    #[test]
    fn a_deleted_folder_of_scripts_under_assets() {
        let scripts = tracked(
            "file_delete_directory",
            r#"{"path":"Assets/Scripts/Legacy"}"#,
        );
        assert!(scripts.needs_verification());
        // …but clearing a build-output folder compiles nothing.
        let output = tracked("file_delete_directory", r#"{"path":"Temp/Bee"}"#);
        assert!(!output.needs_verification());
    }

    #[test]
    fn a_shell_edit_sed_i_s_foo_bar_assets_scripts_player_cs() {
        assert!(shell("sed -i 's/Foo/Bar/' Assets/Scripts/Player.cs"));
    }

    #[test]
    fn a_shell_edit_mv_assets_scripts_a_cs_assets_scripts_b_cs() {
        assert!(shell("mv Assets/Scripts/A.cs Assets/Scripts/B.cs"));
    }

    #[test]
    fn a_shell_edit_printf_x_assets_scripts_gen_cs() {
        assert!(shell("printf 'x' > Assets/Scripts/Gen.cs"));
    }

    #[test]
    fn not_a_shell_read_cat_assets_scripts_player_cs() {
        assert!(!shell("cat Assets/Scripts/Player.cs"));
    }

    #[test]
    fn not_a_shell_read_sed_n_1_20p_assets_scripts_player_cs() {
        assert!(!shell("sed -n '1,20p' Assets/Scripts/Player.cs"));
    }

    #[test]
    fn not_a_shell_read_git_status() {
        assert!(!shell("git status"));
    }

    #[test]
    fn the_planner_counts_a_batchs_writes_as_mutations() {
        let mut planner = TaskPlanner::new(TaskPlannerOptions {
            iteration_budget: Some(50.0),
            build_tool_name: None,
        });
        run_call(
            &mut planner,
            &mut Nothing,
            "b",
            "batch_execute",
            object(
                r#"{"operations":[{"tool":"file_write","input":{"path":"Assets/A.cs","content":"x"}}]}"#,
            ),
            r#"{"results":[{"success":true,"content":"written"}]}"#,
            None,
        );
        assert_eq!(planner.get_state().mutations_since_verify, 1);
    }
}
