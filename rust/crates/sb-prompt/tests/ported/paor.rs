//! `paor-prompts.test.ts` and `unified-agent-loop.test.ts`

use sb_contracts::agents::agent_state::{
    AgentPhase, AgentState, StepResult, create_initial_state, transition_phase,
};
use sb_js::JsString;
use sb_prompt::agents::paor_prompts;

fn s(text: &str) -> JsString {
    text.into()
}

fn state() -> AgentState {
    AgentState {
        phase: AgentPhase::Reflecting,
        task_description: s("Fix the login bug"),
        iteration: 1.0,
        plan: None,
        step_results: Vec::new(),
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

fn step(tool: &str, success: bool, summary: &str) -> StepResult {
    StepResult {
        tool_name: tool.to_owned(),
        success,
        summary: s(summary),
        timestamp: sb_rt::date_now(),
        error_category: None,
        input_signature: None,
        target_path: None,
        command: None,
    }
}

fn planning(task: &str, insights: Option<&[&str]>, goals: bool) -> String {
    let insights: Option<Vec<JsString>> = insights.map(|i| i.iter().map(|t| s(t)).collect());
    paor_prompts::build_planning_prompt(&s(task), insights.as_deref(), goals)
        .unwrap()
        .to_string_lossy()
}

fn reflection(state: &AgentState) -> String {
    paor_prompts::build_reflection_prompt(state, None).to_string_lossy()
}

fn replanning(state: &AgentState) -> String {
    paor_prompts::build_replanning_prompt(state).to_string_lossy()
}

fn execution(state: &AgentState) -> String {
    paor_prompts::build_execution_context(state).to_string_lossy()
}

fn found(text: &str, expected: &str) {
    assert!(text.contains(expected), "{expected:?} is not in {text}");
}

fn missing(text: &str, unexpected: &str) {
    assert!(!text.contains(unexpected), "{unexpected:?} is in {text}");
}

mod build_planning_prompt {
    use super::*;

    #[test]
    fn includes_task_description_and_plan_keyword() {
        let result = planning("Create a user service", None, false);
        found(&result, "Create a user service");
        found(&sb_js::to_upper_case(&result), "PLAN");
    }

    #[test]
    fn includes_learned_insights_when_provided_and_non_empty() {
        let insights = ["Always validate input", "Use transactions for DB writes"];
        let result = planning("Build API", Some(&insights), false);
        found(&result, "Learned Patterns");
        found(&result, insights[0]);
        found(&result, insights[1]);
    }

    #[test]
    fn excludes_insights_section_when_array_is_empty() {
        missing(&planning("Build API", Some(&[]), false), "Learned Patterns");
    }

    #[test]
    fn excludes_insights_section_when_undefined() {
        missing(&planning("Build API", None, false), "Learned Patterns");
    }

    #[test]
    fn adds_an_exact_target_execution_priority_section_when_the_prompt_names_paths() {
        let result = planning(
            "Temp altında `strada_autonomy_smoke.txt` oluştur, oku ve sil",
            None,
            false,
        );
        for expected in [
            "## Execution Priority",
            "The user named explicit targets:",
            "Temp",
            "strada_autonomy_smoke.txt",
            "Do not reinterpret project paths like `Temp/...` as absolute OS paths like `/tmp/...`",
        ] {
            found(&result, expected);
        }
    }
}

mod build_reflection_prompt {
    use super::*;

    #[test]
    fn includes_step_results_with_ok_fail_status() {
        let mut state = state();
        state.step_results = vec![
            step("file_read", true, "Read config"),
            step("shell_exec", false, "Build failed"),
        ];
        let result = reflection(&state);
        for expected in ["file_read", "OK", "shell_exec", "FAIL"] {
            found(&result, expected);
        }
    }

    #[test]
    fn shows_only_last_5_step_results_when_more_exist() {
        let mut state = state();
        state.step_results = (0..8)
            .map(|i| step(&format!("tool_{i}"), true, &format!("Step {i}")))
            .collect();
        let result = reflection(&state);
        found(&result, "tool_7");
        found(&result, "tool_3");
        missing(&result, "tool_2");
    }

    #[test]
    fn shows_success_failure_counts() {
        let mut state = state();
        state.step_results = vec![
            step("a", true, "ok"),
            step("b", true, "ok"),
            step("c", false, "err"),
        ];
        let result = reflection(&state);
        assert!(crate::small::matches(&result, "2.*success", "i"));
        assert!(crate::small::matches(&result, "1.*fail", "i"));
    }

    #[test]
    fn adds_warning_when_consecutive_errors_is_3_or_more() {
        let mut state = state();
        state.consecutive_errors = 3.0;
        found(&sb_js::to_upper_case(&reflection(&state)), "WARNING");
    }

    #[test]
    fn does_not_add_warning_when_consecutive_errors_is_below_3() {
        let mut state = state();
        state.consecutive_errors = 1.0;
        missing(&sb_js::to_upper_case(&reflection(&state)), "WARNING");
    }

    #[test]
    fn includes_provider_health_section_when_context_is_provided() {
        let health = s("3 failure(s), 75% failure rate, 3 consecutive");
        let result =
            paor_prompts::build_reflection_prompt(&state(), Some(&health)).to_string_lossy();
        found(&result, "PROVIDER HEALTH");
        found(&result, "3 failure(s), 75% failure rate");
        found(&result, "simplifying your approach");
    }

    #[test]
    fn omits_provider_health_section_when_context_is_undefined() {
        missing(&reflection(&state()), "PROVIDER HEALTH");
    }

    #[test]
    fn lists_failed_approaches_as_do_not_repeat() {
        let mut state = state();
        state.failed_approaches = vec![s("brute force"), s("regex parsing")];
        let result = reflection(&state);
        found(&result, "brute force");
        found(&result, "regex parsing");
        found(&sb_js::to_upper_case(&result), "NOT");
    }

    #[test]
    fn asks_llm_to_respond_with_continue_replan_or_done() {
        let result = reflection(&state());
        for expected in ["CONTINUE", "REPLAN", "DONE"] {
            found(&result, expected);
        }
    }
}

mod build_replanning_prompt {
    use super::*;

    #[test]
    fn shows_original_plan_if_it_exists() {
        let mut state = state();
        state.plan = Some(s("1. Read file\n2. Parse data\n3. Write output"));
        let result = replanning(&state);
        found(&result, "1. Read file");
        found(&result, "2. Parse data");
    }

    #[test]
    fn lists_failed_approaches() {
        let mut state = state();
        state.failed_approaches = vec![s("regex approach"), s("brute force scan")];
        let result = replanning(&state);
        found(&result, "regex approach");
        found(&result, "brute force scan");
    }

    #[test]
    fn shows_last_reflection() {
        let mut state = state();
        state.last_reflection = Some(s("The build keeps failing due to missing types"));
        found(
            &replanning(&state),
            "The build keeps failing due to missing types",
        );
    }

    #[test]
    fn asks_for_fundamentally_different_approach() {
        found(&sb_js::to_lower_case(&replanning(&state())), "different");
    }
}

mod build_execution_context {
    use super::*;

    #[test]
    fn returns_empty_string_when_plan_is_null() {
        assert_eq!(execution(&state()), "");
    }

    #[test]
    fn includes_plan_text_and_iteration_number_when_plan_exists() {
        let mut state = state();
        state.plan = Some(s("1. Read config\n2. Apply changes"));
        state.iteration = 3.0;
        let result = execution(&state);
        found(&result, "1. Read config");
        found(&result, "2. Apply changes");
        found(&result, "3");
    }
}

mod build_planning_prompt_goal_classification {
    use super::*;

    #[test]
    fn includes_goal_classification_section_when_enabled() {
        let result = planning("Build a REST API", None, true);
        for expected in ["Goal Classification", "goal", "isGoal"] {
            found(&result, expected);
        }
    }

    #[test]
    fn does_not_include_goal_classification_when_disabled() {
        missing(
            &planning("Build a REST API", None, false),
            "Goal Classification",
        );
    }

    #[test]
    fn does_not_include_goal_classification_when_options_is_undefined() {
        missing(
            &planning("Build a REST API", None, false),
            "Goal Classification",
        );
    }

    #[test]
    fn includes_both_learned_insights_and_goal_classification() {
        let insights = ["Use TypeScript strictly", "Always add error handling"];
        let result = planning("Build API", Some(&insights), true);
        for expected in [
            "Learned Patterns",
            "Use TypeScript strictly",
            "Goal Classification",
            "isGoal",
        ] {
            found(&result, expected);
        }
    }
}

mod background_task_paor_integration {
    use super::*;

    fn to(state: &AgentState, phase: AgentPhase) -> AgentState {
        transition_phase(state, phase).unwrap()
    }

    fn new(task: &str) -> AgentState {
        create_initial_state(s(task))
    }

    #[test]
    fn background_tasks_should_start_in_planning_phase() {
        let state = new("background: build the project");
        assert_eq!(state.phase, AgentPhase::Planning);
        assert_eq!(state.task_description, s("background: build the project"));
    }

    #[test]
    fn should_transition_through_full_paor_lifecycle() {
        let mut state = new("run tests and fix failures");
        assert_eq!(state.phase, AgentPhase::Planning);
        for phase in [
            AgentPhase::Executing,
            AgentPhase::Reflecting,
            AgentPhase::Executing,
            AgentPhase::Complete,
        ] {
            state = to(&state, phase);
            assert_eq!(state.phase, phase);
        }
    }

    #[test]
    fn should_support_replanning_cycle() {
        let mut state = new("refactor module");
        for phase in [
            AgentPhase::Executing,
            AgentPhase::Reflecting,
            AgentPhase::Replanning,
            AgentPhase::Executing,
        ] {
            state = to(&state, phase);
            assert_eq!(state.phase, phase);
        }
    }

    #[test]
    fn should_accumulate_step_results_correctly() {
        let mut state = to(&new("multi-step task"), AgentPhase::Executing);
        state
            .step_results
            .push(step("read_file", true, "Read config.ts"));
        state.iteration += 1.0;
        state
            .step_results
            .push(step("edit_file", false, "Permission denied"));
        state.iteration += 1.0;
        state.consecutive_errors += 1.0;

        assert_eq!(state.step_results.len(), 2);
        assert_eq!(state.iteration, 2.0);
        assert_eq!(state.consecutive_errors, 1.0);
        assert!(state.step_results[0].success);
        assert!(!state.step_results[1].success);
    }

    #[test]
    fn should_track_failed_approaches_across_replanning_cycles() {
        let mut state = new("complex task");
        state.plan = Some(s("Approach A: use direct file access"));
        state = to(&state, AgentPhase::Executing);
        state = to(&state, AgentPhase::Reflecting);
        let plan = state.plan.clone().unwrap_or_default();
        state.failed_approaches.push(plan);
        state.last_reflection = Some(s("Direct access failed, need different strategy"));
        state.reflection_count += 1.0;
        state = to(&state, AgentPhase::Replanning);

        assert_eq!(state.failed_approaches.len(), 1);
        found(&state.failed_approaches[0].to_string_lossy(), "Approach A");

        state.plan = Some(s("Approach B: use API"));
        state = to(&state, AgentPhase::Executing);
        found(&state.plan.unwrap().to_string_lossy(), "Approach B");
    }

    #[test]
    fn should_build_planning_prompt_with_learned_insights() {
        let prompt = planning(
            "Build and test the project",
            Some(&[
                "Always run build before test",
                "Check for missing imports first",
            ]),
            false,
        );
        for expected in [
            "PLAN Phase",
            "Build and test the project",
            "Always run build before test",
            "Check for missing imports first",
        ] {
            found(&prompt, expected);
        }
        missing(&prompt, "Goal Classification");
    }

    #[test]
    fn should_build_reflection_prompt_with_step_results() {
        let mut state = to(&new("test task"), AgentPhase::Executing);
        state.step_results = vec![
            step("dotnet_build", true, "Build succeeded"),
            step("dotnet_test", false, "3 tests failed"),
        ];
        state.consecutive_errors = 1.0;
        let prompt = reflection(&to(&state, AgentPhase::Reflecting));
        for expected in [
            "Reflection Phase",
            "[OK] dotnet_build",
            "[FAIL] dotnet_test",
            "1 success, 1 failures",
            "CONTINUE",
            "REPLAN",
            "DONE",
        ] {
            found(&prompt, expected);
        }
    }

    #[test]
    fn should_build_replanning_prompt_with_failed_approaches() {
        let mut state = state();
        state.phase = AgentPhase::Replanning;
        state.task_description = s("fix build errors");
        state.iteration = 5.0;
        state.plan = Some(s("Original: fix types first"));
        state.failed_approaches = vec![s("Tried fixing types but more appeared")];
        state.reflection_count = 1.0;
        state.last_reflection = Some(s("Types keep cascading, need different approach"));
        state.consecutive_errors = 3.0;
        let prompt = replanning(&state);
        for expected in [
            "Replanning Phase",
            "Original: fix types first",
            "Tried fixing types but more appeared",
            "Types keep cascading",
            "fundamentally different plan",
        ] {
            found(&prompt, expected);
        }
    }

    #[test]
    fn should_build_execution_context_with_plan() {
        let mut state = state();
        state.phase = AgentPhase::Executing;
        state.iteration = 3.0;
        state.plan = Some(s("1. Read file\n2. Edit file\n3. Build"));
        let context = execution(&state);
        found(&context, "Current Plan");
        found(&context, "1. Read file");
        found(&context, "Current iteration: 3");
    }

    #[test]
    fn should_return_empty_string_for_execution_context_without_plan() {
        let mut state = state();
        state.phase = AgentPhase::Executing;
        assert_eq!(execution(&state), "");
    }

    #[test]
    fn should_trigger_reflection_after_reflect_interval_steps() {
        let mut state = to(&new("task"), AgentPhase::Executing);
        for i in 0..3 {
            state
                .step_results
                .push(step(&format!("tool_{i}"), true, "ok"));
            state.iteration += 1.0;
        }
        assert!(!state.step_results.is_empty() && state.step_results.len().is_multiple_of(3));
    }

    #[test]
    fn should_trigger_reflection_on_error() {
        let mut state = to(&new("task"), AgentPhase::Executing);
        state
            .step_results
            .push(step("dotnet_build", false, "Build failed"));
        state.iteration += 1.0;
        state.consecutive_errors = 1.0;
        assert!(state.step_results.iter().any(|r| !r.success));
    }

    #[test]
    fn should_warn_about_consecutive_errors_in_reflection_prompt() {
        let mut state = state();
        state.iteration = 5.0;
        state.plan = Some(s("Build project"));
        state.step_results = ["Error 1", "Error 2", "Error 3"]
            .map(|e| step("dotnet_build", false, e))
            .to_vec();
        state.consecutive_errors = 3.0;
        let prompt = reflection(&state);
        found(&prompt, "WARNING");
        found(&prompt, "3 consecutive errors");
    }
}
