//! `src/agents/terminal-failure-after-synthesis.test.ts`.
//!
//! The original's task type `code_generation` names no type the gates know; here it is
//! `Planning`, which no work gate asks about either. `criticality: "normal"` is `Medium`.

#![allow(clippy::unwrap_used)]

mod w7t2_reflection_common;

use std::rc::Rc;

use sb_contracts::agent_core::routing::routing_types::{TaskComplexity, TaskType};
use sb_contracts::agents::agent_state::create_initial_state;
use sb_turn::agents::orchestrator_end_turn_handler::{BgEndTurnContext, handle_bg_end_turn};
use sb_turn::agents::orchestrator_reflection_handler::*;
use sb_turn::agents::orchestrator_supervisor_routing::SupervisorRole;
use w7t2_reflection_common::*;

/// Head carries no external-dependency word; the boundary truncates at the numbered list.
const RAW_DRAFT: &str = "Unity build did not run: the editor returned a licence check error and I \
                         stopped there.\n1. Tried the batchmode build twice\n2. Checked the editor \
                         log";

/// What synthesis makes of it: fronted, user-actionable, external dependency.
const SYNTHESIZED: &str =
    "The Unity licence has expired. Please sign in to your Unity account and re-run the build.";

fn contexts(seen: &Rc<Seen>) -> (HandlerCore, BgHandlerContext) {
    let deps = Deps {
        synth: Some(SYNTHESIZED),
        ..Deps::default()
    };
    let mut core = core(
        "build the game",
        Some(RAW_DRAFT),
        strategy(TaskType::Planning, TaskComplexity::Moderate, "p", "m"),
        assignment(SupervisorRole::Executor, "p", "m"),
        Rc::new(deps),
        seen,
    );
    core.chat_id = "c".to_owned();
    core.identity_key = "u".to_owned();
    let bg = BgHandlerContext {
        system_prompt: js("s"),
        ..bg("T", 0.0, Some(SYNTHESIZED), seen)
    };
    (core, bg)
}

/// The assertions both routes share; the first is the premise that synthesis ran.
fn assert_settled_failed(result: LoopAction, seen: &Seen) {
    assert!(!seen.synthesized.borrow().is_empty());
    let LoopAction::Done {
        visible_text,
        status,
        ..
    } = result
    else {
        panic!("expected done, got {result:?}");
    };
    let text = visible_text.to_string_lossy();
    assert!(text.contains("sign in to your Unity account"), "{text}");
    assert_eq!(status, Some(ActionStatus::Failed));
    assert!(!seen.statuses().contains(&"approved"));
}

#[test]
fn background_end_turn_settles_the_run_as_failed_not_approved() {
    run(async {
        let seen = Rc::new(Seen::default());
        let (core, bg) = contexts(&seen);
        let ctx = BgEndTurnContext {
            core,
            bg,
            task_classification: None,
            daemon_mode: None,
        };
        let result = handle_bg_end_turn(create_initial_state(js("")), ctx)
            .await
            .unwrap();
        assert_settled_failed(result, &seen);
    });
}

#[test]
fn background_reflection_done_settles_the_run_as_failed_not_approved() {
    run(async {
        let seen = Rc::new(Seen::default());
        let (core, bg) = contexts(&seen);
        let ctx = BgReflectionContext { core, bg };
        let result = handle_bg_reflection_done(reflecting("build the game"), ctx)
            .await
            .unwrap();
        assert_settled_failed(result, &seen);
    });
}
