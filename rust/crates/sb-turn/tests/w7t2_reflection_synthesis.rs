//! `src/agents/synthesis-had-tools.test.ts`.

#![allow(clippy::unwrap_used)]

mod w7t2_reflection_common;

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::agent_core::routing::routing_types::{
    TaskClassification, TaskComplexity, TaskCriticality, TaskType,
};
use sb_contracts::agents::agent_state::{AgentState, StepResult, create_initial_state};
use sb_turn::agents::orchestrator_end_turn_handler::should_synthesize;
use sb_turn::agents::orchestrator_intervention_pipeline::{
    VisibleDraftParams, resolve_visible_draft_decision,
};
use sb_verify::agents::autonomy::self_verification::SelfVerification;
use w7t2_reflection_common::*;

const CLEAN_DRAFT: &str = "STEP 63/63 file_read src/kiln/glaze-timer.ts -> ok. The glaze timer \
                           stops before the firing ends.";

fn long_run_state(tool_calls: usize) -> AgentState {
    let mut state = create_initial_state(js("what is failing?"));
    state.iteration = tool_calls as f64;
    state.step_results = (0..tool_calls.min(50))
        .map(|i| StepResult {
            tool_name: "file_read".to_owned(),
            success: true,
            summary: js(&format!("read {i}")),
            timestamp: 0.0,
            error_category: None,
            input_signature: None,
            target_path: None,
            command: None,
        })
        .collect();
    state
}

/// The original's task has no criticality.
fn simple() -> TaskClassification {
    TaskClassification {
        r#type: TaskType::SimpleQuestion,
        complexity: TaskComplexity::Simple,
        criticality: TaskCriticality::Medium,
    }
}

fn synthesizes(draft: &str, state: &AgentState) -> bool {
    should_synthesize(&js(draft), state, Some(simple())).unwrap()
}

#[test]
fn synthesizes_after_the_50_step_window_is_full() {
    assert!(synthesizes(CLEAN_DRAFT, &long_run_state(50)), "50 calls");
    assert!(synthesizes(CLEAN_DRAFT, &long_run_state(51)), "51 calls");
    assert!(synthesizes(CLEAN_DRAFT, &long_run_state(63)), "63 calls");
}

#[test]
fn still_bypasses_synthesis_for_a_clean_direct_answer_with_no_tool_use() {
    assert!(!synthesizes(
        "The glaze timer stops before the firing ends.",
        &long_run_state(0)
    ));
}

#[test]
fn the_interactive_decision_synthesizes_a_tool_using_runs_draft_after_50_tool_calls_too() {
    run(async {
        let deps = Rc::new(Deps {
            synth_prefix: "synthesized: ",
            ..Deps::default()
        });
        let mut strategy = strategy(TaskType::SimpleQuestion, TaskComplexity::Simple, "p", "m");
        strategy.task = simple();
        resolve_visible_draft_decision(
            VisibleDraftParams {
                chat_id: "c".to_owned(),
                identity_key: "u".to_owned(),
                prompt: js("what is failing?"),
                draft: js(CLEAN_DRAFT),
                agent_state: long_run_state(63),
                strategy,
                system_prompt: js("s"),
                self_verification: Rc::new(RefCell::new(SelfVerification::new())),
                task_started_at_ms: sb_rt::date_now(),
                available_tool_names: Vec::new(),
                terminal_failure_reported: false,
                usage_handler: None,
            },
            Rc::clone(&deps) as _,
        )
        .await
        .unwrap();
        assert_eq!(
            deps.synthesized.borrow().len(),
            1,
            "raw draft surfaced without synthesis"
        );
    });
}
