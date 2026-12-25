//! `src/agents/agent-state.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_contracts::agents::agent_state::{AgentPhase as P, AgentState, can_transition};
use sb_contracts::agents::agent_state::{create_initial_state, transition_phase};

fn initial() -> AgentState {
    create_initial_state("test task".into())
}

macro_rules! case {
    ($name:ident, $body:expr) => {
        #[test]
        fn $name() {
            $body
        }
    };
}

case!(
    should_set_phase_to_planning,
    assert_eq!(initial().phase, P::Planning)
);
case!(
    should_store_the_task_description,
    assert_eq!(
        create_initial_state("build a widget".into()).task_description,
        "build a widget"
    )
);
case!(
    should_set_iteration_to_0,
    assert_eq!(initial().iteration, 0.0)
);
case!(should_set_plan_to_null, assert_eq!(initial().plan, None));
case!(
    should_set_empty_step_results,
    assert!(initial().step_results.is_empty())
);
case!(
    should_set_empty_failed_approaches,
    assert!(initial().failed_approaches.is_empty())
);
case!(
    should_set_reflection_count_to_0,
    assert_eq!(initial().reflection_count, 0.0)
);
case!(
    should_set_last_reflection_to_null,
    assert_eq!(initial().last_reflection, None)
);
case!(
    should_set_consecutive_errors_to_0,
    assert_eq!(initial().consecutive_errors, 0.0)
);
case!(
    should_set_empty_learned_insights,
    assert!(initial().learned_insights.is_empty())
);

case!(
    should_allow_planning_executing,
    assert!(can_transition(P::Planning, P::Executing))
);
case!(
    should_allow_planning_failed,
    assert!(can_transition(P::Planning, P::Failed))
);
case!(
    should_allow_executing_reflecting,
    assert!(can_transition(P::Executing, P::Reflecting))
);
case!(
    should_allow_executing_complete,
    assert!(can_transition(P::Executing, P::Complete))
);
case!(
    should_allow_executing_failed,
    assert!(can_transition(P::Executing, P::Failed))
);
case!(
    should_allow_reflecting_executing,
    assert!(can_transition(P::Reflecting, P::Executing))
);
case!(
    should_allow_reflecting_replanning,
    assert!(can_transition(P::Reflecting, P::Replanning))
);
case!(
    should_allow_reflecting_complete,
    assert!(can_transition(P::Reflecting, P::Complete))
);
case!(
    should_allow_reflecting_failed,
    assert!(can_transition(P::Reflecting, P::Failed))
);
case!(
    should_allow_replanning_executing,
    assert!(can_transition(P::Replanning, P::Executing))
);
case!(
    should_allow_replanning_failed,
    assert!(can_transition(P::Replanning, P::Failed))
);
case!(
    should_allow_replanning_replanning_idempotent_re_replan,
    assert!(can_transition(P::Replanning, P::Replanning))
);
case!(
    should_reject_planning_reflecting,
    assert!(!can_transition(P::Planning, P::Reflecting))
);
case!(
    should_reject_planning_complete,
    assert!(!can_transition(P::Planning, P::Complete))
);
case!(
    should_allow_planning_replanning,
    assert!(can_transition(P::Planning, P::Replanning))
);

#[test]
fn should_reject_complete_any_phase() {
    for &phase in P::ALL {
        assert!(!can_transition(P::Complete, phase));
    }
}

#[test]
fn should_reject_failed_any_phase() {
    for &phase in P::ALL {
        assert!(!can_transition(P::Failed, phase));
    }
}

case!(
    should_reject_executing_planning,
    assert!(!can_transition(P::Executing, P::Planning))
);
case!(
    should_reject_reflecting_planning,
    assert!(!can_transition(P::Reflecting, P::Planning))
);

#[test]
fn should_reject_self_transitions_except_the_replanning_idempotent_self_edge() {
    assert!(!can_transition(P::Planning, P::Planning));
    assert!(!can_transition(P::Executing, P::Executing));
    assert!(!can_transition(P::Reflecting, P::Reflecting));
}

#[test]
fn should_return_a_new_state_object_with_updated_phase() {
    let state = initial();
    let next = transition_phase(&state, P::Executing).unwrap();
    assert_eq!(next.phase, P::Executing);
    assert_ne!(next, state);
}

#[test]
fn should_preserve_all_other_fields() {
    let state = initial();
    let next = transition_phase(&state, P::Executing).unwrap();
    assert_eq!(
        next,
        AgentState {
            phase: P::Executing,
            ..state
        }
    );
}

#[test]
fn should_not_mutate_the_original_state() {
    let state = initial();
    transition_phase(&state, P::Executing).unwrap();
    assert_eq!(state.phase, P::Planning);
}

#[test]
fn should_allow_replanning_replanning_without_throwing_re_replan() {
    let replanning = transition_phase(&initial(), P::Replanning).unwrap();
    let again = transition_phase(&replanning, P::Replanning).unwrap();
    assert_eq!(again.phase, P::Replanning);
}

case!(
    should_throw_on_invalid_transition,
    assert!(transition_phase(&initial(), P::Reflecting).is_err())
);
case!(
    should_throw_with_descriptive_message_on_invalid_transition,
    assert_eq!(
        transition_phase(&initial(), P::Complete)
            .unwrap_err()
            .to_string(),
        "Invalid phase transition: planning -> complete"
    )
);

#[test]
fn should_throw_when_transitioning_from_terminal_state_complete() {
    let executing = transition_phase(&initial(), P::Executing).unwrap();
    let complete = transition_phase(&executing, P::Complete).unwrap();
    assert!(transition_phase(&complete, P::Executing).is_err());
}

#[test]
fn should_throw_when_transitioning_from_terminal_state_failed() {
    let failed = transition_phase(&initial(), P::Failed).unwrap();
    assert!(transition_phase(&failed, P::Planning).is_err());
}

#[test]
fn should_support_multi_step_valid_transition_chains() {
    let mut state = initial();
    for to in [
        P::Executing,
        P::Reflecting,
        P::Replanning,
        P::Executing,
        P::Complete,
    ] {
        state = transition_phase(&state, to).unwrap();
    }
    assert_eq!(state.phase, P::Complete);
}
