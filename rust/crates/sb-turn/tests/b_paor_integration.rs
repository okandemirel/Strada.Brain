//! `src/agents/paor-integration.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_contracts::agents::agent_state::{
    AgentPhase, AgentState, StepResult, can_transition, create_initial_state, transition_phase,
};
use sb_js::JsString;
use sb_prompt::agents::paor_prompts::{build_planning_prompt, build_reflection_prompt};
use sb_turn::agents::orchestrator_runtime_utils::{
    ReflectionDecision, parse_reflection_decision, validate_reflection_decision,
};

fn js(text: &str) -> JsString {
    JsString::from(text)
}

#[track_caller]
fn has(text: &str, needle: &str) {
    assert!(text.contains(needle), "missing {needle:?} in:\n{text}");
}

#[track_caller]
fn lacks(text: &str, needle: &str) {
    assert!(!text.contains(needle), "unwanted {needle:?} in:\n{text}");
}

fn make_state() -> AgentState {
    create_initial_state(js("integration test task"))
}

fn in_phase(phase: AgentPhase) -> AgentState {
    AgentState {
        phase,
        ..make_state()
    }
}

fn with_steps(steps: Vec<StepResult>) -> AgentState {
    AgentState {
        step_results: steps,
        ..make_state()
    }
}

fn reflecting_with(steps: Vec<StepResult>) -> AgentState {
    AgentState {
        phase: AgentPhase::Reflecting,
        ..with_steps(steps)
    }
}

fn step(tool: &str, success: bool, summary: &str) -> StepResult {
    StepResult {
        tool_name: tool.to_owned(),
        success,
        summary: js(summary),
        timestamp: 1.0,
        error_category: None,
        input_signature: None,
        target_path: None,
        command: None,
    }
}

#[track_caller]
fn walk(mut state: AgentState, phases: &[AgentPhase]) {
    for &phase in phases {
        state = transition_phase(&state, phase).unwrap();
        assert_eq!(state.phase, phase);
    }
}

mod full_paor_lifecycle {
    use super::*;

    #[test]
    fn starts_in_planning_and_transitions_through_to_complete() {
        let state = create_initial_state(js("implement feature X"));
        assert_eq!(state.phase, AgentPhase::Planning);
        walk(
            state,
            &[
                AgentPhase::Executing,
                AgentPhase::Reflecting,
                AgentPhase::Complete,
            ],
        );
    }

    #[test]
    fn preserves_immutable_state_fields_across_transitions() {
        let state = create_initial_state(js("preserve fields"));
        let next = transition_phase(&state, AgentPhase::Executing).unwrap();
        assert_eq!(next.task_description, js("preserve fields"));
        assert_eq!(next.iteration, 0.0);
        assert!(next.step_results.is_empty());
        assert_eq!(state.phase, AgentPhase::Planning);
    }
}

mod replan_cycle {
    use super::*;

    #[test]
    fn transitions_planning_executing_reflecting_replanning_executing() {
        walk(
            create_initial_state(js("refactor module")),
            &[
                AgentPhase::Executing,
                AgentPhase::Reflecting,
                AgentPhase::Replanning,
                AgentPhase::Executing,
            ],
        );
    }

    #[test]
    fn preserves_failed_approaches_and_plan_across_replanning() {
        let mut state = in_phase(AgentPhase::Reflecting);
        state.plan = Some(js("Approach A: brute force"));
        state.failed_approaches.push(state.plan.clone().unwrap());
        state = transition_phase(&state, AgentPhase::Replanning).unwrap();
        assert!(
            state
                .failed_approaches
                .contains(&js("Approach A: brute force"))
        );

        state.plan = Some(js("Approach B: indexed lookup"));
        state = transition_phase(&state, AgentPhase::Executing).unwrap();
        assert_eq!(state.plan, Some(js("Approach B: indexed lookup")));
        assert_eq!(state.failed_approaches.len(), 1);
    }
}

fn parse(text: &str) -> ReflectionDecision {
    parse_reflection_decision(Some(&js(text))).unwrap()
}

mod parse_reflection_decision_parsing {
    use super::*;

    #[test]
    fn returns_continue_for_null() {
        let got = parse_reflection_decision(None).unwrap();
        assert_eq!(got, ReflectionDecision::Continue);
    }

    #[test]
    fn returns_continue_for_undefined() {
        // `null` and `undefined` are both `None` here.
        let got = parse_reflection_decision(None).unwrap();
        assert_eq!(got, ReflectionDecision::Continue);
    }

    #[test]
    fn returns_continue_for_empty_string() {
        assert_eq!(parse(""), ReflectionDecision::Continue);
    }

    #[test]
    fn parses_done() {
        assert_eq!(
            parse("All tasks verified.\n**DONE**"),
            ReflectionDecision::Done
        );
    }

    #[test]
    fn parses_replan() {
        assert_eq!(
            parse("Build still failing.\n**REPLAN**"),
            ReflectionDecision::Replan
        );
    }

    #[test]
    fn parses_continue() {
        assert_eq!(
            parse("Progress made.\n**CONTINUE**"),
            ReflectionDecision::Continue
        );
    }

    #[test]
    fn parses_done_with_suggestions() {
        assert_eq!(
            parse("Done, consider adding tests.\n**DONE_WITH_SUGGESTIONS**"),
            ReflectionDecision::DoneWithSuggestions
        );
    }

    #[test]
    fn returns_continue_for_random_text_with_no_marker() {
        assert_eq!(
            parse("This is just some random analysis text."),
            ReflectionDecision::Continue
        );
    }

    #[test]
    fn falls_back_to_bare_last_line_done_without() {
        assert_eq!(parse("Analysis complete.\nDONE"), ReflectionDecision::Done);
    }

    #[test]
    fn falls_back_to_bare_last_line_replan_without() {
        assert_eq!(
            parse("Needs different strategy.\nREPLAN"),
            ReflectionDecision::Replan
        );
    }
}

mod consecutive_errors_reset_on_continue {
    use super::*;

    #[test]
    fn documents_current_behavior_consecutive_errors_resets_to_0_on_continue() {
        let mut state = in_phase(AgentPhase::Reflecting);
        state.consecutive_errors = 3.0;
        let decision = parse("Some progress.\n**CONTINUE**");
        assert_eq!(decision, ReflectionDecision::Continue);
        // Simulate the loop behavior: on CONTINUE, reset consecutiveErrors
        if decision == ReflectionDecision::Continue {
            state.consecutive_errors = 0.0;
        }
        assert_eq!(state.consecutive_errors, 0.0);
    }
}

mod invalid_transitions {
    use super::*;

    #[track_caller]
    fn refused(state: &AgentState, to: AgentPhase, message: &str) {
        let error = transition_phase(state, to).unwrap_err().to_string();
        has(&error, message);
    }

    #[test]
    fn can_transition_returns_false_for_planning_reflecting() {
        assert!(!can_transition(
            AgentPhase::Planning,
            AgentPhase::Reflecting
        ));
    }

    #[test]
    fn can_transition_returns_true_for_planning_replanning() {
        assert!(can_transition(AgentPhase::Planning, AgentPhase::Replanning));
    }

    #[test]
    fn can_transition_returns_false_for_executing_replanning() {
        assert!(!can_transition(
            AgentPhase::Executing,
            AgentPhase::Replanning
        ));
    }

    #[test]
    fn transition_phase_throws_for_invalid_transition() {
        refused(
            &create_initial_state(js("task")),
            AgentPhase::Reflecting,
            "Invalid phase transition: planning -> reflecting",
        );
    }

    #[test]
    fn transition_phase_throws_for_complete_any_transition() {
        refused(
            &in_phase(AgentPhase::Complete),
            AgentPhase::Executing,
            "Invalid phase transition",
        );
    }

    #[test]
    fn transition_phase_throws_for_failed_any_transition() {
        refused(
            &in_phase(AgentPhase::Failed),
            AgentPhase::Planning,
            "Invalid phase transition",
        );
    }
}

fn reflection(state: &AgentState) -> String {
    build_reflection_prompt(state, None).to_string_lossy()
}

mod build_reflection_prompt_content {
    use super::*;

    fn errors(count: f64) -> String {
        let mut state = in_phase(AgentPhase::Reflecting);
        state.consecutive_errors = count;
        reflection(&state)
    }

    #[test]
    fn contains_ok_and_fail_markers_for_step_results() {
        let prompt = reflection(&reflecting_with(vec![
            step("read_file", true, "Read config"),
            step("shell_exec", false, "Build error"),
        ]));
        has(&prompt, "[OK] read_file");
        has(&prompt, "[FAIL] shell_exec");
    }

    #[test]
    fn contains_warning_when_consecutive_errors_3() {
        let prompt = errors(3.0);
        has(&prompt, "WARNING");
        has(&prompt, "3 consecutive errors");
    }

    #[test]
    fn does_not_contain_warning_when_consecutive_errors_3() {
        lacks(&errors(2.0), "WARNING");
    }

    #[test]
    fn contains_failed_approaches_when_failed_approaches_is_non_empty() {
        let mut state = in_phase(AgentPhase::Reflecting);
        state.failed_approaches = vec![js("regex approach"), js("brute force scan")];
        let prompt = reflection(&state);
        has(&prompt, "Failed Approaches");
        has(&prompt, "regex approach");
        has(&prompt, "brute force scan");
    }

    #[test]
    fn reports_correct_success_failure_counts() {
        let prompt = reflection(&reflecting_with(vec![
            step("a", true, "ok"),
            step("b", true, "ok"),
            step("c", false, "err"),
            step("d", true, "ok"),
        ]));
        has(&prompt, "3 success, 1 failures");
    }
}

mod build_planning_prompt_content {
    use super::*;

    fn planning(task: &str, insights: Option<&[&str]>, goals: bool) -> String {
        let insights: Option<Vec<JsString>> = insights.map(|i| i.iter().map(|t| js(t)).collect());
        build_planning_prompt(&js(task), insights.as_deref(), goals)
            .unwrap()
            .to_string_lossy()
    }

    #[test]
    fn contains_plan_phase_header() {
        has(&planning("Build the project", None, false), "## PLAN Phase");
    }

    #[test]
    fn contains_learned_patterns_with_insights() {
        let insights = ["Always validate input", "Check null before access"];
        let prompt = planning("Build API", Some(&insights), false);
        has(&prompt, "### Learned Patterns");
        has(&prompt, insights[0]);
        has(&prompt, insights[1]);
    }

    #[test]
    fn omits_learned_patterns_when_insights_is_empty() {
        lacks(&planning("Build API", Some(&[]), false), "Learned Patterns");
    }

    #[test]
    fn contains_goal_classification_when_enabled() {
        has(
            &planning("Build API", None, true),
            "### Goal Classification",
        );
    }

    #[test]
    fn omits_goal_classification_when_not_enabled() {
        lacks(&planning("Build API", None, false), "Goal Classification");
    }
}

mod validate_reflection_decision_p1_evidence_based_override {
    use super::*;
    use ReflectionDecision::{Continue, Done, DoneWithSuggestions, Replan};
    use sb_turn::agents::orchestrator_runtime_utils::ValidatedDecision;

    fn validate(decision: ReflectionDecision, state: &AgentState) -> ValidatedDecision {
        validate_reflection_decision(decision, state).unwrap()
    }

    fn blocked(steps: Vec<StepResult>, loop_blocked: bool) -> AgentState {
        AgentState {
            loop_detection_blocked: loop_blocked,
            ..with_steps(steps)
        }
    }

    #[test]
    fn should_pass_through_non_done_decisions_unchanged() {
        let state = create_initial_state(js("test task"));
        assert_eq!(validate(Continue, &state).decision, Continue);
        assert_eq!(validate(Replan, &state).decision, Replan);
    }

    #[test]
    fn should_allow_done_when_all_recent_steps_succeeded() {
        let state = with_steps(vec![step("build", true, "ok"), step("test", true, "ok")]);
        assert_eq!(validate(Done, &state).decision, Done);
    }

    #[test]
    fn should_override_done_to_continue_when_recent_steps_have_failures() {
        let state = with_steps(vec![
            step("build", true, "ok"),
            step("test", false, "3 tests failed"),
        ]);
        let result = validate(Done, &state);
        assert_eq!(result.decision, Continue);
        has(&result.override_reason.unwrap(), "DONE overridden");
    }

    #[test]
    fn should_ignore_incidental_inspection_failures_when_later_evidence_is_otherwise_clean() {
        let state = with_steps(vec![
            step("list_directory", false, "Temp directory missing"),
            step("file_read", true, "Read fallback path"),
        ]);
        assert_eq!(validate(Done, &state).decision, Done);
    }

    #[test]
    fn should_override_done_with_suggestions_to_continue_on_failure() {
        let state = with_steps(vec![step("dotnet_build", false, "compile failed")]);
        assert_eq!(validate(DoneWithSuggestions, &state).decision, Continue);
    }

    #[test]
    fn should_allow_done_when_no_step_results_exist() {
        let state = create_initial_state(js("test task"));
        assert_eq!(validate(Done, &state).decision, Done);
    }

    #[test]
    fn should_respect_done_when_loop_detection_blocked_is_true_even_with_blocking_failures() {
        let state = blocked(vec![step("file_write", false, "permission denied")], true);
        let result = validate(Done, &state);
        assert_eq!(result.decision, Done);
        assert_eq!(result.override_reason, None);
    }

    #[test]
    fn should_respect_done_with_suggestions_when_loop_detection_blocked_is_true() {
        let state = blocked(vec![step("shell_test", false, "build failed")], true);
        let result = validate(DoneWithSuggestions, &state);
        assert_eq!(result.decision, DoneWithSuggestions);
        assert_eq!(result.override_reason, None);
    }

    #[test]
    fn should_still_override_done_when_loop_detection_blocked_is_false_with_failures() {
        let state = blocked(vec![step("file_write", false, "compile error")], false);
        let result = validate(Done, &state);
        assert_eq!(result.decision, Continue);
        assert!(result.override_reason.is_some());
    }
}

mod build_reflection_prompt_last_step_evidence_p1 {
    use super::*;

    #[test]
    fn includes_last_step_line_with_ok_status() {
        let prompt = reflection(&reflecting_with(vec![step(
            "build",
            true,
            "compiled successfully",
        )]));
        has(&prompt, "**Last step**: [OK] build: compiled successfully");
    }

    #[test]
    fn includes_last_step_line_with_fail_status() {
        let prompt = reflection(&reflecting_with(vec![
            step("build", true, "ok"),
            step("test", false, "3 tests failed"),
        ]));
        has(&prompt, "**Last step**: [FAIL] test: 3 tests failed");
    }

    #[test]
    fn omits_last_step_when_no_step_results_exist() {
        lacks(
            &reflection(&in_phase(AgentPhase::Reflecting)),
            "**Last step**",
        );
    }
}

mod terminal_states {
    use super::*;

    #[track_caller]
    fn none_from(from: AgentPhase, to: [AgentPhase; 5]) {
        for phase in to {
            assert!(!can_transition(from, phase), "{}", phase.as_str());
        }
    }

    #[test]
    fn complete_has_no_valid_transitions() {
        use AgentPhase::{Complete, Executing, Failed, Planning, Reflecting, Replanning};
        none_from(
            Complete,
            [Planning, Executing, Reflecting, Replanning, Failed],
        );
    }

    #[test]
    fn failed_has_no_valid_transitions() {
        use AgentPhase::{Complete, Executing, Failed, Planning, Reflecting, Replanning};
        none_from(
            Failed,
            [Planning, Executing, Reflecting, Replanning, Complete],
        );
    }
}
