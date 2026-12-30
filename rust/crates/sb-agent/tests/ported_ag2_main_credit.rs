//! `orchestrator.test.ts`: `silentStream` on its own, the provider health it records, and the
//! run's trajectory with its in-run credit.
//!
//! The deleted no-run-clock watchdog is not ported, so every direct call of `silentStream` here
//! runs under a run clock.

#![allow(clippy::unwrap_used)]

mod ag2_main_support;

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use ag2_main_support::*;
use sb_agent::agents::orchestrator::{Orchestrator, TaskExecutionContext};
use sb_config::config::config_types::defaults::DEFAULT_TASK_CONFIG;
use sb_contracts::AppError;
use sb_contracts::agents::agent_state::StepResult;
use sb_contracts::agents::providers::provider_core_interface::{
    ProviderResponse, StopReason, TokenUsage,
};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::config::subsystem_config_types::{ChainResilienceConfig, ToolChainConfig};
use sb_contracts::learning::types::{
    ContextCondition, DEFAULT_LEARNING_CONFIG, Instinct, InstinctStats, Trajectory,
};
use sb_engine::agent_core::engine::port::TrajectoryCredit;
use sb_js::json::Object;
use sb_kernel::agent_core::control::policy::{PolicySeed, RunMode, resolve_run_budget_policy};
use sb_kernel::agent_core::control::run_clock::{RunClock, open_run_clock};
use sb_kernel::agent_core::engine::instinct_scope::instinct_scope_key;
use sb_kernel::agent_core::model::model_gateway::SilentStreamArgs;
use sb_learning::agents::trajectory_replay_retriever::{InsightsParams, TrajectoryReplayRetriever};
use sb_learning::learning::chains::chain_detector::ChainDetector;
use sb_learning::learning::pipeline::learning_pipeline::facade::LearningPipeline;
use sb_learning::learning::storage::learning_storage::{LearningStorage, TrajectoryQuery};
use sb_rt::agent_core::control::clock::SystemClock;
use sb_rt::{AbortController, AbortReason, CancelReason, ScopeLevel};
use sb_session::agents::orchestrator_session_manager::Session;
use sb_sqlite::Db;

type SessionRef = Rc<RefCell<Session>>;

// ── silentStream ──────────────────────────────────────────────────────────

fn session() -> SessionRef {
    Rc::new(RefCell::new(Session {
        messages: Vec::new(),
        visible_messages: Some(Vec::new()),
        last_activity: 0.0,
        conversation_scope: None,
        profile_key: None,
        mixed_participants: None,
        memory_owner_id: None,
        post_setup_bootstrap_delivered: None,
        last_journal_snapshot: None,
        reflection_override_count: None,
        compaction_summary: None,
        last_input_tokens: None,
        consumed_write_rejections: None,
    }))
}

/// `createRunClock` of the seed: every window the original's, the rest wide.
fn clock(window_ms: f64) -> Rc<dyn RunClock> {
    let seed = PolicySeed {
        stream_initial_timeout_ms: window_ms,
        stream_stall_timeout_ms: window_ms,
        provider_first_response_ms: window_ms,
        task_inactivity_ms: 600_000.0,
        min_inactivity_over_stream_ratio: 2.0,
        output_token_cap: 1_000_000_000.0,
        cost_cap_usd: 1_000_000.0,
        task_hard_ms: None,
    };
    let policy = resolve_run_budget_policy(RunMode::Background, &seed).policy;
    open_run_clock(Rc::new(SystemClock::new()), &policy)
}

/// An orchestrator with no tools and these stream timeouts.
fn streaming(fx: &Fixture, timeout_ms: f64) -> Rc<Orchestrator> {
    let mut options = fx.options_with(Vec::new());
    options.streaming_enabled = Some(true);
    options.stream_initial_timeout_ms = Some(timeout_ms);
    options.stream_stall_timeout_ms = Some(timeout_ms);
    Orchestrator::new(options).unwrap()
}

struct Sent<'a> {
    orch: &'a Rc<Orchestrator>,
    provider: &'a Rc<Provider>,
    session: &'a SessionRef,
}

impl Sent<'_> {
    async fn call(
        &self,
        window_ms: f64,
        signal: Option<sb_rt::AbortSignal>,
    ) -> Result<ProviderResponse, AppError> {
        let run_clock = clock(window_ms);
        let args = SilentStreamArgs {
            chat_id: "stream-chat".to_owned(),
            system_prompt: js("system"),
            session: self.session.clone(),
            provider: self.provider.clone() as Rc<dyn IAIProvider>,
            tool_definitions: Vec::new(),
            external_signal: signal,
            on_liveness: None,
            run_clock: Some(Rc::new(run_clock) as Rc<dyn Any>),
            turn_context: None,
        };
        self.orch.clone().silent_stream_for_tests(args).await
    }
}

fn contents(session: &SessionRef) -> Vec<String> {
    session
        .borrow()
        .messages
        .iter()
        .map(|m| {
            let content = m.get("content").and_then(|v| v.as_str());
            content.map(|c| c.to_string_lossy()).unwrap_or_default()
        })
        .collect()
}

/// falls back when the stream never starts
#[test]
fn falls_back_when_the_stream_never_starts() {
    run(|| async {
        let fx = Fixture::new();
        let provider = Provider::named("streaming");
        let mut fallback = response("fallback complete", Vec::new());
        fallback.usage = Some(TokenUsage {
            input_tokens: 1.0,
            output_tokens: 1.0,
            total_tokens: 2.0,
            ..TokenUsage::default()
        });
        provider
            .always(answers(fallback.clone()))
            .always_stream(hangs());
        let (orch, session) = (streaming(&fx, 50.0), session());
        let sent = Sent {
            orch: &orch,
            provider: &provider,
            session: &session,
        };
        let started = sb_rt::date_now();
        let response = sent.call(50.0, None).await.unwrap();
        assert!(sb_rt::date_now() - started <= 60.0);
        assert_eq!(response, fallback);
        assert_eq!(provider.chat_count(), 1);
    });
}

/// surfaces error to agent when both stream and fallback chat fail
#[test]
fn surfaces_the_error_when_both_stream_and_fallback_fail() {
    run(|| async {
        let fx = Fixture::new();
        let provider = Provider::named("streaming");
        provider
            .always(fails("Fallback also failed"))
            .always_stream(fails("Stream connection refused"));
        let (orch, session) = (streaming(&fx, 50.0), session());
        let sent = Sent {
            orch: &orch,
            provider: &provider,
            session: &session,
        };
        let response = sent.call(50.0, None).await.unwrap();

        assert_eq!(response.text, js(""));
        assert!(response.tool_calls.is_empty());
        let said = contents(&session);
        assert_eq!(said.len(), 1);
        assert!(said[0].contains("provider (streaming) failed"), "{said:?}");
        assert!(said[0].contains("Fallback also failed"), "{said:?}");
        assert_eq!(provider.streams().len(), 1);
        assert_eq!(provider.chat_count(), 1);
    });
}

/// run-clock path: a stream that ignores its signal still ends at the call's ceiling (measured 2026-09-08: 629 s and 1 024 s turns past a 600 s ceiling)
#[test]
fn a_stream_that_ignores_its_signal_ends_at_the_calls_ceiling() {
    run(|| async {
        let fx = Fixture::new();
        let provider = Provider::named("deaf-stream");
        provider
            .always(fails("fallback chat refused"))
            .always_stream(hangs());
        let (orch, session) = (streaming(&fx, 50.0), session());
        let sent = Sent {
            orch: &orch,
            provider: &provider,
            session: &session,
        };
        let started = sb_rt::date_now();
        // Resolved or rejected, it settles.
        let _ = sent.call(50.0, None).await;
        assert!(sb_rt::date_now() - started <= 200.0);

        let signal = provider.streams()[0].signal.clone().unwrap();
        assert!(signal.aborted());
        let reason = signal.reason().unwrap();
        let AbortReason::Cancelled(cancel) = reason else {
            panic!("not a cancel: {reason:?}");
        };
        assert!(
            matches!(
                *cancel,
                CancelReason::ProviderStall {
                    scope: ScopeLevel::Call
                } | CancelReason::HardTimeout {
                    scope: ScopeLevel::Call
                }
            ),
            "{cancel:?}"
        );
    });
}

/// rethrows without fallback or failure message when the external signal is aborted
#[test]
fn an_external_abort_is_rethrown_without_a_fallback() {
    run(|| async {
        let fx = Fixture::new();
        let provider = Provider::named("streaming");
        provider
            .always(fails("fallback should not run"))
            .always_stream(fails("This operation was aborted"));
        let (orch, session) = (streaming(&fx, 50.0), session());
        let sent = Sent {
            orch: &orch,
            provider: &provider,
            session: &session,
        };
        let controller = AbortController::new();
        controller.abort(AbortReason::Aborted);
        assert!(
            sent.call(50.0, Some(controller.signal().clone()))
                .await
                .is_err()
        );
        assert_eq!(provider.chat_count(), 0);
        assert!(session.borrow().messages.is_empty());
    });
}

// ── provider health ───────────────────────────────────────────────────────

fn last_error(fx: &Fixture, name: &str) -> String {
    let entry = fx.health.get_entry(name).unwrap();
    entry
        .0
        .as_object()
        .and_then(|o| o.get("lastError"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string_lossy())
        .unwrap_or_default()
}

/// silentStream records failure in ProviderHealthRegistry when both stream and fallback fail
#[test]
fn a_double_failure_is_recorded_in_the_health_registry() {
    run(|| async {
        let fx = Fixture::new();
        let provider = Provider::named("failing-provider");
        provider
            .always(fails("Connection refused"))
            .always_stream(fails("Stream timeout"));
        let (orch, session) = (streaming(&fx, 50.0), session());
        let sent = Sent {
            orch: &orch,
            provider: &provider,
            session: &session,
        };
        sent.call(50.0, None).await.unwrap();

        let entry = fx.health.get_entry("failing-provider").unwrap();
        assert!(entry.consecutive_failures() >= 1.0);
        let error = last_error(&fx, "failing-provider");
        assert!(error.contains("Connection refused"), "{error}");
    });
}

/// silentStream records success in ProviderHealthRegistry when streaming succeeds
#[test]
fn a_streamed_answer_is_recorded_as_a_success() {
    run(|| async {
        let fx = Fixture::new();
        let provider = Provider::named("healthy-provider");
        provider.always_stream(says("Success"));
        let (orch, session) = (streaming(&fx, 5000.0), session());
        let sent = Sent {
            orch: &orch,
            provider: &provider,
            session: &session,
        };
        fx.health.record_failure("healthy-provider", "old error");
        let before = fx.health.get_entry("healthy-provider").unwrap();
        assert_eq!(before.consecutive_failures(), 1.0);
        sent.call(5000.0, None).await.unwrap();

        let after = fx.health.get_entry("healthy-provider").unwrap();
        assert_eq!(after.consecutive_failures(), 0.0);
        assert_eq!(after.status(), "healthy");
    });
}

/// silentStream records FAILURE (not success) for an empty 200 streaming response (audit #9)
#[test]
fn an_empty_streamed_answer_is_recorded_as_a_failure() {
    run(|| async {
        let fx = Fixture::new();
        let provider = Provider::named("empty-provider");
        provider.always_stream(says("   "));
        let (orch, session) = (streaming(&fx, 5000.0), session());
        let sent = Sent {
            orch: &orch,
            provider: &provider,
            session: &session,
        };
        let response = sent.call(5000.0, None).await.unwrap();

        assert_eq!(response.text, js("   "));
        let entry = fx.health.get_entry("empty-provider").unwrap();
        assert_eq!(entry.consecutive_failures(), 1.0);
    });
}

// ── the run's trajectory and its credit ───────────────────────────────────

struct Learnt {
    fx: Fixture,
    db: Db,
    storage: LearningStorage,
}

impl Learnt {
    fn new() -> Self {
        let fx = Fixture::new();
        fx.manager.add(fx.provider.clone(), "default");
        let db = Db::spawn().unwrap();
        let storage = LearningStorage::new(db.clone(), format!("{}/learning.db", fx.path()));
        storage.initialize().unwrap();
        Self { fx, db, storage }
    }

    fn learning_db(&self) -> String {
        format!("{}/learning.db", self.fx.path())
    }

    fn pipeline(&self, trajectory_level_credit: bool) -> Rc<LearningPipeline> {
        let mut config = DEFAULT_LEARNING_CONFIG.clone();
        config.enabled = true;
        config.min_confidence_for_creation = 0.5;
        config.batch_size = 5.0;
        config.trajectory_level_credit = trajectory_level_credit;
        Rc::new(LearningPipeline::new(self.storage.clone(), config, None, None, None).unwrap())
    }

    fn options(
        &self,
        credit: bool,
        tools: Vec<Rc<dyn ITool>>,
    ) -> sb_agent::agents::orchestrator::OrchestratorOptions {
        let mut options = self.fx.options_with(tools);
        options.require_confirmation = false;
        options.learning_pipeline = Some(self.pipeline(credit));
        options
    }

    fn orch(&self, credit: bool, tools: Vec<Rc<dyn ITool>>) -> Rc<Orchestrator> {
        Orchestrator::new(self.options(credit, tools)).unwrap()
    }

    fn rows(&self) -> Vec<Trajectory> {
        self.storage.flush().unwrap();
        self.storage
            .get_trajectories(&TrajectoryQuery {
                since: None,
                limit: Some(20.0),
            })
            .unwrap()
    }

    fn step_rows(&self) -> Vec<Trajectory> {
        let mut rows = self.rows();
        rows.retain(|row| !row.steps.is_empty());
        rows
    }

    fn replay(&self, task: &str) -> Vec<String> {
        TrajectoryReplayRetriever::new(self.storage.clone(), None)
            .get_insights_for_task(&InsightsParams {
                task_description: js(task),
                user_id: Some("user-port".to_owned()),
                project_id: Some(self.fx.path()),
                ..InsightsParams::default()
            })
            .unwrap()
            .insights
            .iter()
            .map(|line| line.to_string_lossy())
            .collect()
    }

    fn instinct(&self, id: &str, kind: &str, value: &str) -> Instinct {
        let instinct = instinct(id, kind, value);
        self.storage.create_instinct(&instinct, None).unwrap();
        instinct
    }

    fn stored(&self, id: &str) -> Instinct {
        self.storage.get_instinct(id).unwrap().unwrap()
    }
}

fn instinct(id: &str, kind: &str, value: &str) -> Instinct {
    let now = sb_rt::date_now();
    Instinct {
        id: id.to_owned(),
        name: js(id),
        r#type: "tool_usage".into(),
        status: "active".into(),
        confidence: 0.5,
        trigger_pattern: js("trigger pattern long enough to be meaningful"),
        action: js("do the thing"),
        context_conditions: vec![ContextCondition {
            id: format!("ctx_{id}"),
            r#type: kind.into(),
            value: js(value),
            r#match: "include".into(),
            weight: None,
            description: None,
            read_from: Object::new(),
        }],
        stats: InstinctStats::default(),
        created_at: now,
        updated_at: now,
        evolved_to: None,
        source_trajectory_ids: Vec::new(),
        tags: Vec::new(),
        embedding: None,
        bayesian_alpha: None,
        bayesian_beta: None,
        cooling_started_at: None,
        cooling_failures: None,
        origin_session_id: None,
        origin_boot_count: None,
        cross_session_hit_count: None,
        migrated_at: None,
        factor_recency: None,
        factor_consistency: None,
        factor_scope_breadth: None,
        factor_user_validation: None,
        factor_cross_session: None,
        trust_level: None,
        seed: None,
        scope_type: None,
        user_id: None,
    }
}

/// What the terminal hook does, inside the run's context: record the run's one `file_edit` step.
/// With `cleared_first`, the participating set is dropped before the recorder reads it.
async fn record(
    orch: &Rc<Orchestrator>,
    chat_id: &str,
    task_run_id: &str,
    task: &str,
    success: bool,
    cleared_first: bool,
) {
    let held = orch.clone();
    let (chat, run_id, task) = (chat_id.to_owned(), task_run_id.to_owned(), task.to_owned());
    let context = TaskExecutionContext {
        chat_id: chat.clone(),
        conversation_id: None,
        user_id: None,
        identity_key: None,
        task_run_id: Some(run_id.clone()),
        answering: None,
        delegated: None,
    };
    orch.clone()
        .with_task_execution_context(context, move || async move {
            if cleared_first {
                held.set_run_instinct_ids_for_tests(
                    &instinct_scope_key(&chat, Some(&run_id)),
                    None,
                );
            }
            held.record_in_run_trajectory_credit_for_tests(TrajectoryCredit {
                chat_id: chat.clone(),
                session_id: chat,
                task_description: js(&task),
                success,
                step_results: vec![StepResult {
                    tool_name: "file_edit".to_owned(),
                    success: true,
                    summary: js("edited"),
                    timestamp: sb_rt::date_now(),
                    error_category: None,
                    input_signature: None,
                    command: None,
                    target_path: None,
                }],
            })
            .unwrap();
            Ok(())
        })
        .await
        .unwrap();
}

fn participating(orch: &Orchestrator, chat_id: &str, task_run_id: &str, ids: &[&str]) {
    orch.set_run_instinct_ids_for_tests(
        &instinct_scope_key(chat_id, Some(task_run_id)),
        Some(ids.iter().map(|id| (*id).to_owned()).collect()),
    );
}

fn untouched(learnt: &Learnt, before: &Instinct) {
    let after = learnt.stored(&before.id);
    assert_eq!(after.stats.times_applied, 0.0);
    assert_eq!(after.confidence, before.confidence);
}

/// flag-ON: credits the DISJOINT set ONCE, in-run, under the RUN'S taskRunId, with a POPULATED set (the masked-bug regression)
#[test]
fn credits_the_disjoint_set_once_under_the_runs_task_run_id() {
    run(|| async {
        let learnt = Learnt::new();
        let planning = learnt.instinct("instinct_planning", "language", "csharp");
        let matched = learnt.instinct("instinct_toolmatched", "tool_name", "file_edit");
        let orch = learnt.orch(true, Vec::new());
        let run_id = "taskrun_T2_real_run";
        participating(
            &orch,
            "chat-credit-on",
            run_id,
            &[&planning.id, &matched.id],
        );
        record(
            &orch,
            "chat-credit-on",
            run_id,
            "edit the csharp file",
            true,
            false,
        )
        .await;

        let all = learnt.rows();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].task_run_id.as_deref(), Some(run_id));
        assert_eq!(all[0].applied_instinct_ids, vec![planning.id.clone()]);

        let after = learnt.stored(&planning.id);
        assert_eq!(after.stats.times_applied, 1.0);
        assert_ne!(after.confidence, planning.confidence);
        untouched(&learnt, &matched);
    });
}

/// ORDER is load-bearing: clearing the set BEFORE the recorder (the prior bug) yields ZERO credit
#[test]
fn clearing_the_set_before_the_recorder_yields_no_credit() {
    run(|| async {
        let learnt = Learnt::new();
        let planning = learnt.instinct("instinct_planning_order", "language", "csharp");
        let orch = learnt.orch(true, Vec::new());
        participating(&orch, "chat-order", "taskrun_order", &[&planning.id]);
        record(&orch, "chat-order", "taskrun_order", "edit", true, true).await;

        let rows = learnt.rows();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].applied_instinct_ids.is_empty());
        untouched(&learnt, &planning);
    });
}

/// flag-OFF records the run's steps and credits nothing
#[test]
fn without_the_flag_the_steps_are_recorded_and_nothing_credited() {
    run(|| async {
        let learnt = Learnt::new();
        let planning = learnt.instinct("instinct_planning_off", "language", "csharp");
        let orch = learnt.orch(false, Vec::new());
        participating(&orch, "chat-credit-off", "taskrun_off", &[&planning.id]);
        record(&orch, "chat-credit-off", "taskrun_off", "edit", true, false).await;

        let rows = learnt.rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].task_run_id.as_deref(), Some("taskrun_off"));
        let steps: Vec<&str> = rows[0].steps.iter().map(|s| s.tool_name.as_str()).collect();
        assert_eq!(steps, ["file_edit"]);
        assert!(rows[0].applied_instinct_ids.is_empty());
        untouched(&learnt, &planning);
    });
}

/// success-only: a FAILED terminal credits nothing even with a populated disjoint set
#[test]
fn a_failed_terminal_credits_nothing() {
    run(|| async {
        let learnt = Learnt::new();
        let planning = learnt.instinct("instinct_planning_fail", "language", "csharp");
        let orch = learnt.orch(true, Vec::new());
        participating(&orch, "chat-fail", "taskrun_fail", &[&planning.id]);
        record(&orch, "chat-fail", "taskrun_fail", "edit", false, false).await;

        let rows = learnt.rows();
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].outcome.success);
        assert!(rows[0].applied_instinct_ids.is_empty());
        untouched(&learnt, &planning);
    });
}

/// One tool call per turn, in order, then a clean end_turn answer.
fn script_tool_run(provider: &Provider, names: &[&str]) {
    for (index, name) in names.iter().enumerate() {
        provider.once(uses("", vec![call(&format!("tc-{index}"), name, "{}")]));
    }
    provider.once(says("Done."));
}

fn tools(names: &[&str]) -> Vec<Rc<dyn ITool>> {
    names
        .iter()
        .map(|name| MockTool::new(name) as Rc<dyn ITool>)
        .collect()
}

fn names(rows: &[Trajectory]) -> Vec<Vec<String>> {
    rows.iter()
        .map(|row| row.steps.iter().map(|s| s.tool_name.clone()).collect())
        .collect()
}

async fn ask(orch: &Rc<Orchestrator>, chat_id: &str, text: &str) {
    let mut asked = message(chat_id, text);
    asked.user_id = "user-port".to_owned();
    orch.handle_message(asked).await.unwrap();
}

fn delegated(chat_id: &str, task_run_id: &str) -> Background {
    Background {
        user_id: Some("user-port".to_owned()),
        task_run_id: Some(task_run_id.to_owned()),
        ..chat(chat_id)
    }
}

/// a clean run that took a step is stored as a success, and replay offers it as one
#[test]
fn a_clean_run_is_stored_as_a_success_and_replayed_as_one() {
    run(|| async {
        let learnt = Learnt::new();
        script_tool_run(&learnt.fx.provider, &["file_read"]);
        let orch = learnt.orch(false, tools(&["file_read"]));
        ask(&orch, "chat-port-clean", "add a health bar to the player").await;

        let rows = learnt.step_rows();
        assert_eq!(names(&rows), [["file_read"]]);
        let insights = learnt.replay("add a health bar to the enemy");
        assert!(
            !insights.iter().any(|l| l.starts_with("Replay warning")),
            "{insights:?}"
        );
        assert!(
            insights.iter().any(|l| l.starts_with("Replay success")),
            "{insights:?}"
        );
        assert!(rows[0].outcome.success);
    });
}

/// with the pipeline as bootstrap builds it, a repeated tool sequence becomes a chain candidate
#[test]
fn a_repeated_tool_sequence_becomes_a_chain_candidate() {
    run(|| async {
        let learnt = Learnt::new();
        let sequence = ["file_read", "code_search", "list_directory"];
        let mut options = learnt.options(false, tools(&sequence));
        // `initializeLearning` passes no `trajectoryLevelCredit`: the default applies.
        options.learning_pipeline =
            Some(learnt.pipeline(DEFAULT_LEARNING_CONFIG.trajectory_level_credit));
        let orch = Orchestrator::new(options).unwrap();
        for index in 0..3 {
            script_tool_run(&learnt.fx.provider, &sequence);
            ask(&orch, &format!("chat-chain-{index}"), "add a health bar").await;
        }
        assert_eq!(names(&learnt.step_rows()), [sequence, sequence, sequence]);

        let detector = ChainDetector::new(
            Rc::new(learnt.storage.clone()),
            ToolChainConfig {
                enabled: true,
                min_occurrences: 3.0,
                success_rate_threshold: 0.8,
                max_active: 10.0,
                max_age_days: 30.0,
                llm_budget_per_cycle: 3.0,
                min_chain_length: 2.0,
                max_chain_length: 5.0,
                detection_interval_ms: 300_000.0,
                resilience: ChainResilienceConfig {
                    rollback_enabled: false,
                    parallel_enabled: false,
                    max_parallel_branches: 1.0,
                    compensation_timeout_ms: 0.0,
                },
            },
        );
        let candidates = detector.detect().unwrap();
        let found: Vec<Vec<String>> = candidates.iter().map(|c| c.tool_names.clone()).collect();
        assert_eq!(found, [sequence]);
        assert_eq!(candidates[0].occurrences, 3.0);
    });
}

/// a run the user cancelled leaves no step row, so replay has no failure to warn about
#[test]
fn a_cancelled_run_leaves_no_step_row() {
    run(|| async {
        let learnt = Learnt::new();
        script_tool_run(&learnt.fx.provider, &["file_read", "code_search"]);
        let controller = Rc::new(AbortController::new());
        let read = MockTool::new("file_read");
        let held = controller.clone();
        read.always(Rc::new(move |_, _| {
            held.abort(AbortReason::Aborted);
            Ok(result("file_read result"))
        }));
        let orch = learnt.orch(false, vec![read.clone(), MockTool::new("code_search")]);
        let options = Background {
            signal: Some(controller.signal().clone()),
            ..delegated("chat-port-cancel", "taskrun_port_cancel")
        };
        background(&orch, "add a health bar to the player", options).await;

        assert_eq!(read.count(), 1);
        assert!(learnt.step_rows().is_empty());
        assert!(learnt.replay("add a health bar to the enemy").is_empty());
    });
}

/// The chat, the verdict and whether a run id came with one settlement.
type Verdict = (String, Option<bool>, bool);

/// a learning write that throws does not skip the rest of the run's teardown
#[test]
fn a_learning_write_that_fails_does_not_skip_the_teardown() {
    run(|| async {
        let learnt = Learnt::new();
        script_tool_run(&learnt.fx.provider, &["file_read"]);
        let recorded = Rc::new(Cell::new(0));
        let settled: Rc<RefCell<Vec<Verdict>>> = Rc::default();
        let mut options = learnt.options(false, tools(&["file_read"]));
        let (count, storage) = (recorded.clone(), learnt.storage.clone());
        // The storage is closed under the write, which then fails as not initialized.
        options.test_hooks.record_trajectory = Some(Rc::new(move || {
            count.set(count.get() + 1);
            storage.close().unwrap();
        }));
        let seen = settled.clone();
        options.test_hooks.clear_run_instinct_credits =
            Some(Rc::new(move |chat, success, run_id| {
                let line = (chat.to_owned(), success, run_id.is_some());
                seen.borrow_mut().push(line);
            }));
        let orch = Orchestrator::new(options).unwrap();
        ask(&orch, "chat-port-throw", "add a health bar to the player").await;

        assert_eq!(recorded.get(), 1);
        assert_eq!(
            *settled.borrow(),
            [("chat-port-throw".to_owned(), Some(true), true)]
        );
        // The write did fail: the storage stayed closed and no row landed.
        let all = TrajectoryQuery {
            since: None,
            limit: None,
        };
        assert!(learnt.storage.get_trajectories(&all).is_err());
        let reopened = LearningStorage::new(learnt.db.clone(), learnt.learning_db());
        reopened.initialize().unwrap();
        assert!(reopened.get_trajectories(&all).unwrap().is_empty());
    });
}

/// a run that failed after a step is stored as a failure through the port
#[test]
fn a_run_that_failed_after_a_step_is_stored_as_a_failure() {
    run(|| async {
        let learnt = Learnt::new();
        let mut truncated = response("partial answer", Vec::new());
        truncated.stop_reason = StopReason::MaxTokens;
        learnt
            .fx
            .provider
            .once(uses("", vec![call("tc-0", "file_read", "{}")]))
            .always(answers(truncated));
        let orch = learnt.orch(false, tools(&["file_read"]));
        background(
            &orch,
            "add a health bar to the player",
            delegated("chat-port-failed", "taskrun_port_failed"),
        )
        .await;

        let rows = learnt.step_rows();
        assert_eq!(names(&rows), [["file_read"]]);
        assert!(!rows[0].outcome.success);
    });
}

/// an interactive run that spent its iteration budget is stored as a failure, not a success
#[test]
fn a_spent_interactive_budget_is_stored_as_a_failure() {
    run(|| async {
        let learnt = Learnt::new();
        learnt
            .fx
            .provider
            .always(uses("", vec![call("tc-loop", "file_read", "{}")]));
        let mut options = learnt.options(false, tools(&["file_read"]));
        options.max_iterations = Some(2.0);
        options.task_config = Some(DEFAULT_TASK_CONFIG);
        let orch = Orchestrator::new(options).unwrap();
        ask(&orch, "chat-port-maxiter", "add a health bar to the player").await;

        let rows = learnt.step_rows();
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].outcome.success);
        assert!(
            !learnt
                .replay("add a health bar to the enemy")
                .iter()
                .any(|l| l.starts_with("Replay success"))
        );
    });
}

/// a run that took no step leaves no row of its own
#[test]
fn a_run_that_took_no_step_leaves_no_row() {
    run(|| async {
        let learnt = Learnt::new();
        let orch = learnt.orch(false, Vec::new());
        ask(&orch, "chat-empty", "hello").await;
        assert!(learnt.rows().is_empty());
    });
}
