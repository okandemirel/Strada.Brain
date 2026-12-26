//! `src/agents/orchestrator-reflection-handler.test.ts`.
//!
//! The original's task is `{ category: "general", complexity: "simple" }`, with no `type`; here it
//! is a simple planning task, which no gate on these paths asks about. The two cases whose subject is a reflecting turn that carries tool calls
//! are not ported (W7-16).

#![allow(clippy::unwrap_used)]

mod w7t2_reflection_common;

use std::rc::Rc;

use sb_contracts::agent_core::routing::routing_types::{TaskComplexity, TaskType};
use sb_contracts::agents::agent_state::AgentPhase;
use sb_contracts::agents::providers::provider_core_interface::{ProviderResponse, StopReason};
use sb_contracts::traits::ParentRun;
use sb_goals::tasks::progress_signals::ProgressLanguage;
use sb_turn::agents::orchestrator_clarification::ClarificationKind;
use sb_turn::agents::orchestrator_intervention_pipeline::{
    LoopRecoveryAction, VerifierInterventionKind,
};
use sb_turn::agents::orchestrator_reflection_handler::*;
use sb_turn::agents::orchestrator_supervisor_routing::SupervisorRole;
use sb_turn::agents::test_hooks::{self, Hooks};
use sb_verify::agents::autonomy::visibility_boundary::InteractionBoundaryDecisionKind;
use w7t2_reflection_common::*;

const PHASE_PROMPT: &str = "test prompt";

fn core_for(prompt: &str, response: Option<&str>, deps: Deps, seen: &Rc<Seen>) -> HandlerCore {
    core(
        prompt,
        response,
        strategy(
            TaskType::Planning,
            TaskComplexity::Simple,
            "openai",
            "gpt-4",
        ),
        assignment(SupervisorRole::Executor, "openai", "gpt-4"),
        Rc::new(deps),
        seen,
    )
}

/// `buildMockBgCtx`.
fn bg_ctx(response: Option<&str>, deps: Deps, seen: &Rc<Seen>) -> BgReflectionContext {
    BgReflectionContext {
        core: core_for(PHASE_PROMPT, response, deps, seen),
        bg: bg("Test task", 1.0, Some("done"), seen),
    }
}

/// `buildMockInteractiveCtx`.
fn ix_ctx(response: Option<&str>, seen: &Rc<Seen>) -> InteractiveReflectionContext {
    let mut core = core_for("interactive prompt", response, Deps::default(), seen);
    core.chat_id = "chat-2".to_owned();
    core.identity_key = "key-2".to_owned();
    InteractiveReflectionContext {
        core,
        interactive: interactive(None),
    }
}

/// `buildMockProviderResponse` with no tool calls.
fn response(text: &str) -> ProviderResponse {
    ProviderResponse {
        text: js(text),
        tool_calls: Vec::new(),
        stop_reason: StopReason::EndTurn,
        usage: None,
        served_by: None,
        meta: None,
        auxiliary_usage: None,
    }
}

fn continued(action: LoopAction) -> sb_contracts::agents::agent_state::AgentState {
    match action {
        LoopAction::Continue { new_state } => new_state,
        other => panic!("expected flow continue, got {other:?}"),
    }
}

// ─── handleBgReflectionReplan ───

#[test]
fn replan_returns_continue_with_replanning_state() {
    run(async {
        let seen = Rc::new(Seen::default());
        let ctx = bg_ctx(Some("I need to replan."), Deps::default(), &seen);
        let result = handle_bg_reflection_replan(&reflecting(PHASE_PROMPT), &ctx).unwrap();
        assert_eq!(continued(result).phase, AgentPhase::Replanning);
    });
}

#[test]
fn replan_pushes_assistant_message_and_create_new_plan() {
    run(async {
        let seen = Rc::new(Seen::default());
        let ctx = bg_ctx(
            Some("The current approach is broken."),
            Deps::default(),
            &seen,
        );
        handle_bg_reflection_replan(&reflecting(PHASE_PROMPT), &ctx).unwrap();
        assert!(has_assistant(
            &ctx.core.session,
            "The current approach is broken."
        ));
        assert!(has_system_turn(
            &ctx.core.session,
            "Please create a new plan."
        ));
    });
}

#[test]
fn replan_without_response_text_pushes_no_assistant_message() {
    run(async {
        let seen = Rc::new(Seen::default());
        let ctx = bg_ctx(None, Deps::default(), &seen);
        handle_bg_reflection_replan(&reflecting(PHASE_PROMPT), &ctx).unwrap();
        assert_eq!(assistant_count(&ctx.core.session), 0);
        assert!(has_system_turn(
            &ctx.core.session,
            "Please create a new plan."
        ));
    });
}

#[test]
fn replan_records_phase_outcome_replanned() {
    run(async {
        let seen = Rc::new(Seen::default());
        let ctx = bg_ctx(Some("I need to replan."), Deps::default(), &seen);
        handle_bg_reflection_replan(&reflecting(PHASE_PROMPT), &ctx).unwrap();
        let outcomes = seen.outcomes.borrow();
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].status.as_str(), "replanned");
        assert_eq!(outcomes[0].phase.as_str(), "reflecting");
    });
}

#[test]
fn replan_emits_progress_with_replanning_kind() {
    run(async {
        let seen = Rc::new(Seen::default());
        let ctx = bg_ctx(Some("I need to replan."), Deps::default(), &seen);
        handle_bg_reflection_replan(&reflecting(PHASE_PROMPT), &ctx).unwrap();
        assert_eq!(seen.emitted.borrow().len(), 1);
        assert!(seen.signals.borrow().contains(&(
            js(PHASE_PROMPT),
            js("Test task"),
            "replanning",
            Some(ProgressLanguage::En),
        )));
    });
}

// ─── loop recovery ───

/// The draft review keeps the task internal and recovery blocks: the background done handler.
async fn bg_done_into_blocked_recovery(parent: Option<Rc<dyn ParentRun>>) -> Calls {
    let mut hooks = Hooks::default();
    hook_draft_clarification(
        &mut hooks,
        clarification(ClarificationKind::Continue, Some("Continue internally.")),
    );
    let mut blocked = recovery(LoopRecoveryAction::Blocked);
    blocked.message = Some(js("Stopped."));
    let calls = hook_recovery(&mut hooks, blocked);
    test_hooks::set(hooks);

    let seen = Rc::new(Seen::default());
    let mut ctx = bg_ctx(Some("Still internal."), Deps::default(), &seen);
    ctx.core.parent_run = parent;
    handle_bg_reflection_done(reflecting(PHASE_PROMPT), ctx)
        .await
        .unwrap();
    calls
}

#[test]
fn done_passes_daemon_mode_into_background_loop_recovery() {
    run(async {
        let calls = bg_done_into_blocked_recovery(None).await;
        assert!(calls.borrow().iter().any(|(daemon, _)| *daemon));
    });
}

fn same_scope(seen: Option<&Rc<dyn ParentRun>>, given: &Rc<dyn ParentRun>) -> bool {
    seen.is_some_and(|s| std::ptr::addr_eq(Rc::as_ptr(s), Rc::as_ptr(given)))
}

#[test]
fn the_background_handler_hands_the_runs_scope_to_loop_recovery() {
    run(async {
        let parent: Rc<dyn ParentRun> = Rc::new(Scope);
        let calls = bg_done_into_blocked_recovery(Some(Rc::clone(&parent))).await;
        assert!(same_scope(calls.borrow()[0].1.as_ref(), &parent));
    });
}

/// The interactive continue handler with a tracker and recovery asking for a replan.
async fn ix_continue_into_replan(
    parent: Option<Rc<dyn ParentRun>>,
) -> (Calls, InteractiveReflectionContext, LoopAction) {
    let mut hooks = Hooks::default();
    let mut replan = recovery(LoopRecoveryAction::Replan);
    replan.gate = Some(js("[LOOP RECOVERY] Use tools now."));
    replan.summary = Some(js("Reflection continue loop detected."));
    let calls = hook_recovery(&mut hooks, replan);
    test_hooks::set(hooks);

    let seen = Rc::new(Seen::default());
    let mut ctx = ix_ctx(Some("Let me keep going."), &seen);
    ctx.interactive = interactive(Some(tracker()));
    ctx.core.parent_run = parent;
    let result = handle_interactive_reflection_continue(
        reflecting(PHASE_PROMPT),
        ctx.clone(),
        response("Let me keep going."),
    )
    .await
    .unwrap();
    (calls, ctx, result)
}

#[test]
fn the_interactive_handler_hands_the_runs_scope_to_loop_recovery() {
    run(async {
        let parent: Rc<dyn ParentRun> = Rc::new(Scope);
        let (calls, _, _) = ix_continue_into_replan(Some(Rc::clone(&parent))).await;
        assert!(same_scope(calls.borrow()[0].1.as_ref(), &parent));
    });
}

// ─── handleBgReflectionContinue ───

/// The original hands one tool call; the empty-draft path skips the reflection the same way.
#[test]
fn bg_continue_returns_continue_with_executing_state_skip_last_reflection() {
    run(async {
        let seen = Rc::new(Seen::default());
        let deps = Deps {
            strip_to_empty: true,
            ..Deps::default()
        };
        let ctx = bg_ctx(Some("Looks good, keep going."), deps, &seen);
        let state = reflecting(PHASE_PROMPT);
        let result = handle_bg_reflection_continue(state.clone(), ctx)
            .await
            .unwrap();
        let new_state = continued(result);
        assert_eq!(new_state.phase, AgentPhase::Executing);
        assert_eq!(new_state.last_reflection, state.last_reflection);
    });
}

#[test]
fn bg_continue_pushes_assistant_message_and_please_continue() {
    run(async {
        let seen = Rc::new(Seen::default());
        let deps = Deps {
            strip_to_empty: true,
            ..Deps::default()
        };
        let ctx = bg_ctx(Some("Continuing the analysis."), deps, &seen);
        let session = Rc::clone(&ctx.core.session);
        handle_bg_reflection_continue(reflecting(PHASE_PROMPT), ctx)
            .await
            .unwrap();
        assert!(has_assistant(&session, "Continuing the analysis."));
        assert!(has_system_turn(&session, "Please continue."));
    });
}

#[test]
fn bg_continue_without_response_text_pushes_no_assistant_message() {
    run(async {
        let seen = Rc::new(Seen::default());
        let ctx = bg_ctx(None, Deps::default(), &seen);
        let session = Rc::clone(&ctx.core.session);
        handle_bg_reflection_continue(reflecting(PHASE_PROMPT), ctx)
            .await
            .unwrap();
        assert_eq!(assistant_count(&session), 0);
        assert!(has_system_turn(&session, "Please continue."));
    });
}

#[test]
fn bg_continue_finishes_when_a_text_only_draft_is_already_finalizable() {
    run(async {
        let mut hooks = Hooks::default();
        hook_draft_clarification(&mut hooks, clarification(ClarificationKind::None, None));
        hook_verifier(
            &mut hooks,
            verifier(VerifierInterventionKind::Approve, None, "Approved."),
        );
        test_hooks::set(hooks);

        let seen = Rc::new(Seen::default());
        let mut ctx = bg_ctx(
            Some("Active project scope is /repo."),
            Deps::default(),
            &seen,
        );
        ctx.bg = bg(
            "Test task",
            1.0,
            Some("Active project scope is /repo."),
            &seen,
        );
        let result = handle_bg_reflection_continue(reflecting(PHASE_PROMPT), ctx)
            .await
            .unwrap();
        let LoopAction::Done { visible_text, .. } = result else {
            panic!("expected flow done, got {result:?}");
        };
        assert_eq!(visible_text, js("Active project scope is /repo."));
        assert_eq!(seen.persisted.get(), 1);
    });
}

// ─── handleInteractiveReflectionReplan ───

#[test]
fn ix_replan_returns_continue_with_state_transitioned_by_handle_replan_decision() {
    run(async {
        let seen = Rc::new(Seen::default());
        let ctx = ix_ctx(Some("I need to replan."), &seen);
        let state = reflecting(PHASE_PROMPT);
        let result = handle_interactive_reflection_replan(&state, &ctx).unwrap();
        let new_state = continued(result);
        assert_eq!(new_state.phase, AgentPhase::Reflecting);
        assert!(new_state.failed_approaches.len() > state.failed_approaches.len());
    });
}

#[test]
fn ix_replan_pushes_no_session_messages() {
    run(async {
        let seen = Rc::new(Seen::default());
        let ctx = ix_ctx(Some("I need to replan."), &seen);
        handle_interactive_reflection_replan(&reflecting(PHASE_PROMPT), &ctx).unwrap();
        assert!(messages(&ctx.core.session).is_empty());
    });
}

#[test]
fn ix_replan_does_not_record_a_phase_outcome() {
    run(async {
        let seen = Rc::new(Seen::default());
        let ctx = ix_ctx(Some("I need to replan."), &seen);
        handle_interactive_reflection_replan(&reflecting(PHASE_PROMPT), &ctx).unwrap();
        assert!(seen.outcomes.borrow().is_empty());
    });
}

// ─── handleInteractiveReflectionContinue ───

#[test]
fn ix_continue_pushes_please_continue_without_tool_calls_or_terminal_failure() {
    run(async {
        let seen = Rc::new(Seen::default());
        let ctx = ix_ctx(Some("Let me keep going."), &seen);
        let result = handle_interactive_reflection_continue(
            reflecting(PHASE_PROMPT),
            ctx.clone(),
            response("Let me keep going."),
        )
        .await
        .unwrap();
        continued(result);
        assert!(has_assistant(&ctx.core.session, "Let me keep going."));
        assert!(has_system_turn(&ctx.core.session, "Please continue."));
    });
}

#[test]
fn ix_continue_routes_text_only_continue_through_loop_recovery() {
    run(async {
        let (_, ctx, result) = ix_continue_into_replan(None).await;
        assert_eq!(continued(result).phase, AgentPhase::Replanning);
        assert!(has_assistant(&ctx.core.session, "Let me keep going."));
        assert!(has_system_turn(
            &ctx.core.session,
            "[LOOP RECOVERY] Use tools now."
        ));
    });
}

#[test]
fn ix_continue_without_response_text_pushes_no_assistant_message() {
    run(async {
        let seen = Rc::new(Seen::default());
        let ctx = ix_ctx(None, &seen);
        handle_interactive_reflection_continue(reflecting(PHASE_PROMPT), ctx.clone(), response(""))
            .await
            .unwrap();
        assert_eq!(assistant_count(&ctx.core.session), 0);
        assert!(has_system_turn(&ctx.core.session, "Please continue."));
    });
}

#[test]
fn ix_continue_returns_executing_state_with_skip_last_reflection() {
    run(async {
        let seen = Rc::new(Seen::default());
        let ctx = ix_ctx(Some("Some reflection text."), &seen);
        let state = reflecting(PHASE_PROMPT);
        let result = handle_interactive_reflection_continue(
            state.clone(),
            ctx,
            response("Some reflection text."),
        )
        .await
        .unwrap();
        let new_state = continued(result);
        assert_eq!(new_state.phase, AgentPhase::Executing);
        assert_eq!(new_state.last_reflection, state.last_reflection);
    });
}

// ─── handleInteractiveReflectionDone ───

#[test]
fn done_a_replan_nobody_reviewed_is_recorded_as_such() {
    for (review_unavailable, status) in [(None, "replanned"), (Some(true), "continued")] {
        run(async move {
            let mut hooks = Hooks::default();
            hook_draft_clarification(&mut hooks, clarification(ClarificationKind::None, None));
            hook_verifier(
                &mut hooks,
                verifier(
                    VerifierInterventionKind::Continue,
                    Some("Verify first."),
                    "unverified",
                ),
            );
            let mut replan = recovery(LoopRecoveryAction::Replan);
            replan.gate = Some(js("[LOOP RECOVERY]"));
            replan.review_unavailable = review_unavailable;
            hook_recovery(&mut hooks, replan);
            test_hooks::set(hooks);

            let seen = Rc::new(Seen::default());
            let mut ctx = ix_ctx(Some("Done."), &seen);
            ctx.interactive = interactive(Some(tracker()));
            handle_interactive_reflection_done(reflecting(PHASE_PROMPT), ctx)
                .await
                .unwrap();
            assert!(seen.statuses().contains(&status), "{:?}", seen.statuses());
        });
    }
}

const WAITING: [(InteractionBoundaryDecisionKind, &str, bool); 2] = [
    (InteractionBoundaryDecisionKind::AskUser, "blocked", true),
    (
        InteractionBoundaryDecisionKind::TerminalFailure,
        "failed",
        false,
    ),
];

fn recorded(seen: &Seen, status: &str, awaits_owner: bool) -> bool {
    seen.outcomes
        .borrow()
        .iter()
        .any(|o| o.status.as_str() == status && o.awaits_owner == Some(awaits_owner))
}

#[test]
fn records_a_finished_reflection_with_whether_it_waits_on_the_owner() {
    for (kind, status, awaits_owner) in WAITING {
        run(async move {
            let mut hooks = Hooks::default();
            hook_draft_clarification(&mut hooks, clarification(ClarificationKind::None, None));
            hook_verifier(
                &mut hooks,
                verifier(VerifierInterventionKind::Approve, None, "ok"),
            );
            hook_visible_draft(&mut hooks, visible_draft(kind, "Which one?", "asked"));
            test_hooks::set(hooks);

            let seen = Rc::new(Seen::default());
            let ctx = ix_ctx(Some("Done."), &seen);
            handle_interactive_reflection_done(reflecting(PHASE_PROMPT), ctx)
                .await
                .unwrap();
            assert!(recorded(&seen, status, awaits_owner), "{status}");
        });
    }
}

#[test]
fn records_a_failure_report_turned_boundary_with_whether_it_waits_on_the_owner() {
    for (kind, status, awaits_owner) in WAITING {
        run(async move {
            let mut hooks = Hooks::default();
            hook_visible_draft(&mut hooks, visible_draft(kind, "Which one?", "asked"));
            test_hooks::set(hooks);

            let report = "I could not complete the task: the file is missing.";
            let seen = Rc::new(Seen::default());
            let ctx = ix_ctx(Some(report), &seen);
            handle_interactive_reflection_continue(reflecting(PHASE_PROMPT), ctx, response(report))
                .await
                .unwrap();
            assert!(recorded(&seen, status, awaits_owner), "{status}");
        });
    }
}
