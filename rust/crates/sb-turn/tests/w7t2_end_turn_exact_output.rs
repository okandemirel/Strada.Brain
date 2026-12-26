//! `end-turn-exact-output.test.ts`.
#![allow(clippy::unwrap_used)]

mod w7t2_end_turn_support;

use sb_contracts::agent_core::routing::routing_types::*;
use sb_contracts::agents::agent_state::create_initial_state;
use sb_turn::agents::orchestrator_clarification::ClarificationKind;
use sb_turn::agents::orchestrator_end_turn_handler::*;
use sb_turn::agents::test_hooks::{self, Hooks};
use std::cell::Cell;
use std::rc::Rc;
use w7t2_end_turn_support::*;

/// The trivial conversational turn; returns the action, the synthesis count and the boundary's
/// drafts.
async fn turn(prompt: &str, response: &str) -> (EndTurnLoopAction, u32, Vec<Option<String>>) {
    let mut hooks = Hooks {
        draft_clarification: Some(Rc::new(|_| {
            Some(Ok(clarification(ClarificationKind::None, None)))
        })),
        verifier: Some(Rc::new(|_| Some(Ok(approve())))),
        ..Hooks::default()
    };
    let final_answer = boundary(kind_of("final_answer"), None, "", None);
    let drafts = boundary_hook(&mut hooks, Vec::new(), Some(final_answer));
    test_hooks::set(hooks);

    let mut f = fixture(prompt, Some(response), task(TaskType::Conversational));
    let synthesized = Rc::new(Cell::new(0));
    let count = Rc::clone(&synthesized);
    f.bg.synthesize_user_facing_response = Rc::new(move |p| {
        count.set(count.get() + 1);
        Box::pin(async move { Ok(p.draft) })
    });
    let ctx = BgEndTurnContext {
        core: f.core,
        bg: f.bg,
        task_classification: Some(TaskClassification {
            r#type: TaskType::Conversational,
            complexity: TaskComplexity::Trivial,
            criticality: TaskCriticality::Low,
        }),
        daemon_mode: None,
    };
    let result = sb_rt::start(handle_bg_end_turn(create_initial_state(js("")), ctx))
        .await
        .unwrap();
    let drafts = drafts.borrow().clone();
    (result, synthesized.get(), drafts)
}

#[test]
fn surfaces_only_the_requested_literal() {
    world(async {
        let (result, synthesized, drafts) = turn(
            "Reply with only: \"Atlas\"",
            "Atlas\nExtra details that should never reach the user.",
        )
        .await;
        assert_eq!(synthesized, 0);
        assert_eq!(drafts.last().unwrap().as_deref(), Some("Atlas"));
        assert_eq!(done(&result).expect("done").0, "Atlas");
    });
}

#[test]
fn leaves_an_ordinary_trivial_reply_as_drafted() {
    world(async {
        let (result, _, drafts) = turn("hello there", "Hi! How can I help?").await;
        assert_eq!(
            drafts.last().unwrap().as_deref(),
            Some("Hi! How can I help?")
        );
        if let Some((text, ..)) = done(&result) {
            assert_eq!(text, "Hi! How can I help?");
        }
    });
}
