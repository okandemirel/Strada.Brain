//! The cases of `engine/{port.budget-notice,port.recall-restore,port.terminal-outcome,
//! reflection.blocked-terminal,reflection.goal-handoff-content,reflection.question,
//! reflection.replan-request,reflection.unverified-notice,reflection.workspace-lease,
//! shell-review-identity,shell-review-task,setup-vault-budget}.test.ts`, named as in
//! `rust/fixtures/sb-engine/W7-ENG2/ported-tests.txt`.
//!
//! Where the original replaces a handler with a mock, the real handler runs here with its
//! interventions hooked so that it answers the same.
#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod common_eng2;
mod ported_eng2_port_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use common_eng2::deps::MockDeps;
use common_eng2::{Channel, session, session_manager};
use ported_eng2_port_support::world::{World, input, sent_texts, setup};
use ported_eng2_port_support::*;
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::AppError;
use sb_contracts::agent_core::control::budget::TokenUsage as DebitedUsage;
use sb_contracts::agent_core::runner::agent_runner::TerminalStatus;
use sb_contracts::agents::agent_state::{
    AgentPhase, AgentState, StepResult, create_initial_state, transition_phase,
};
use sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_contracts::agents::multi::workspace_lease_manager::{WorkspaceLease, WorkspaceLeaseKind};
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::channels::channel_interface::Channel as ChatChannel;
use sb_contracts::daemon::daemon_types::TaskOrigin;
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_contracts::traits::{
    ParentRun, TaskControl, TaskControlSubmitOptions, TaskControlSubmitOptionsUserContent,
};
use sb_engine::agent_core::engine::engine_deps::{EngineRunContext, ToolExecutionMode};
use sb_engine::agent_core::engine::reflection::{
    ReflectionDeps, TaskContextView, port_dispatch_end_turn, port_dispatch_reflection,
    port_handle_plan_phase,
};
use sb_engine::agent_core::engine::review::{
    ReviewShellOptions, review_shell_command_with_provider,
};
use sb_engine::agent_core::engine::setup::prompt::vault_context_budget_tokens;
use sb_engine::agent_core::engine::tool_turn::review::review_task_prompt;
use sb_engine::agent_core::runner::orchestrator_port::*;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_kernel::agent_core::control::budget::create_budget;
use sb_kernel::agent_core::control::budget_scope::with_run_budget;
use sb_kernel::agent_core::runner::agent_runner::RunnerMode;
use sb_memory::memory::unified::user_profile_store::AutonomousDefaultOptions;
use sb_providers::agents::providers::fallback_chain::{
    ChainAttemptMeta, FallbackChainOptions, FallbackChainProvider,
};
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_records::tasks::chat_work_store::{ChatWorkStore, ClosedState};
use sb_session::agents::conversation_normalizer::normalize_conversation;
use sb_session::agents::message::{Message, content, member, to_contract, user};
use sb_session::agents::orchestrator_session_manager::{SessionManager, SessionRef};
use sb_turn::agents::orchestrator_clarification::ClarificationKind;
use sb_turn::agents::orchestrator_intervention_pipeline::{
    LoopRecoveryAction, LoopRecoveryIntervention, VerifierInterventionKind,
};
use sb_turn::agents::orchestrator_write_gate::{
    AutonomyPolicy, ChatWork, ChatWorkContext, ChatWriteHost, in_chat_lineage, note_waiting_person,
    waiting_person_of, with_chat_work,
};
use sb_turn::agents::test_hooks::{self, Hooks};
use sb_verify::agents::autonomy::strada_conformance::{
    ConformanceGuardOptions, StradaConformanceGuard,
};
use sb_verify::agents::autonomy::verifier_pipeline_unverifiable::{
    record_unverified_notice, reset_unverifiable_state, take_unverified_notice,
    unverifiable_run_key,
};
use sb_verify::agents::autonomy::visibility_boundary::InteractionBoundaryDecisionKind as Kind;

fn run<F>(body: F) -> F::Output
where
    F: std::future::Future + 'static,
    F::Output: Clone + 'static,
{
    start_logger();
    sb_rt::run(body).unwrap()
}

fn text(v: &Value) -> String {
    v.as_str().map(|s| s.to_string_lossy()).unwrap_or_default()
}

fn role_of(m: &Message) -> String {
    text(member(m, "role"))
}

// ---- port.budget-notice -------------------------------------------------------------------

/// The counter model turns alone fed is 400; what the notice then reported.
fn budget_notice(scoped: bool) -> (f64, Vec<String>) {
    run(async move {
        let world = World::new();
        let port = world.port();
        setup(&port).await;
        let usage = TokenUsage {
            output_tokens: 400.0,
            total_tokens: 400.0,
            ..TokenUsage::default()
        };
        port.port
            .record_provider_usage("mock", Some(&usage), None)
            .unwrap();

        if scoped {
            let budget = create_budget(1_000.0, 10.0, None);
            for output in [400.0, 700.0] {
                budget.debit(DebitedUsage {
                    input_tokens: 0.0,
                    output_tokens: output,
                    cost_usd: None,
                });
            }
            with_run_budget(Some(budget), || {
                port.port.render_interactive_budget_exceeded()
            })
            .await
            .unwrap();
        } else {
            port.port
                .render_interactive_budget_exceeded()
                .await
                .unwrap();
        }

        let seen = Rc::new(Cell::new(-1.0));
        let sink = Rc::clone(&seen);
        world.with_run_context(&port, move |ctx| {
            sink.set(ctx.cumulative_output_tokens.get());
        });
        (seen.get(), sent_texts(&world.channel))
    })
}

#[test]
fn the_budget_notice_reports_the_runs_budget_spend() {
    let (reported, sent) = budget_notice(true);
    assert_eq!(
        reported, 1_100.0,
        "the notice reported the model turns alone"
    );
    assert_eq!(sent.len(), 1);
}

#[test]
fn outside_a_budget_scope_the_model_turn_counter_is_kept() {
    let (reported, sent) = budget_notice(false);
    assert_eq!(reported, 400.0);
    assert_eq!(sent.len(), 1);
}

// ---- port.recall-restore ------------------------------------------------------------------

const RECALL: &str = "## Recalled during this task\n\nThe ferry timetable is in harbour.csv.";

fn parsed(json: &str) -> Message {
    let value = sb_js::json::parse(json).unwrap();
    Rc::new(value.as_object().unwrap().clone())
}

/// A history whose recall sits in an old turn, ending on the tool-result turn about to be sent.
/// `padding` turn pairs sit between, so that the real trim has something to drop.
fn history_with_old_recall(ctx: &EngineRunContext, padding: usize) -> Vec<Message> {
    let mut messages = vec![user("Plan the crossing")];
    ctx.recall_ledger
        .borrow_mut()
        .add(&mut messages, &RECALL.into())
        .unwrap();
    for _ in 0..padding {
        messages.push(parsed(r#"{"role":"assistant","content":"noted"}"#));
        messages.push(parsed(r#"{"role":"user","content":"go on"}"#));
    }
    messages.push(parsed(
        r#"{"role":"assistant","content":"Reading","tool_calls":[{"id":"c1","name":"file_read","input":{}}]}"#,
    ));
    messages.push(parsed(
        r#"{"role":"user","content":[{"type":"tool_result","tool_use_id":"c1","content":"ok"}]}"#,
    ));
    messages
}

async fn recall_run(padding: usize, compaction: bool) -> (usize, SessionRef) {
    let world = World::new();
    let port = world.port();
    setup(&port).await;
    if compaction {
        *world.compact.borrow_mut() = Some(Box::new(|s: &SessionRef| {
            let mut s = s.borrow_mut();
            let last = s.messages.last().cloned().unwrap();
            s.messages = vec![user("[Compacted conversation summary]"), last];
        }));
    }
    let session = session();
    let filled = session.clone();
    world.with_run_context(&port, move |ctx| {
        filled.borrow_mut().messages = history_with_old_recall(ctx, padding);
    });
    let before = session.borrow().messages.len();
    if compaction {
        port.port
            .maybe_compact_session(&session, "mock", Some("default"), &"sys".into(), 0.0)
            .unwrap();
    } else {
        port.port
            .trim_context_window(&session, TrimMode::Background)
            .unwrap();
    }
    (before, session)
}

fn holds(m: &Message, needle: &str) -> bool {
    sb_js::json::stringify(&Value::Object((**m).clone()))
        .unwrap()
        .contains(needle)
}

#[test]
fn a_recall_the_context_window_trim_dropped_is_put_back() {
    run(async {
        let (before, session) = recall_run(200, false).await;
        let messages = &session.borrow().messages;
        assert!(messages.len() < before);
        assert!(
            !messages
                .iter()
                .any(|m| text(content(m)).starts_with("Plan the crossing"))
        );
        assert!(holds(messages.last().unwrap(), "harbour.csv"));
    });
}

#[test]
fn a_recall_compaction_dropped_is_put_back() {
    run(async {
        let (_, session) = recall_run(0, true).await;
        let messages = &session.borrow().messages;
        assert_eq!(messages.len(), 2);
        assert!(holds(messages.last().unwrap(), "harbour.csv"));
    });
}

// ---- port.terminal-outcome ----------------------------------------------------------------

/// `(agentPhase, trajectorySuccess, creditSuccess)` of one persisted terminal.
fn settle(reason: Option<&str>) -> (AgentPhase, bool, Option<bool>) {
    let reason = reason.map(str::to_owned);
    run(async move {
        let world = World::new();
        let port = world.port();
        let setup = setup(&port).await;
        let mut state = create_initial_state("add a health bar".into());
        state.step_results = vec![StepResult {
            tool_name: "file_edit".to_owned(),
            success: true,
            summary: "edited".into(),
            timestamp: 1.0,
            error_category: None,
            input_signature: None,
            command: None,
            target_path: None,
        }];
        port.port
            .persist_terminal(PersistTerminalParams {
                state,
                setup,
                cancel_reason: None,
                terminal_status: TerminalStatus::Completed,
                terminal_reason: reason,
            })
            .await
            .unwrap();
        (
            world.metrics.ended.borrow()[0],
            world.credits.borrow()[0],
            world.cleared.borrow()[0],
        )
    })
}

#[test]
fn a_run_that_did_not_finish_is_booked_a_failure() {
    for reason in ["blocked", "self-managed-write-rejected", "max-iterations"] {
        assert_eq!(
            settle(Some(reason)),
            (AgentPhase::Failed, false, Some(false)),
            "{reason}"
        );
    }
}

#[test]
fn a_run_that_finished_is_still_booked_a_success() {
    for reason in [
        Some("done"),
        Some("end_turn"),
        Some("plan-review"),
        None,
        Some("some-future-reason"),
    ] {
        assert_eq!(
            settle(reason),
            (AgentPhase::Complete, true, Some(true)),
            "{reason:?}"
        );
    }
}

// ---- the dispatches -----------------------------------------------------------------------

fn manager() -> Rc<SessionManager> {
    session_manager(Rc::new(Channel::default()))
}

fn end_turn_params(
    mode: RunnerMode,
    prompt: &str,
    response: &str,
    chat: &str,
) -> DispatchEndTurnParams {
    DispatchEndTurnParams {
        mode,
        agent_state: state_in(prompt, AgentPhase::Executing),
        response_text: response.into(),
        chat_id: chat.to_owned(),
        session: session(),
        run_scope: None,
    }
}

/// The initial state taken through EXECUTING to REFLECTING.
fn reflecting(prompt: &str) -> AgentState {
    let initial = create_initial_state(prompt.into());
    let executing = transition_phase(&initial, AgentPhase::Executing).unwrap();
    transition_phase(&executing, AgentPhase::Reflecting).unwrap()
}

fn reflection_params(
    mode: RunnerMode,
    prompt: &str,
    decision: ReflectionDecision,
    response: &str,
    chat: &str,
) -> DispatchReflectionParams {
    DispatchReflectionParams {
        mode,
        agent_state: reflecting(prompt),
        decision,
        response_text: response.into(),
        chat_id: chat.to_owned(),
        session: session(),
        run_scope: None,
    }
}

/// How the hooked interventions answer. The default is a clean approval of `answer`.
#[derive(Clone)]
struct Script {
    clarification: (ClarificationKind, Option<&'static str>),
    verifier: (VerifierInterventionKind, Option<&'static str>),
    boundary: (Kind, &'static str),
    recovery: Option<(LoopRecoveryAction, &'static str)>,
}

fn approved(answer: &'static str) -> Script {
    Script {
        clarification: (ClarificationKind::None, None),
        verifier: (VerifierInterventionKind::Approve, None),
        boundary: (Kind::FinalAnswer, answer),
        recovery: None,
    }
}

/// Installs `script`; the count is how often a handler reached its first intervention.
fn hook(script: Script) -> Rc<Cell<u32>> {
    let handled = Rc::new(Cell::new(0));
    let count = Rc::clone(&handled);
    let Script {
        clarification: (ask, message),
        verifier: (verdict, gate),
        boundary: (kind, visible),
        recovery,
    } = script;
    let mut hooks = Hooks {
        draft_clarification: Some(Rc::new(move |_| {
            count.set(count.get() + 1);
            Some(Ok(ported_eng2_port_support::clarification(ask, message)))
        })),
        ..Hooks::default()
    };
    hooks.verifier = Some(Rc::new(move |_| Some(Ok(verifier(verdict, gate)))));
    hooks.boundary = Some(Rc::new(move |_| Some(Ok(boundary(kind, Some(visible))))));
    hooks.visible_draft = Some(Rc::new(move |_| Some(Ok(boundary(kind, Some(visible))))));
    hooks.loop_recovery = Some(Rc::new(move |_| {
        let (action, text) = recovery.unwrap_or((LoopRecoveryAction::None, ""));
        let mut out = LoopRecoveryIntervention::of(action);
        out.message = Some(text.into());
        Some(Ok(out))
    }));
    test_hooks::set(hooks);
    handled
}

async fn end_turn(
    deps: MockDeps,
    mode: RunnerMode,
    ctx: EngineRunContext,
) -> EndTurnDispatchResult {
    let params = end_turn_params(mode, "build the game", "Done.", &ctx.chat_id);
    port_dispatch_end_turn(
        Rc::new(deps) as Rc<dyn ReflectionDeps>,
        params,
        Rc::new(ctx),
    )
    .await
    .unwrap()
}

// ---- reflection.blocked-terminal ----------------------------------------------------------

fn blocked_context() -> EngineRunContext {
    let mut ctx = dispatch_context();
    ctx.chat_id = "c".to_owned();
    ctx.identity_key = "u".to_owned();
    ctx
}

/// A guard that measured a run whose 36 captured frames are identical.
fn never_drawn(root: &std::path::Path) -> Rc<StradaConformanceGuard> {
    let root = &sb_log::node_fs::canonicalize(root).unwrap();
    let guard = StradaConformanceGuard::new(
        Some(StradaDepsStatus {
            core_installed: true,
            core_path: Some("/core".into()),
            modules_installed: true,
            modules_path: Some("/modules".into()),
            mcp_installed: true,
            mcp_path: Some("/mcp".to_owned()),
            mcp_version: Value::from("1.0.0"),
            ..StradaDepsStatus::default()
        }),
        ConformanceGuardOptions {
            enabled: Some(true),
            project_path: Some(root.to_string_lossy().into_owned()),
            ..ConformanceGuardOptions::default()
        },
    );
    let picture = root.join("Assets/Art/glaze.png");
    std::fs::create_dir_all(picture.parent().unwrap()).unwrap();
    std::fs::write(&picture, "glaze").unwrap();
    std::fs::create_dir_all(root.join("Recordings")).unwrap();
    for frame in 0..36 {
        std::fs::write(
            root.join(format!("Recordings/frame_{frame:05}.png")),
            "same",
        )
        .unwrap();
    }
    let track = |tool: &str, key: &str, value: Value| {
        let call: Object = [(key, value)].into_iter().collect();
        guard
            .track_tool_call(tool, &call, false, &JsString::new(), None)
            .unwrap();
    };
    track(
        "file_write",
        "path",
        Value::from(picture.to_string_lossy().as_ref()),
    );
    track(
        "unity_playmode_verify",
        "captureFrames",
        Value::Number(60.0),
    );
    for _ in 0..40 {
        if guard.get_prompt().unwrap().is_none() {
            break;
        }
        track("file_read", "path", Value::from("a"));
    }
    assert!(!guard.unmet_delivery_conditions().unwrap().is_empty());
    Rc::new(guard)
}

async fn not_delivered(root: &std::path::Path) -> EndTurnDispatchResult {
    hook(approved("Done."));
    let mut ctx = blocked_context();
    ctx.strada_conformance = never_drawn(root);
    end_turn(reflection_deps(manager(), ""), RunnerMode::Background, ctx).await
}

#[test]
fn not_delivered_is_a_blocked_terminal_in_background() {
    run(async {
        let dir = tempfile::tempdir().unwrap();
        let out = not_delivered(dir.path()).await;
        assert!(out.final_text.to_string_lossy().contains("NOT DELIVERED"));
        assert_eq!(out.terminal_status, Some(UnfinishedStatus::Blocked));
        assert!(!out.continue_run);
    });
}

#[test]
fn a_question_keeps_saying_it_is_one() {
    run(async {
        let mut script = approved("Which palette?");
        script.clarification = (ClarificationKind::AskUser, Some("Which palette?"));
        hook(script);
        let out = end_turn(
            reflection_deps(manager(), ""),
            RunnerMode::Background,
            blocked_context(),
        )
        .await;
        assert!(out.awaits_answer);

        let dir = tempfile::tempdir().unwrap();
        assert!(!not_delivered(dir.path()).await.awaits_answer);
    });
}

/// The interventions that stop a turn on loop recovery's say.
fn looping() -> Script {
    let mut script = approved("Done.");
    script.clarification = (ClarificationKind::Continue, Some("look again"));
    script.recovery = Some((LoopRecoveryAction::Blocked, "stopped: repeating itself"));
    script
}

#[test]
fn a_loop_detected_stop_is_a_blocked_terminal_in_background() {
    run(async {
        hook(looping());
        let out = end_turn(
            reflection_deps(manager(), ""),
            RunnerMode::Background,
            blocked_context(),
        )
        .await;
        assert_eq!(out.final_text, JsString::from("stopped: repeating itself"));
        assert_eq!(out.terminal_status, Some(UnfinishedStatus::Blocked));
    });
}

/// Adds a call of `tool` and its result to the context's session.
fn called(ctx: &EngineRunContext, id: &str, tool: &str, result: &str, is_error: bool) {
    let messages = &mut ctx.session.borrow_mut().messages;
    messages.push(parsed(&format!(
        r#"{{"role":"assistant","content":"","tool_calls":[{{"id":"{id}","name":"{tool}","input":{{}}}}]}}"#
    )));
    messages.push(parsed(&format!(
        r#"{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"{id}","content":"{result}","is_error":{is_error}}}]}}"#
    )));
}

fn rejected_context() -> EngineRunContext {
    let ctx = blocked_context();
    called(
        &ctx,
        "t1",
        "shell_exec",
        "Self-managed write review rejected for 'shell_exec': The write was blocked by safety review. Choose a safer bounded operation.",
        true,
    );
    ctx
}

#[test]
fn a_rejected_write_acknowledged_with_done_is_a_blocked_terminal() {
    run(async {
        let handled = hook(approved("Done."));
        let out = end_turn(
            reflection_deps(manager(), ""),
            RunnerMode::Background,
            rejected_context(),
        )
        .await;
        assert_eq!(handled.get(), 0, "no handler runs");
        assert!(
            out.final_text
                .to_string_lossy()
                .contains("blocked by safety review")
        );
        assert_eq!(out.terminal_status, Some(UnfinishedStatus::Blocked));
    });
}

#[test]
fn only_an_explicit_read_only_false_makes_a_tool_a_writer() {
    run(async {
        let mut seen = Vec::new();
        for tool in ["file_write", "file_read", "unknown_tool"] {
            let handled = hook(approved("ok"));
            let mut deps = reflection_deps(manager(), "");
            deps.clarification = Rc::new(|| {
                Ok(clarification_context(vec![
                    ("file_write", Some(false)),
                    ("file_read", None),
                ]))
            });
            let ctx = rejected_context();
            called(&ctx, "t2", tool, "ok", false);
            end_turn(deps, RunnerMode::Background, ctx).await;
            // A later success of a writer answers the refusal, and the handler runs.
            seen.push((tool, handled.get() > 0));
        }
        assert_eq!(
            seen,
            [
                ("file_write", true),
                ("file_read", false),
                ("unknown_tool", false)
            ]
        );
    });
}

#[test]
fn a_failed_settlement_is_still_failed() {
    run(async {
        let mut script = approved("could not");
        script.boundary = (Kind::TerminalFailure, "could not");
        hook(script);
        let out = end_turn(
            reflection_deps(manager(), ""),
            RunnerMode::Background,
            blocked_context(),
        )
        .await;
        assert_eq!(out.terminal_status, Some(UnfinishedStatus::Failed));
    });
}

#[test]
fn a_clean_completion_carries_no_terminal_status() {
    run(async {
        hook(approved("Shipped."));
        let out = end_turn(
            reflection_deps(manager(), ""),
            RunnerMode::Background,
            blocked_context(),
        )
        .await;
        assert_eq!(out.final_text, JsString::from("Shipped."));
        assert_eq!(out.terminal_status, None);
    });
}

#[test]
fn an_interactive_block_keeps_the_spines_default() {
    run(async {
        let mut script = approved("Done.");
        script.verifier = (VerifierInterventionKind::Continue, Some("check it"));
        script.recovery = Some((LoopRecoveryAction::Blocked, "stopped"));
        hook(script);
        let out = end_turn(
            reflection_deps(manager(), ""),
            RunnerMode::Interactive,
            blocked_context(),
        )
        .await;
        assert_eq!(out.final_text, JsString::from("stopped"));
        assert_eq!(out.terminal_status, None);

        let rejected = end_turn(
            reflection_deps(manager(), ""),
            RunnerMode::Interactive,
            rejected_context(),
        )
        .await;
        assert!(
            rejected
                .final_text
                .to_string_lossy()
                .contains("blocked by safety review")
        );
        assert_eq!(rejected.terminal_status, None);
    });
}

// ---- reflection.question ------------------------------------------------------------------

async fn reflect(decision: ReflectionDecision) -> ReflectionDispatchResult {
    let mut ctx = blocked_context();
    ctx.request_text = "build the orchard game".into();
    let params = reflection_params(
        RunnerMode::Background,
        "build the orchard game",
        decision,
        "Seeds or seasons?",
        "c",
    );
    port_dispatch_reflection(
        Rc::new(reflection_deps(manager(), "synthesized")) as Rc<dyn ReflectionDeps>,
        params,
        Rc::new(ctx),
    )
    .await
    .unwrap()
}

/// `draft_clarification` asks `ask`; the boundary answers `boundaries(call)`.
fn hook_question(
    ask: ClarificationKind,
    boundaries: impl Fn(u32) -> (Kind, Option<&'static str>) + 'static,
) {
    let calls = Cell::new(0);
    let mut hooks = Hooks {
        draft_clarification: Some(Rc::new(move |_| {
            Some(Ok(ported_eng2_port_support::clarification(
                ask,
                Some("Seeds or seasons?"),
            )))
        })),
        ..Hooks::default()
    };
    hooks.verifier = Some(Rc::new(|_| {
        Some(Ok(verifier(VerifierInterventionKind::Approve, None)))
    }));
    hooks.boundary = Some(Rc::new(move |_| {
        calls.set(calls.get() + 1);
        let (kind, visible) = boundaries(calls.get());
        Some(Ok(boundary(kind, visible)))
    }));
    test_hooks::set(hooks);
}

#[test]
fn a_question_while_reflecting_says_it_asked() {
    run(async {
        for decision in [ReflectionDecision::Done, ReflectionDecision::Continue] {
            hook_question(ClarificationKind::AskUser, |_| (Kind::FinalAnswer, None));
            let out = reflect(decision).await;
            assert!(out.terminal, "{decision:?}");
            assert_eq!(out.reason.as_deref(), Some("blocked"), "{decision:?}");
            assert!(out.awaits_answer, "{decision:?}");
        }
    });
}

#[test]
fn a_plan_put_up_for_review_counts_as_a_question() {
    run(async {
        let review = (Kind::PlanReview, Some("Here is the plan. Proceed?"));
        for first_at in [1, 2] {
            hook_question(ClarificationKind::None, move |call| {
                if call < first_at {
                    (Kind::FinalAnswer, None)
                } else {
                    review
                }
            });
            let out = reflect(ReflectionDecision::Done).await;
            assert_eq!(out.reason.as_deref(), Some("blocked"), "{first_at}");
            assert!(out.awaits_answer, "{first_at}");
        }
    });
}

#[test]
fn a_run_that_could_not_finish_does_not_claim_a_question() {
    run(async {
        hook_question(ClarificationKind::None, |_| {
            (Kind::TerminalFailure, Some("I could not build it."))
        });
        let out = reflect(ReflectionDecision::Done).await;
        assert_eq!(out.reason.as_deref(), Some("failed"));
        assert!(!out.awaits_answer);
    });
}

// ---- reflection.replan-request ------------------------------------------------------------

const SAID_PLAN: &str = "Show me the plan before you change anything in the invoice exporter";
const REPLAN_PROMPT: &str = "Please create a new plan.";
const PLAN_DRAFT: &str =
    "## Plan\n1. Read the exporter module\n2. Add the CSV option\n3. Run the tests";

fn replan_context(session: SessionRef) -> Rc<EngineRunContext> {
    let mut ctx = dispatch_context();
    ctx.session = session;
    ctx.request_text = SAID_PLAN.into();
    ctx.identity_key = "id-1".to_owned();
    ctx.user_id = Some("user-1".to_owned());
    Rc::new(ctx)
}

/// The state an accepted REPLAN leaves, having run it on `ctx`.
async fn replan(deps: &Rc<MockDeps>, ctx: &Rc<EngineRunContext>, mode: RunnerMode) -> AgentState {
    let params = reflection_params(
        mode,
        SAID_PLAN,
        ReflectionDecision::Replan,
        "The CSV option needs a new approach.",
        "chat-1",
    );
    let out = port_dispatch_reflection(
        Rc::clone(deps) as Rc<dyn ReflectionDeps>,
        params,
        Rc::clone(ctx),
    )
    .await
    .unwrap();
    assert_eq!(out.agent_state.phase, AgentPhase::Replanning);
    out.agent_state
}

fn said(manager: &SessionManager) -> SessionRef {
    let session = manager.get_or_create_session("chat-1").unwrap();
    manager.append_visible_user_message(&session, SAID_PLAN);
    session
}

fn assert_last_turn_is_the_replan_prompt(session: &SessionRef) {
    let last = session.borrow().messages.last().cloned().unwrap();
    assert_eq!(role_of(&last), "user");
    assert_eq!(text(content(&last)), REPLAN_PROMPT);
}

#[test]
fn an_interactive_replan_prompt_is_passed_over_by_the_read() {
    run(async {
        let manager = manager();
        let session = said(&manager);
        let deps = Rc::new(reflection_deps(Rc::clone(&manager), ""));
        replan(
            &deps,
            &replan_context(session.clone()),
            RunnerMode::Interactive,
        )
        .await;

        assert_last_turn_is_the_replan_prompt(&session);
        let message = manager.extract_last_user_message(&session).unwrap();
        assert_eq!(message, JsString::from(SAID_PLAN));
        let read = manager
            .extract_last_user_content(&session)
            .unwrap()
            .unwrap();
        assert_eq!(text(&read), SAID_PLAN);
    });
}

#[test]
fn a_background_replan_prompt_is_passed_over_too() {
    run(async {
        let manager = manager();
        let session = said(&manager);
        let deps = Rc::new(reflection_deps(Rc::clone(&manager), ""));
        replan(
            &deps,
            &replan_context(session.clone()),
            RunnerMode::Background,
        )
        .await;

        assert_last_turn_is_the_replan_prompt(&session);
        let message = manager.extract_last_user_message(&session).unwrap();
        assert_eq!(message, JsString::from(SAID_PLAN));
    });
}

#[test]
fn a_replanned_plan_is_presented_for_review_again() {
    run(async {
        let manager = manager();
        let session = said(&manager);
        let reviews = Rc::new(RefCell::new(Vec::<String>::new()));
        let sink = Rc::clone(&reviews);
        let mut deps = reflection_deps(Rc::clone(&manager), "");
        deps.require_plan_review = Rc::new(move |_, _, plan, _| {
            sink.borrow_mut().push(plan.to_string_lossy());
            Ok(())
        });
        let deps = Rc::new(deps);
        let ctx = replan_context(session);
        let state = replan(&deps, &ctx, RunnerMode::Interactive).await;

        let out = port_handle_plan_phase(
            Rc::clone(&deps) as Rc<dyn ReflectionDeps>,
            PlanPhaseParams {
                mode: RunnerMode::Interactive,
                agent_state: state,
                response_text: PLAN_DRAFT.into(),
                provider_name: "p".to_owned(),
                model_id: Some("m".to_owned()),
                chat_id: "chat-1".to_owned(),
                tool_call_count: 0.0,
            },
            ctx,
        )
        .await
        .unwrap();

        assert!(matches!(
            out.r#yield,
            Some(PlanPhaseYield::PlanReview { .. })
        ));
        assert_eq!(reviews.borrow().len(), 1);
        assert!(!reviews.borrow()[0].contains(REPLAN_PROMPT));
    });
}

#[test]
fn proactive_decomposition_in_replanning_reads_the_persons_request() {
    run(async {
        let world = World::new();
        let session = said(&world.manager);
        let deps = Rc::new(reflection_deps(Rc::clone(&world.manager), ""));
        let state = replan(&deps, &replan_context(session), RunnerMode::Interactive).await;
        let port = world.port();
        setup(&port).await;

        port.port
            .decompose_goals_if_planning(GoalDecompositionParams {
                agent_state: state,
                response_text: PLAN_DRAFT.into(),
                chat_id: "chat-1".to_owned(),
                signal: None,
            })
            .await
            .unwrap();

        assert_eq!(*world.proactive.borrow(), [JsString::from(SAID_PLAN)]);
    });
}

// ---- reflection.unverified-notice ---------------------------------------------------------

const STARTED_AT: f64 = 1_700_000_000_000.0;
const NOTICE: &str = "Not verified: file_write README.md/lantern.txt failed (Error: could not write file (ENOTDIR)): README.md is a file, so that path cannot exist. Then file_write wrote notes/lantern.txt, the same file name in another directory.";
const ANSWER: &str = "Wrote notes/lantern.txt.";

fn noted() -> String {
    format!("{ANSWER}\n\n{NOTICE}")
}

fn record_notice(started_at: f64) {
    record_unverified_notice(&unverifiable_run_key("c", started_at), Some(&NOTICE.into()));
}

struct Noted {
    channel: Rc<Channel>,
    manager: Rc<SessionManager>,
    session: SessionRef,
    final_text: String,
}

impl Noted {
    /// The `(role, content)` of each visible message, which holds nothing else.
    fn visible(&self) -> Vec<(String, String)> {
        self.manager
            .get_visible_transcript(&self.session)
            .iter()
            .map(|m| (role_of(m), text(content(m))))
            .collect()
    }
}

/// One dispatch of the lantern note: an end turn, or a reflection's DONE.
async fn lantern(mode: RunnerMode, reflecting: bool, answer: &'static str) -> Noted {
    hook(approved(answer));
    let channel = Rc::new(Channel::default());
    let manager = session_manager(Rc::clone(&channel));
    let session = session();
    let mut ctx = blocked_context();
    ctx.session = session.clone();
    ctx.task_started_at_ms = STARTED_AT;
    let ctx = Rc::new(ctx);
    let deps = Rc::new(reflection_deps(Rc::clone(&manager), "")) as Rc<dyn ReflectionDeps>;
    let prompt = "write the lantern note";
    let final_text = {
        if reflecting {
            let params = reflection_params(mode, prompt, ReflectionDecision::Done, ANSWER, "c");
            port_dispatch_reflection(deps, params, ctx).await.unwrap();
            String::new()
        } else {
            let params = end_turn_params(mode, prompt, ANSWER, "c");
            let out = port_dispatch_end_turn(deps, params, ctx).await.unwrap();
            out.final_text.to_string_lossy()
        }
    };
    Noted {
        channel,
        manager,
        session,
        final_text,
    }
}

#[test]
fn an_interactive_end_turn_sends_the_answer_with_the_notice() {
    run(async {
        reset_unverifiable_state();
        record_notice(STARTED_AT);
        let out = lantern(RunnerMode::Interactive, false, ANSWER).await;
        assert_eq!(sent_texts(&out.channel)[0], noted());
        assert_eq!(out.final_text, noted());
        assert_eq!(take_unverified_notice("c", STARTED_AT), None);
    });
}

#[test]
fn a_background_end_turn_puts_the_notice_on_the_recorded_answer() {
    run(async {
        reset_unverifiable_state();
        record_notice(STARTED_AT);
        let out = lantern(RunnerMode::Background, false, ANSWER).await;
        assert_eq!(out.visible(), [("assistant".to_owned(), noted())]);
        assert_eq!(
            out.manager.get_visible_transcript(&out.session)[0].len(),
            2,
            "role and content"
        );
        let visible = out.manager.get_visible_transcript(&out.session);
        assert_eq!(out.session.borrow().messages, visible);
    });
}

#[test]
fn a_background_end_turn_whose_handler_recorded_nothing_records_it_with_the_notice() {
    run(async {
        reset_unverifiable_state();
        record_notice(STARTED_AT);
        // The real handler records every answer but an empty one, for which it returns its own text.
        let out = lantern(RunnerMode::Background, false, "").await;
        let expected = format!("Task completed without output.\n\n{NOTICE}");
        assert_eq!(out.visible(), [("assistant".to_owned(), expected)]);
    });
}

#[test]
fn a_reflection_done_carries_the_notice_on_both_paths() {
    run(async {
        reset_unverifiable_state();
        record_notice(STARTED_AT);
        let interactive = lantern(RunnerMode::Interactive, true, ANSWER).await;
        assert_eq!(sent_texts(&interactive.channel)[0], noted());

        record_notice(STARTED_AT);
        let background = lantern(RunnerMode::Background, true, ANSWER).await;
        assert_eq!(background.visible(), [("assistant".to_owned(), noted())]);
    });
}

#[test]
fn without_a_notice_for_the_run_the_answer_is_unchanged() {
    run(async {
        reset_unverifiable_state();
        record_notice(STARTED_AT + 1.0);
        let out = lantern(RunnerMode::Interactive, false, ANSWER).await;
        assert_eq!(out.final_text, ANSWER);
    });
}

// ---- reflection.workspace-lease -----------------------------------------------------------

struct Lease;

#[async_trait::async_trait(?Send)]
impl WorkspaceLease for Lease {
    fn id(&self) -> String {
        "lease-1".to_owned()
    }
    fn kind(&self) -> WorkspaceLeaseKind {
        unreachable!()
    }
    fn source_root(&self) -> String {
        "/project".to_owned()
    }
    fn lease_root(&self) -> String {
        unreachable!()
    }
    fn path(&self) -> String {
        "/leases/task-1".to_owned()
    }
    fn label(&self) -> Option<String> {
        None
    }
    fn worker_id(&self) -> Option<String> {
        None
    }
    fn created_at(&self) -> f64 {
        0.0
    }
    async fn commit(&self) -> Result<WorkspaceCommitResult, AppError> {
        unreachable!()
    }
    async fn release(&self) -> Result<(), AppError> {
        unreachable!()
    }
}

/// A run's scope that is only ever told apart from others.
struct Scope;

impl ParentRun for Scope {
    fn signal(&self) -> sb_rt::AbortSignal {
        unreachable!("only its identity is read")
    }
    fn budget(&self) -> Rc<dyn sb_contracts::agent_core::control::budget::Budget> {
        unreachable!("only its identity is read")
    }
    fn clock_view(&self) -> Rc<dyn sb_contracts::agent_core::control::run_clock::RunClockView> {
        unreachable!("only its identity is read")
    }
    fn metric_id(&self) -> Option<String> {
        None
    }
    fn instinct_user_id(&self) -> Option<String> {
        None
    }
}

type Lent = (Option<Rc<dyn WorkspaceLease>>, Option<Rc<dyn ParentRun>>);

/// What loop recovery was handed by one dispatch: an end turn without `decision`.
async fn lent(
    decision: Option<ReflectionDecision>,
    lease: Option<Rc<dyn WorkspaceLease>>,
    scope: Option<Rc<dyn ParentRun>>,
) -> Lent {
    let seen: Rc<RefCell<Vec<Lent>>> = Rc::default();
    let sink = Rc::clone(&seen);
    let mut hooks = Hooks {
        draft_clarification: Some(Rc::new(|_| {
            Some(Ok(ported_eng2_port_support::clarification(
                ClarificationKind::None,
                None,
            )))
        })),
        ..Hooks::default()
    };
    hooks.boundary = Some(Rc::new(|_| {
        Some(Ok(boundary(Kind::FinalAnswer, Some("ok"))))
    }));
    hooks.verifier = Some(Rc::new(|_| {
        Some(Ok(verifier(
            VerifierInterventionKind::Continue,
            Some("check it"),
        )))
    }));
    hooks.loop_recovery = Some(Rc::new(move |p| {
        sink.borrow_mut()
            .push((p.workspace_lease.clone(), p.parent_run.clone()));
        Some(Ok(LoopRecoveryIntervention::of(LoopRecoveryAction::None)))
    }));
    test_hooks::set(hooks);

    let mut ctx = blocked_context();
    ctx.workspace_lease = lease;
    let ctx = Rc::new(ctx);
    let deps = Rc::new(reflection_deps(manager(), "")) as Rc<dyn ReflectionDeps>;
    let prompt = "build the board";
    {
        match decision {
            Some(decision) => {
                let mut params =
                    reflection_params(RunnerMode::Background, prompt, decision, "Done.", "c");
                params.run_scope = scope;
                port_dispatch_reflection(deps, params, ctx).await.unwrap();
            }
            None => {
                let mut params = end_turn_params(RunnerMode::Background, prompt, "Done.", "c");
                params.run_scope = scope;
                port_dispatch_end_turn(deps, params, ctx).await.unwrap();
            }
        }
    }
    let seen = seen.borrow();
    assert_eq!(seen.len(), 1);
    seen[0].clone()
}

const BOTH: [Option<ReflectionDecision>; 2] = [
    Some(ReflectionDecision::Done),
    Some(ReflectionDecision::Continue),
];

async fn assert_lease(decision: Option<ReflectionDecision>) {
    let lease: Rc<dyn WorkspaceLease> = Rc::new(Lease);
    let (handed, _) = lent(decision, Some(Rc::clone(&lease)), None).await;
    assert!(Rc::ptr_eq(&handed.unwrap(), &lease), "{decision:?}");
}

async fn assert_scope(decision: Option<ReflectionDecision>) {
    let scope: Rc<dyn ParentRun> = Rc::new(Scope);
    let (_, handed) = lent(decision, Some(Rc::new(Lease)), Some(Rc::clone(&scope))).await;
    assert!(Rc::ptr_eq(&handed.unwrap(), &scope), "{decision:?}");
}

#[test]
fn the_background_end_turn_carries_the_runs_lease() {
    run(async {
        assert_lease(None).await;
    });
}

#[test]
fn the_background_reflection_carries_the_runs_lease() {
    run(async {
        for decision in BOTH {
            assert_lease(decision).await;
        }
    });
}

#[test]
fn a_run_without_a_lease_hands_none_on() {
    run(async {
        assert!(lent(None, None, None).await.0.is_none());
    });
}

#[test]
fn the_end_turn_carries_the_runs_scope() {
    run(async {
        assert_scope(None).await;
    });
}

#[test]
fn the_reflection_carries_the_runs_scope() {
    run(async {
        for decision in BOTH {
            assert_scope(decision).await;
        }
    });
}

// ---- reflection.goal-handoff-content ------------------------------------------------------

const SAID: &str = "build the dawn watering reminder";

/// `taskManager.submit`, recording the prompt and options.
struct Tasks {
    handed_off: &'static str,
    submitted: RefCell<Vec<(String, TaskControlSubmitOptions)>>,
}

impl TaskControl for Tasks {
    fn submit(
        &self,
        chat_id: String,
        channel_type: String,
        prompt: String,
        options: Option<TaskControlSubmitOptions>,
    ) -> Result<Task, AppError> {
        self.submitted.borrow_mut().push((prompt, options.unwrap()));
        Ok(Task {
            estimated_cost_usd: None,
            id: self.handed_off.to_owned(),
            chat_id,
            channel_type,
            conversation_id: None,
            monitor_scope: None,
            user_id: None,
            goal_root_id: None,
            agent_id: None,
            campaign_id: None,
            title: JsString::new(),
            status: TaskStatus::Pending,
            prompt: JsString::new(),
            result: None,
            verification: None,
            error: None,
            progress: Vec::new(),
            created_at: 0.0,
            updated_at: 0.0,
            cancel_reason: None,
            completed_at: None,
            parent_id: None,
            origin: None::<TaskOrigin>,
            trigger_name: None,
            workspace_policy: None,
            supervisor_mode: None,
            goal_tree: None,
            force_shared_planning: None,
            user_content: None,
            attachments: None,
            orchestrator: None,
        })
    }
    fn get_status(&self, _task_id: String) -> Result<Option<Task>, AppError> {
        Ok(None)
    }
    fn list_active_tasks(&self, _chat_id: String) -> Result<Vec<Task>, AppError> {
        Ok(Vec::new())
    }
    fn list_all_active_tasks(&self) -> Result<Vec<Task>, AppError> {
        Ok(Vec::new())
    }
    fn fail(&self, _task_id: String, _error: String) -> Result<(), AppError> {
        Ok(())
    }
}

fn goal_block() -> String {
    format!(
        "```goal\n{}\n```",
        r#"{"isGoal":true,"estimatedMinutes":10,"nodes":[{"id":"a","task":"Add the reminder schedule","dependsOn":[]},{"id":"b","task":"Wire the reminder to the dawn event","dependsOn":["a"]}]}"#
    )
}

fn tool_turn() -> Vec<Message> {
    vec![
        parsed(
            r#"{"role":"assistant","content":"","tool_calls":[{"id":"t1","name":"file_read","input":{}}]}"#,
        ),
        parsed(
            r###"{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"},{"type":"text","text":"## Plan State\n- step 1 pending"}]}"###,
        ),
    ]
}

#[derive(Clone, Copy)]
struct Run {
    mode: ToolExecutionMode,
    task_run_id: &'static str,
    handed_off: &'static str,
}

const INTERACTIVE_RUN: Run = Run {
    mode: ToolExecutionMode::Interactive,
    task_run_id: "run-1",
    handed_off: "task-child",
};

fn chat_work() -> ChatWork {
    let db = sb_sqlite::Db::spawn().unwrap();
    let connection = db.open(":memory:").unwrap();
    let store = Rc::new(ChatWorkStore::new(db, connection).unwrap());
    Rc::new(move || Ok(Rc::clone(&store)))
}

/// `said` is the person's turn; `before` what the session held ahead of it. Answers the prompt
/// and options the goal was handed off with.
async fn handoff(
    work: ChatWork,
    said: Value,
    before: Vec<Message>,
    after: Vec<Message>,
    at: Run,
) -> (String, TaskControlSubmitOptions) {
    let manager = manager();
    let session = manager.get_or_create_session("chat-1").unwrap();
    session.borrow_mut().messages.extend(before);
    manager.append_visible_user_message(&session, said);
    session.borrow_mut().messages.extend(after);
    let normalized = normalize_conversation(&session.borrow().messages).unwrap();
    if let Some(normalized) = normalized {
        session.borrow_mut().messages = normalized;
    }
    let tasks = Rc::new(Tasks {
        handed_off: at.handed_off,
        submitted: RefCell::default(),
    });
    let mut deps = reflection_deps(manager, "");
    deps.task_manager = Some(Rc::clone(&tasks) as Rc<dyn TaskControl>);
    deps.task_context = Some(TaskContextView {
        identity_key: None,
        task_run_id: Some(at.task_run_id.to_owned()),
    });
    deps.chat_work = work;
    let mut ctx = dispatch_context();
    ctx.session = session;
    ctx.chat_id = "chat-1".to_owned();
    ctx.conversation_scope = Some("chat-1".to_owned());
    ctx.identity_key = "id-1".to_owned();
    ctx.user_id = Some("sender-1".to_owned());
    ctx.tool_exec_mode = at.mode;
    let params = PlanPhaseParams {
        mode: RunnerMode::Interactive,
        agent_state: create_initial_state(SAID.into()),
        response_text: format!("Here is the plan.\n{}", goal_block())
            .as_str()
            .into(),
        provider_name: "p".to_owned(),
        model_id: None,
        chat_id: "chat-1".to_owned(),
        tool_call_count: 0.0,
    };
    assert_eq!(params.agent_state.phase, AgentPhase::Planning);

    let result = port_handle_plan_phase(
        Rc::new(deps) as Rc<dyn ReflectionDeps>,
        params,
        Rc::new(ctx),
    )
    .await
    .unwrap();
    assert!(matches!(
        result.r#yield,
        Some(PlanPhaseYield::GoalHandoff { .. })
    ));
    let submitted = tasks.submitted.borrow();
    assert_eq!(submitted.len(), 1);
    submitted[0].clone()
}

fn assert_plain_handoff((prompt, options): (String, TaskControlSubmitOptions)) {
    assert_eq!(prompt, SAID);
    assert!(matches!(
        options.user_content,
        Some(TaskControlSubmitOptionsUserContent::V0(ref sent)) if **sent == SAID
    ));
    assert_eq!(options.force_shared_planning, None);
    assert!(options.goal_tree.is_some());
}

#[test]
fn a_handoff_submits_the_persons_content_and_builds_the_goal_tree() {
    run(async {
        let submitted = handoff(
            chat_work(),
            SAID.into(),
            Vec::new(),
            tool_turn(),
            INTERACTIVE_RUN,
        )
        .await;
        // Every text the options hold: the content, the goal tree and the ids.
        let options = &submitted.1;
        let Some(TaskControlSubmitOptionsUserContent::V0(sent)) = &options.user_content else {
            panic!("the content is the person's text");
        };
        let held = format!(
            "{sent} {:?} {:?} {:?}",
            options.goal_tree, options.conversation_id, options.user_id
        );
        assert!(!held.contains("Plan State"));
        assert_plain_handoff(submitted);
    });
}

#[test]
fn a_handoff_after_an_unanswered_call_keeps_the_persons_turn() {
    run(async {
        let dangling = vec![
            parsed(r#"{"role":"user","content":"an earlier request"}"#),
            parsed(
                r#"{"role":"assistant","content":"","tool_calls":[{"id":"t0","name":"file_read","input":{}}]}"#,
            ),
        ];
        assert_plain_handoff(
            handoff(
                chat_work(),
                SAID.into(),
                dangling,
                Vec::new(),
                INTERACTIVE_RUN,
            )
            .await,
        );
    });
}

#[test]
fn the_persons_own_image_is_still_rich_input() {
    run(async {
        let said = sb_js::json::parse(&format!(
            r#"[{{"type":"text","text":"{SAID}"}},{{"type":"image","source":{{"type":"url","url":"https://example.com/greenhouse.png"}}}}]"#
        ))
        .unwrap();
        let ConversationMessage::User(expected) = to_contract(&user(said.clone())) else {
            unreachable!()
        };
        let UserContent::Blocks(expected) = expected.content else {
            unreachable!()
        };
        assert_eq!(expected.len(), 2);
        let shown = format!("{expected:?}");
        assert!(shown.contains(SAID) && shown.contains("https://example.com/greenhouse.png"));

        let (prompt, options) =
            handoff(chat_work(), said, Vec::new(), tool_turn(), INTERACTIVE_RUN).await;

        assert_eq!(prompt, SAID);
        assert!(matches!(
            options.user_content,
            Some(TaskControlSubmitOptionsUserContent::Array(ref sent)) if **sent == expected
        ));
        assert_eq!(options.force_shared_planning, Some(true));
        assert!(options.goal_tree.is_none());
    });
}

async fn handed_off(work: &ChatWork, at: Run) {
    handoff(Rc::clone(work), SAID.into(), Vec::new(), tool_turn(), at).await;
}

fn background(task_run_id: &'static str, handed_off: &'static str) -> Run {
    Run {
        mode: ToolExecutionMode::Background,
        task_run_id,
        handed_off,
    }
}

fn waiting(work: &ChatWork, id: &str) -> Option<Option<String>> {
    waiting_person_of(work, Some(id))
        .unwrap()
        .map(|p| p.user_id)
}

fn note(work: &ChatWork, id: &str, sender: &str) {
    note_waiting_person(work, id, None, None, Some(sender)).unwrap();
}

fn lineage(work: &ChatWork, id: &str) -> (String, String) {
    let lineage = work().unwrap().lineage_of(id).unwrap().unwrap();
    (lineage.root, lineage.sender)
}

#[test]
fn an_interactive_runs_sender_may_be_asked() {
    run(async {
        let work = chat_work();
        handed_off(
            &work,
            Run {
                mode: ToolExecutionMode::Interactive,
                task_run_id: "run-i",
                handed_off: "child-i",
            },
        )
        .await;
        assert_eq!(waiting(&work, "child-i"), Some(Some("sender-1".to_owned())));
    });
}

#[test]
fn a_background_runs_sender_is_passed_on_and_nobody_when_it_had_none() {
    run(async {
        let work = chat_work();
        note(&work, "chat-task", "sender-2");
        handed_off(&work, background("chat-task", "child-of-chat")).await;
        handed_off(&work, background("daemon-task", "child-of-daemon")).await;

        assert_eq!(
            waiting(&work, "child-of-chat"),
            Some(Some("sender-2".to_owned()))
        );
        assert_eq!(waiting(&work, "child-of-daemon"), None);
    });
}

#[test]
fn a_handed_off_task_belongs_to_the_current_tasks_lineage() {
    run(async {
        let work = chat_work();
        note(&work, "asked-task", "sender-3");
        handed_off(&work, background("asked-task", "child-of-asked")).await;

        assert_eq!(
            lineage(&work, "child-of-asked"),
            ("asked-task".to_owned(), "sender-3".to_owned())
        );
    });
}

struct Quiet;
impl ChatChannel for Quiet {}
impl AutonomyPolicy for Quiet {
    fn is_autonomous_active(&self, _chat_id: &str, _user_id: Option<&str>) -> bool {
        false
    }
}

fn host(work: &ChatWork) -> ChatWriteHost {
    ChatWriteHost {
        channel: Rc::new(Quiet),
        can_request_confirmation: None,
        dm_policy: Rc::new(Quiet),
        profiles: None,
        autonomous_default: AutonomousDefaultOptions {
            enabled: false,
            hours: 24.0,
            now: None,
        },
        require_confirmation: false,
        source_project_path: String::new(),
        chat_work: Rc::clone(work),
        random_uuid: Rc::new(|| "uuid-1".to_owned()),
    }
}

#[test]
fn a_task_handed_off_by_a_rerun_or_an_answer_stays_in_its_lineage() {
    for (continuing, root, child) in [
        (Some("rerun-of"), "rerun-of", "child-of-rerun-of"),
        (None, "run:fresh-run", "child-of-run:fresh-run"),
    ] {
        run(async move {
            let work = chat_work();
            if let Some(continuing) = continuing {
                note(&work, continuing, "sender-1");
            }
            work()
                .unwrap()
                .set_closed(root, Some(ClosedState::Refused))
                .unwrap();
            let inner = Rc::clone(&work);
            let answered = move || async move {
                let context = ChatWorkContext {
                    chat_id: "chat-1".to_owned(),
                    user_id: Some("sender-1".to_owned()),
                    task_run_id: Some("fresh-run".to_owned()),
                    identity_key: None,
                    answering: true,
                };
                let host = host(&inner);
                let work = Rc::clone(&inner);
                with_chat_work(&inner, host, context, move || async move {
                    handed_off(
                        &work,
                        Run {
                            mode: ToolExecutionMode::Interactive,
                            task_run_id: "fresh-run",
                            handed_off: child,
                        },
                    )
                    .await;
                })
                .unwrap()
                .await;
            };
            match continuing {
                Some(continuing) => in_chat_lineage(continuing, answered).await,
                None => answered().await,
            }

            assert_eq!(
                lineage(&work, child),
                (root.to_owned(), "sender-1".to_owned())
            );
        });
    }
}

// ---- shell-review-identity ----------------------------------------------------------------

struct Member(Result<&'static str, &'static str>);

#[async_trait::async_trait(?Send)]
impl IAIProvider for Member {
    fn name(&self) -> String {
        "Alpha (display label)".to_owned()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }
    async fn chat(
        &self,
        _system_prompt: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let answer = self.0.map_err(AppError::new)?;
        Ok(ProviderResponse {
            text: answer.into(),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: Some(TokenUsage {
                input_tokens: 3.0,
                output_tokens: 2.0,
                total_tokens: 5.0,
                ..TokenUsage::default()
            }),
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

type Rows = Vec<Vec<String>>;

/// A one-member chain over a local fake; the active seat is the one the chain is built for.
fn review(
    seat: &'static str,
    command: &'static str,
    answer: Result<&'static str, &'static str>,
) -> (bool, Rows, Rows) {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().to_string_lossy().into_owned();
    run(async move {
        let world = World::new();
        world.streaming.set(Some(false));
        let chain = FallbackChainProvider::new(
            vec![Rc::new(Member(answer)) as Rc<dyn IAIProvider>],
            FallbackChainOptions {
                attempt_meta: vec![ChainAttemptMeta {
                    provider: seat.to_owned(),
                    model: "large-1".to_owned(),
                    newcomer: None,
                }],
                ..FallbackChainOptions::default()
            },
            &ProviderHealthRegistry::new(Default::default(), Default::default()),
        )
        .unwrap();
        {
            let mut providers = world.providers.borrow_mut();
            providers.provider = Rc::new(chain);
            providers.seat = seat.to_owned();
            providers.model = "large-1".to_owned();
        }
        let result = review_shell_command_with_provider(
            world.clone(),
            "chat-1".to_owned(),
            command.to_owned(),
            ToolExecutionMode::Background,
            ReviewShellOptions {
                project_path: Some(project),
                ..ReviewShellOptions::default()
            },
            input(&[("command", command)]),
        )
        .await
        .unwrap();
        (
            result.approved,
            world.recorder.traces.borrow().clone(),
            world.recorder.outcomes.borrow().clone(),
        )
    })
}

#[test]
fn an_approval_names_the_served_seat_and_model() {
    let (_, traces, outcomes) = review("alpha-approve", "ls", Ok(r#"{"decision":"approve"}"#));
    assert_eq!(traces, [["alpha-approve", "large-1"]]);
    assert_eq!(outcomes, [["alpha-approve", "large-1", "approved"]]);
}

#[test]
fn a_rejection_and_its_allowlist_override_name_the_served_seat_and_model() {
    let (approved, _, outcomes) = review(
        "alpha-reject",
        "dotnet test",
        Ok(r#"{"decision":"reject"}"#),
    );
    assert!(approved);
    assert_eq!(
        outcomes,
        [
            ["alpha-reject", "large-1", "blocked"],
            ["alpha-reject", "large-1", "approved"],
        ]
    );
}

#[test]
fn a_review_nobody_answered_names_the_seat_never_the_chain() {
    let (_, _, outcomes) = review("alpha-silent", "ls", Err("401 unauthorized"));
    assert_eq!(outcomes, [["alpha-silent", "large-1", "failed"]]);
}

// ---- shell-review-task --------------------------------------------------------------------

fn task_prompt(user: Option<&str>, task: Option<&JsString>) -> String {
    review_task_prompt(user.map(JsString::from).as_ref(), task).to_string_lossy()
}

#[test]
fn the_shell_reviewer_is_told_the_users_own_message() {
    let state = create_initial_state("write the greenhouse irrigation scheduler".into());
    assert_eq!(
        task_prompt(Some("add a watering log"), Some(&state.task_description)),
        "add a watering log"
    );
}

#[test]
fn the_shell_reviewer_falls_back_to_the_task_description() {
    let state =
        create_initial_state("index the recipe archive and expose its search endpoint".into());
    assert_eq!(
        task_prompt(Some(""), Some(&state.task_description)),
        "index the recipe archive and expose its search endpoint"
    );
}

#[test]
fn the_shell_reviewers_task_is_empty_only_when_neither_exists() {
    let state = create_initial_state("".into());
    assert_eq!(task_prompt(Some(""), Some(&state.task_description)), "");
    assert_eq!(task_prompt(None, None), "");
}

// ---- setup-vault-budget -------------------------------------------------------------------

#[test]
fn the_vault_context_budget_is_configurable_floored_and_defaulted() {
    assert_eq!(vault_context_budget_tokens(Some("1500")), 1500.0);
    assert_eq!(vault_context_budget_tokens(Some("10")), 4000.0);
    assert_eq!(vault_context_budget_tokens(Some("abc")), 4000.0);
    assert_eq!(vault_context_budget_tokens(None), 4000.0);
}
