//! `orchestrator-end-turn-handler.test.ts`.
#![allow(clippy::unwrap_used)]

mod w7t2_end_turn_support;

use sb_contracts::agent_core::routing::routing_types::PhaseOutcomeStatus;
use sb_contracts::agents::agent_state::{AgentPhase, create_initial_state};
use sb_contracts::traits::ParentRun;
use sb_turn::agents::orchestrator_clarification::ClarificationKind;
use sb_turn::agents::orchestrator_end_turn_handler::*;
use sb_turn::agents::orchestrator_intervention_pipeline::{
    LoopRecoveryAction, VerifierInterventionKind,
};
use sb_turn::agents::orchestrator_reflection_handler::types::{ActionStatus, LoopAction};
use sb_turn::agents::test_hooks::{self, Hooks};
use sb_verify::agents::autonomy::control_loop_tracker::ControlLoopGateKind;
use std::rc::Rc;
use w7t2_end_turn_support::*;

fn fx(response: Option<&str>) -> Fixture {
    fixture("test prompt", response, task(UNLISTED))
}

fn bg_context(f: Fixture, daemon_mode: Option<bool>) -> BgEndTurnContext {
    BgEndTurnContext {
        core: f.core,
        bg: f.bg,
        task_classification: None,
        daemon_mode,
    }
}

fn ix_context(f: Fixture, profile_language: Option<&str>) -> InteractiveEndTurnContext {
    InteractiveEndTurnContext {
        core: f.core,
        interactive: f.interactive,
        default_language: "en".to_owned(),
        profile_language: profile_language.map(str::to_owned),
    }
}

async fn bg(ctx: BgEndTurnContext) -> LoopAction {
    sb_rt::start(handle_bg_end_turn(create_initial_state(js("")), ctx))
        .await
        .unwrap()
}

async fn ix(ctx: InteractiveEndTurnContext) -> LoopAction {
    sb_rt::start(handle_interactive_end_turn(
        create_initial_state(js("")),
        ctx,
    ))
    .await
    .unwrap()
}

fn clarify(hooks: &mut Hooks, kind: ClarificationKind, text: Option<&str>) {
    draft_clarification_once(hooks, clarification(kind, text));
}

#[test]
fn returns_done_with_clarification_ask_user_message() {
    world(async {
        let mut hooks = Hooks::default();
        clarify(
            &mut hooks,
            ClarificationKind::AskUser,
            Some("What do you mean?"),
        );
        test_hooks::set(hooks);

        let result = bg(bg_context(fx(Some("draft text")), None)).await;

        let (text, status, awaits) = done(&result).expect("done");
        assert_eq!(text, "What do you mean?");
        assert_eq!(status, Some(ActionStatus::Blocked));
        assert_eq!(awaits, Some(true));
    });
}

#[test]
fn passes_daemon_mode_true_into_background_loop_recovery() {
    world(async {
        let mut hooks = Hooks::default();
        clarify(&mut hooks, ClarificationKind::Continue, Some("Keep going."));
        let calls = recovery_once(
            &mut hooks,
            recovery(LoopRecoveryAction::Blocked, None, Some("Stopped."), None),
        );
        test_hooks::set(hooks);

        bg(bg_context(fx(Some("draft text")), Some(true))).await;

        assert_eq!(calls.borrow().len(), 1);
        assert!(calls.borrow()[0].daemon_mode);
    });
}

#[test]
fn routes_final_visibility_rejection_through_background_loop_recovery() {
    world(async {
        const GATE: &str = "[VISIBILITY LOOP] Continue internally.";
        let mut hooks = Hooks::default();
        clarify(&mut hooks, ClarificationKind::None, None);
        verifier_once(&mut hooks, approve());
        boundary_hook(
            &mut hooks,
            vec![
                boundary(kind_of("final_answer"), None, "", None),
                boundary(
                    sb_verify::agents::autonomy::visibility_boundary::InteractionBoundaryDecisionKind::InternalContinue,
                    None,
                    "",
                    Some(GATE),
                ),
            ],
            None,
        );
        let calls = recovery_once(
            &mut hooks,
            recovery(LoopRecoveryAction::Continue, Some(GATE), None, None),
        );
        test_hooks::set(hooks);

        let mut f = fx(Some("draft text"));
        f.bg.synthesize_user_facing_response =
            Rc::new(|_| Box::pin(async { Ok(js("handoff draft")) }));
        let session = Rc::clone(&f.core.session);
        let result = bg(bg_context(f, Some(true))).await;

        assert!(calls.borrow().iter().any(|c| c.daemon_mode
            && c.kind == ControlLoopGateKind::VisibilityInternalContinue));
        assert!(matches!(result, LoopAction::Continue { .. }));
        assert!(messages(&session).iter().any(|m| {
            m.len() == 3
                && m.get("role").and_then(|v| v.as_str()) == Some(&js("user"))
                && content(m) == GATE
                && m.get("systemTurn").and_then(sb_js::json::Value::as_bool) == Some(true)
        }));
    });
}

// ── A plan held for approval waits on a person ──

/// The turn's action and recorded outcomes when the boundary reads `kinds`, before and after
/// synthesis.
async fn end_turn(kinds: &[&str]) -> (LoopAction, Records) {
    let mut hooks = Hooks::default();
    clarify(&mut hooks, ClarificationKind::None, None);
    verifier_once(&mut hooks, approve());
    let queued = kinds
        .iter()
        .map(|kind| boundary(kind_of(kind), Some("Plan: three steps."), "", None))
        .collect();
    boundary_hook(&mut hooks, queued, None);
    test_hooks::set(hooks);
    let mut f = fx(Some("draft text"));
    f.bg.synthesize_user_facing_response = Rc::new(|_| Box::pin(async { Ok(js("handoff draft")) }));
    let records = Rc::clone(&f.records);
    let result = bg(bg_context(f, None)).await;
    test_hooks::set(Hooks::default());
    (result, records)
}

#[test]
fn is_recorded_as_waiting_on_the_owner_which_a_failure_report_is_not() {
    world(async {
        for (second, status, awaits) in [
            ("plan_review", PhaseOutcomeStatus::Blocked, true),
            ("terminal_failure", PhaseOutcomeStatus::Failed, false),
        ] {
            let (_, records) = end_turn(&["final_answer", second]).await;
            let records = records.borrow();
            assert_eq!(records.len(), 1, "{second}");
            assert_eq!(records[0].status, status, "{second}");
            assert_eq!(records[0].awaits_owner, Some(awaits), "{second}");
        }
    });
}

#[test]
fn a_plan_review_at_either_boundary_waits_on_a_person() {
    world(async {
        for (place, kinds) in [
            ("the first boundary", &["plan_review"][..]),
            (
                "the boundary after synthesis",
                &["final_answer", "plan_review"][..],
            ),
        ] {
            let (result, _) = end_turn(kinds).await;
            let (_, status, awaits) = done(&result).expect(place);
            assert_eq!(status, Some(ActionStatus::Blocked), "{place}");
            assert_eq!(awaits, Some(true), "{place}");
        }
    });
}

#[test]
fn a_failure_report_does_not() {
    world(async {
        for kinds in [
            &["terminal_failure"][..],
            &["final_answer", "terminal_failure"][..],
        ] {
            let (result, _) = end_turn(kinds).await;
            let (_, status, awaits) = done(&result).expect("done");
            assert_eq!(status, Some(ActionStatus::Failed), "{kinds:?}");
            assert_eq!(awaits, Some(false), "{kinds:?}");
        }
    });
}

// ── Interactive ──

#[test]
fn records_a_surfaced_stop_with_whether_it_waits_on_the_owner() {
    world(async {
        for (kind, status, awaits) in [
            ("ask_user", PhaseOutcomeStatus::Blocked, true),
            ("terminal_failure", PhaseOutcomeStatus::Failed, false),
        ] {
            let mut hooks = Hooks::default();
            clarify(&mut hooks, ClarificationKind::None, None);
            verifier_once(&mut hooks, approve());
            visible_draft_once(
                &mut hooks,
                boundary(kind_of(kind), Some("Which one?"), "asked", None),
            );
            test_hooks::set(hooks);
            let f = fx(Some("draft text"));
            let records = Rc::clone(&f.records);

            ix(ix_context(f, None)).await;

            assert!(
                records
                    .borrow()
                    .iter()
                    .any(|r| r.status == status && r.awaits_owner == Some(awaits)),
                "{kind}"
            );
        }
    });
}

async fn empty_response_turn(profile_language: Option<&'static str>) -> String {
    let mut hooks = Hooks::default();
    clarify(&mut hooks, ClarificationKind::None, None);
    verifier_once(&mut hooks, approve());
    test_hooks::set(hooks);
    let result = ix(ix_context(fx(None), profile_language)).await;
    done(&result).expect("done").0
}

#[test]
fn returns_done_with_empty_response_fallback_when_response_text_is_undefined() {
    world(async {
        let text = empty_response_turn(None).await;
        assert!(
            text.contains("I wasn't able to generate a response"),
            "{text}"
        );
    });
}

#[test]
fn returns_done_with_fallback_in_turkish_when_profile_language_is_tr() {
    world(async {
        let text = empty_response_turn(Some("tr")).await;
        assert!(text.contains("yeniden ifade"), "{text}");
    });
}

#[test]
fn returns_continue_when_clarification_returns_internal_continue_gate() {
    world(async {
        let mut hooks = Hooks::default();
        clarify(
            &mut hooks,
            ClarificationKind::Continue,
            Some("Please continue working on this."),
        );
        test_hooks::set(hooks);
        let f = fx(Some("some draft"));
        let session = Rc::clone(&f.core.session);

        let result = ix(ix_context(f, None)).await;

        assert!(matches!(result, LoopAction::Continue { .. }));
        let messages = messages(&session);
        assert_eq!(messages.len(), 2);
        assert_eq!(content(&messages[1]), "Please continue working on this.");
    });
}

fn replan_hooks() -> (Hooks, Rc<std::cell::RefCell<Vec<Recovered>>>) {
    let mut hooks = Hooks::default();
    clarify(
        &mut hooks,
        ClarificationKind::Continue,
        Some("Please continue working on this."),
    );
    let calls = recovery_once(
        &mut hooks,
        recovery(
            LOOP_REPLAN,
            Some("[LOOP RECOVERY] Switch to tool execution."),
            None,
            Some("Clarification loop detected."),
        ),
    );
    (hooks, calls)
}

#[test]
fn routes_clarification_internal_continue_through_loop_recovery_when_tracker_is_present() {
    world(async {
        test_hooks::set(replan_hooks().0);
        let mut f = fx(Some("some draft"));
        f.interactive.progress_assessment_enabled = Some(false);
        f.interactive.control_loop_tracker = Some(tracker());
        let session = Rc::clone(&f.core.session);

        let result = ix(ix_context(f, None)).await;

        let LoopAction::Continue { new_state } = result else {
            panic!("expected continue");
        };
        assert_eq!(new_state.phase, AgentPhase::Replanning);
        assert_eq!(
            content(&messages(&session)[1]),
            "[LOOP RECOVERY] Switch to tool execution."
        );
    });
}

/// A run scope nothing reads: only its identity is compared.
struct Parent;

#[allow(clippy::unimplemented)]
impl ParentRun for Parent {
    fn signal(&self) -> sb_rt::AbortSignal {
        unimplemented!()
    }
    fn budget(&self) -> Rc<dyn sb_contracts::agent_core::control::budget::Budget> {
        unimplemented!()
    }
    fn clock_view(&self) -> Rc<dyn sb_contracts::agent_core::control::run_clock::RunClockView> {
        unimplemented!()
    }
    fn metric_id(&self) -> Option<String> {
        None
    }
    fn instinct_user_id(&self) -> Option<String> {
        None
    }
}

#[test]
fn hands_the_runs_scope_to_loop_recovery_so_its_delegate_runs_inside_the_run() {
    world(async {
        let (hooks, calls) = replan_hooks();
        test_hooks::set(hooks);
        let parent: Rc<dyn ParentRun> = Rc::new(Parent);
        let mut f = fx(Some("some draft"));
        f.core.parent_run = Some(Rc::clone(&parent));
        f.interactive.progress_assessment_enabled = Some(false);
        f.interactive.control_loop_tracker = Some(tracker());

        ix(ix_context(f, None)).await;

        let calls = calls.borrow();
        let handed = calls[0].parent_run.as_ref().expect("the scope");
        assert!(std::ptr::addr_eq(Rc::as_ptr(handed), Rc::as_ptr(&parent)));
    });
}

#[test]
fn a_replan_is_recorded_by_whether_anyone_reviewed_it() {
    world(async {
        for (review_unavailable, status) in [
            (None, PhaseOutcomeStatus::Replanned),
            (Some(true), PhaseOutcomeStatus::Continued),
        ] {
            let mut hooks = Hooks::default();
            clarify(&mut hooks, ClarificationKind::None, None);
            verifier_once(
                &mut hooks,
                verifier(
                    VerifierInterventionKind::Continue,
                    Some("Verify first."),
                    "unverified",
                ),
            );
            let mut answer = recovery(LOOP_REPLAN, Some("[LOOP RECOVERY]"), None, None);
            answer.review_unavailable = review_unavailable;
            recovery_once(&mut hooks, answer);
            test_hooks::set(hooks);
            let mut f = fx(Some("some draft"));
            f.interactive.control_loop_tracker = Some(tracker());
            let records = Rc::clone(&f.records);

            ix(ix_context(f, None)).await;

            assert!(
                statuses(&records).contains(&status),
                "{review_unavailable:?}"
            );
        }
    });
}
