//! `interactive-terminal-failure.test.ts`.
#![allow(clippy::unwrap_used)]

mod w7t2_end_turn_support;

use std::rc::Rc;

use sb_contracts::agent_core::routing::routing_types::PhaseOutcomeStatus;
use sb_contracts::agents::agent_state::{
    AgentPhase, AgentState, create_initial_state, transition_phase,
};
use sb_contracts::agents::providers::provider_core_interface::{ProviderResponse, StopReason};
use sb_turn::agents::orchestrator_end_turn_handler::*;
use sb_turn::agents::orchestrator_reflection_handler::types::*;
use sb_turn::agents::orchestrator_reflection_handler::*;
use sb_turn::agents::test_hooks::{self, Hooks};
use w7t2_end_turn_support::*;

const BLOCKER: &str = "I could not finish: the deployment requires approval from an account owner. \
                       Please grant access and I will retry.";
const TERMINAL: &str = "I could not finish: the deployment requires approval from an account \
                        owner. Please grant access, then rerun the deploy.";

fn core(response: &str) -> Fixture {
    let mut f = fixture("deploy the build", Some(response), task(UNLISTED));
    f.core.chat_id = "c".to_owned();
    f.core.identity_key = "u".to_owned();
    f.core.intervention_deps = Rc::new(Deps { strict: true });
    f.interactive.progress_assessment_enabled = Some(false);
    f
}

async fn end_turn(f: Fixture) -> LoopAction {
    let ctx = InteractiveEndTurnContext {
        core: f.core,
        interactive: f.interactive,
        default_language: "en".to_owned(),
        profile_language: None,
    };
    sb_rt::start(handle_interactive_end_turn(
        create_initial_state(js("deploy the build")),
        ctx,
    ))
    .await
    .unwrap()
}

fn reflecting() -> AgentState {
    let state = create_initial_state(js("deploy the build"));
    let state = transition_phase(&state, AgentPhase::Executing).unwrap();
    transition_phase(&state, AgentPhase::Reflecting).unwrap()
}

fn context(f: Fixture) -> InteractiveReflectionContext {
    InteractiveReflectionContext {
        core: f.core,
        interactive: f.interactive,
    }
}

async fn reflection_continue() -> (LoopAction, Records) {
    let f = core(TERMINAL);
    let records = Rc::clone(&f.records);
    let response = ProviderResponse {
        text: js(TERMINAL),
        tool_calls: Vec::new(),
        stop_reason: StopReason::EndTurn,
        usage: None,
        served_by: None,
        meta: None,
        auxiliary_usage: None,
    };
    let result = sb_rt::start(handle_interactive_reflection_continue(
        reflecting(),
        context(f),
        response,
    ))
    .await
    .unwrap();
    (result, records)
}

#[test]
fn end_turn_settles_as_failed_with_the_blocker_as_the_visible_text() {
    world(async {
        let (text, status, _) = done(&end_turn(core(BLOCKER)).await).expect("expected done");
        assert!(text.contains("requires approval"), "{text}");
        assert_eq!(status, Some(ActionStatus::Failed));
    });
}

#[test]
fn end_turn_records_the_phase_as_failed_not_approved() {
    world(async {
        let f = core(BLOCKER);
        let records = Rc::clone(&f.records);
        end_turn(f).await;
        assert!(statuses(&records).contains(&PhaseOutcomeStatus::Failed));
        assert!(!statuses(&records).contains(&PhaseOutcomeStatus::Approved));
    });
}

#[test]
fn reflection_done_settles_as_failed_not_approved() {
    world(async {
        let f = core(BLOCKER);
        let records = Rc::clone(&f.records);
        let result = sb_rt::start(handle_interactive_reflection_done(reflecting(), context(f)))
            .await
            .unwrap();
        let (_, status, _) = done(&result).expect("expected done");
        assert_eq!(status, Some(ActionStatus::Failed));
        assert!(!statuses(&records).contains(&PhaseOutcomeStatus::Approved));
    });
}

#[test]
fn reflection_continue_settles_as_failed_with_the_blocker_as_the_visible_text() {
    world(async {
        let (result, records) = reflection_continue().await;
        let (text, status, _) = done(&result).expect("expected done");
        assert_eq!(status, Some(ActionStatus::Failed));
        assert!(text.contains("requires approval"), "{text}");
        assert!(statuses(&records).contains(&PhaseOutcomeStatus::Failed));
    });
}

#[test]
fn reflection_continue_still_answers_the_turn_when_the_boundary_surfaces_no_text() {
    world(async {
        let mut hooks = Hooks::default();
        visible_draft_once(
            &mut hooks,
            boundary(
                kind_of("terminal_failure"),
                None,
                "nothing surfaceable",
                None,
            ),
        );
        test_hooks::set(hooks);

        let (result, _) = reflection_continue().await;

        let (text, status, _) = done(&result).expect("expected done");
        assert_ne!(text.trim(), "");
        assert_eq!(status, Some(ActionStatus::Failed));
    });
}
