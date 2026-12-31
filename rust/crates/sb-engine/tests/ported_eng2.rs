//! The cases of `engine/{accounting.run-budget,auxiliary-usage,consensus-usage-sink,
//! render.final-response,render.run-ending-cause,synthesis-trace,prepare-iteration}.test.ts`,
//! named as in `rust/fixtures/sb-engine/W7-ENG2/ported-tests.txt`.
#![allow(clippy::unwrap_used)]

mod common_eng2;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use common_eng2::*;
use sb_budget::agents::providers::billed_call::{
    OwnerlessBilling, ProviderCallBilling, RunBilling, ServedUsage,
};
use sb_budget::budget::budget_types::{BudgetSource, CostMetadata};
use sb_contracts::AppError;
use sb_contracts::agent_core::events::agent_event::{AgentEvent, AgentEventBase, EmittableEvent};
use sb_contracts::agent_core::routing::routing_types::*;
use sb_contracts::agents::agent_state::{AgentPhase, AgentState, create_initial_state};
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::agents::supervisor::supervisor_types::ToolTraceRow;
use sb_contracts::learning::feedback::response_attribution::{ResponseAttribution, RunResponse};
use sb_contracts::tasks::types::TaskUsageEvent;
use sb_engine::agent_core::engine::accounting::*;
use sb_engine::agent_core::engine::budget::BudgetDeps;
use sb_engine::agent_core::engine::engine_deps::RoutingContextSource;
use sb_engine::agent_core::engine::prepare_iteration::*;
use sb_engine::agent_core::engine::render::*;
use sb_engine::agent_core::engine::synthesis::*;
use sb_engine::agent_core::runner::orchestrator_port::{ResultProjectionParams, SynthesizedFinal};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_kernel::agent_core::control::budget::create_budget;
use sb_kernel::agent_core::control::budget_scope::{
    UNSCOPED_DEBIT_LOG, run_budget, to_budget_usage, with_run_budget, with_run_budget_async,
};
use sb_kernel::agent_core::engine::phase_write_access::phase_write_refusal;
use sb_kernel::agents::iteration_health_tracker::IterationHealthTracker;
use sb_log::get_log_ring_buffer;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::selection::model_selector::PickedProviders;
use sb_security::security::rate_limiter::{RateLimitOptions, RateLimiter};
use sb_session::agents::turn_context::TURN_CONTEXT_HEADER;
use sb_turn::agents::orchestrator_supervisor_routing::accounting::{
    UsageMetrics, UsageRateLimiter,
};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::{
    RoutingProviders, SupervisorAssignment, SupervisorExecutionStrategy, SupervisorRoutingContext,
    TaskClassifying,
};
use sb_values::agents::resilience_messages::{MessageKey, get_resilience_message};
use sb_verify::agents::autonomy::execution_journal::{ExecutionJournal, ToolBatch};

fn start_logger() {
    let path = std::env::temp_dir().join("eng2-ported.log");
    let _ = sb_log::create_logger("debug", &path.to_string_lossy());
}

struct NoProviders;
impl PickedProviders for NoProviders {}
impl RoutingProviders for NoProviders {
    fn get_provider(&self, _k: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        Ok(provider("none"))
    }
}
struct NoTask;
impl TaskClassifying for NoTask {
    fn classify(&self, _p: &str) -> TaskClassification {
        unreachable!("the strategy is fixed")
    }
}

fn routing(
    metrics: Option<Rc<dyn UsageMetrics>>,
    rate_limiter: Option<Rc<dyn UsageRateLimiter>>,
) -> SupervisorRoutingContext {
    SupervisorRoutingContext {
        provider_manager: Rc::new(NoProviders),
        provider_router: None,
        model_intelligence: None,
        metrics,
        rate_limiter,
        task_classifier: Rc::new(NoTask),
        health: ProviderHealthRegistry::new(Default::default(), Default::default()),
    }
}

/// `{ recordTokenUsage: vi.fn() }`.
#[derive(Default)]
struct Metrics(RefCell<Vec<(f64, f64, String)>>);

impl UsageMetrics for Metrics {
    fn record_token_usage(&self, input: f64, output: f64, provider: &str) {
        self.0
            .borrow_mut()
            .push((input, output, provider.to_owned()));
    }
}

#[derive(Default)]
struct Counters {
    metrics: Rc<Metrics>,
    limiter: Option<Rc<RateLimiter>>,
}

impl RoutingContextSource for Counters {
    fn get_supervisor_routing_context(&self) -> SupervisorRoutingContext {
        routing(
            Some(self.metrics.clone()),
            self.limiter.clone().map(|l| l as _),
        )
    }
}

impl AccountingDeps for Counters {
    fn resolve_task_run_id(&self, _chat: Option<&str>, explicit: Option<&str>) -> Option<String> {
        explicit.map(str::to_owned)
    }
    fn provider_router(&self) -> Option<Rc<dyn PhaseRecorder>> {
        None
    }
    fn metrics_recorder(&self) -> Option<Rc<dyn MetricsRecording>> {
        None
    }
    fn metrics(&self) -> Option<Rc<dyn UsageMetrics>> {
        Some(self.metrics.clone())
    }
    fn rate_limiter(&self) -> Option<Rc<dyn UsageRateLimiter>> {
        self.limiter.clone().map(|l| l as _)
    }
}

fn counters() -> Counters {
    Counters::default()
}

fn limited(options: RateLimitOptions) -> (Counters, Rc<RateLimiter>) {
    start_logger();
    let limiter = Rc::new(RateLimiter::new(options, None).unwrap());
    let deps = Counters {
        limiter: Some(limiter.clone()),
        ..Counters::default()
    };
    (deps, limiter)
}

fn usage(input: f64, output: f64) -> TokenUsage {
    TokenUsage {
        input_tokens: input,
        output_tokens: output,
        total_tokens: input + output,
        cache_creation_input_tokens: None,
        cache_read_input_tokens: None,
        cache_read_field: None,
    }
}

fn turn(deps: &Counters, u: &TokenUsage, provider: &str, model: Option<&str>) {
    record_provider_usage(deps, provider, Some(u), None, model).unwrap();
}

fn aux(deps: &Counters, u: &TokenUsage, provider: &str, model: Option<&str>) {
    record_auxiliary_usage(deps, provider, Some(u), None, model).unwrap();
}

fn consensus_event(provider: &str, model: Option<&str>, input: f64, output: f64) -> TaskUsageEvent {
    TaskUsageEvent {
        provider: provider.to_owned(),
        model: model.map(str::to_owned),
        input_tokens: input,
        output_tokens: output,
        cache_creation_input_tokens: None,
        cache_read_input_tokens: None,
    }
}

// ─── accounting.run-budget.test.ts ───────────────────────────────────────────

#[test]
fn a_model_turn_a_reviewer_and_a_consensus_reviewer_are_each_debited_once() {
    let budget = create_budget(10_000.0, 10.0, None);
    with_run_budget(Some(budget.clone()), || {
        let d = counters();
        turn(&d, &usage(100.0, 7.0), "ollama", Some("local-model"));
        aux(&d, &usage(50.0, 11.0), "ollama", Some("local-model"));
        consensus_usage_sink(Rc::new(d), None)(consensus_event(
            "ollama",
            Some("local-model"),
            20.0,
            13.0,
        ))
        .unwrap();
    });
    assert_eq!(budget.spent_output_tokens(), 31.0);
    assert_eq!(budget.remaining_output_tokens(), 10_000.0 - 31.0);
    assert_eq!(budget.input_tokens_seen(), 170.0);
}

#[test]
fn a_paid_reviewers_cost_comes_out_of_the_runs_cost_headroom() {
    let budget = create_budget(10_000.0, 10.0, None);
    let spent = usage(200_000.0, 40_000.0);
    with_run_budget(Some(budget.clone()), || {
        aux(&counters(), &spent, "claude", Some("claude-sonnet-5"));
    });
    let cost = to_budget_usage(Some(&spent), "claude", Some("claude-sonnet-5"))
        .cost_usd
        .unwrap_or(0.0);
    assert!(cost > 0.0);
    assert!((budget.remaining_cost_usd() - (10.0 - cost)).abs() < 5e-10);
}

#[test]
fn outside_a_run_nothing_is_debited_and_nothing_throws() {
    let budget = create_budget(10_000.0, 10.0, None);
    assert!(run_budget().is_none());
    turn(&counters(), &usage(100.0, 7.0), "ollama", None);
    aux(&counters(), &usage(50.0, 11.0), "ollama", None);
    assert_eq!(budget.spent_output_tokens(), 0.0);
}

#[test]
fn a_call_recorded_after_an_await_debits_its_own_run() {
    let first = create_budget(10_000.0, 10.0, None);
    let second = create_budget(10_000.0, 10.0, None);
    let (a, b) = (first.clone(), second.clone());
    sb_rt::run(async move {
        let one = sb_rt::start(with_run_budget_async(Some(a), async {
            sb_rt::yield_now().await;
            turn(&counters(), &usage(1.0, 3.0), "ollama", None);
            sb_rt::yield_now().await;
            aux(&counters(), &usage(1.0, 4.0), "ollama", None);
        }));
        let two = sb_rt::start(with_run_budget_async(Some(b), async {
            sb_rt::yield_now().await;
            turn(&counters(), &usage(1.0, 5.0), "ollama", None);
        }));
        one.await;
        two.await;
    })
    .unwrap();
    assert_eq!(first.spent_output_tokens(), 7.0);
    assert_eq!(second.spent_output_tokens(), 5.0);
}

#[test]
fn a_delegated_childs_spend_reaches_its_parent_once() {
    let parent = create_budget(10_000.0, 10.0, None);
    let child = with_run_budget(Some(parent.clone()), || {
        let child = create_budget(1_000.0, 1.0, Some(parent.clone()));
        with_run_budget(Some(child.clone()), || {
            turn(&counters(), &usage(10.0, 9.0), "ollama", None);
        });
        aux(&counters(), &usage(10.0, 2.0), "ollama", None);
        child
    });
    assert_eq!(child.spent_output_tokens(), 9.0);
    assert_eq!(parent.spent_output_tokens(), 11.0);
}

#[test]
fn a_reply_with_no_usage_debits_nothing() {
    let budget = create_budget(10_000.0, 10.0, None);
    with_run_budget(Some(budget.clone()), || {
        record_provider_usage(&counters(), "ollama", None, None, None).unwrap();
        record_auxiliary_usage(&counters(), "ollama", None, None, None).unwrap();
    });
    assert_eq!(budget.spent_output_tokens(), 0.0);
    assert_eq!(budget.input_tokens_seen(), 0.0);
}

fn served() -> ServedUsage {
    ServedUsage {
        provider: "claude".to_owned(),
        model: Some("claude-sonnet-5".to_owned()),
        usage: usage(3_000.0, 500.0),
    }
}

fn run_billed(purpose: &str) -> ProviderCallBilling {
    ProviderCallBilling::Run(RunBilling {
        purpose: purpose.to_owned(),
        on_usage: None,
        served: None,
    })
}

/// The unscoped-debit warnings about the ledger cases' call (no other case records 3000 input
/// tokens).
fn unscoped_warnings() -> usize {
    get_log_ring_buffer()
        .iter()
        .filter(|e| {
            e.message == *UNSCOPED_DEBIT_LOG
                && e.meta
                    .as_ref()
                    .and_then(|m| m.get("inputTokens"))
                    .and_then(Value::as_number)
                    == Some(3_000.0)
        })
        .count()
}

#[derive(Default)]
struct Book(RefCell<Vec<(f64, BudgetSource, Option<String>)>>);

impl CostBook for Book {
    fn record_cost(
        &self,
        amount: f64,
        source: BudgetSource,
        metadata: CostMetadata,
    ) -> Result<(), AppError> {
        self.0
            .borrow_mut()
            .push((amount, source, metadata.trigger_name));
        Ok(())
    }
}

/// One case for the three ledger cases: they read the same process-wide log.
#[test]
fn the_direct_call_ledger_debits_a_call_its_run_pays_for_and_only_that() {
    start_logger();

    // a run-billed call inside a run's scope is debited once, priced like the serving model
    let budget = create_budget(10_000.0, 10.0, None);
    let ledger = create_provider_usage_ledger(ProviderUsageLedgerDeps::default());
    with_run_budget(Some(budget.clone()), || {
        ledger
            .record(served(), &run_billed("supervisor-verification"))
            .unwrap();
    });
    assert_eq!(budget.spent_output_tokens(), 500.0);
    assert_eq!(budget.input_tokens_seen(), 3_000.0);
    let cost = to_budget_usage(Some(&served().usage), "claude", Some("claude-sonnet-5"))
        .cost_usd
        .unwrap_or(0.0);
    assert!((budget.remaining_cost_usd() - (10.0 - cost)).abs() < 5e-10);

    // an ownerless call inside a run's scope debits no run and is booked to its source
    let budget = create_budget(10_000.0, 10.0, None);
    let book = Rc::new(Book::default());
    let ledger = create_provider_usage_ledger(ProviderUsageLedgerDeps {
        budget: Some(book.clone()),
        ..ProviderUsageLedgerDeps::default()
    });
    let billing = ProviderCallBilling::Ownerless(OwnerlessBilling {
        purpose: "session-summary".to_owned(),
        ownerless: BudgetSource::Daemon,
        campaign_id: None,
        served: None,
    });
    with_run_budget(Some(budget.clone()), || {
        ledger.record(served(), &billing).unwrap();
    });
    assert_eq!(budget.spent_output_tokens(), 0.0);
    assert_eq!(unscoped_warnings(), 0);
    let booked = book.0.borrow();
    assert_eq!(booked.len(), 1);
    assert_eq!(booked[0].1, BudgetSource::Daemon);
    assert_eq!(booked[0].2.as_deref(), Some("session-summary"));

    // a run-billed call with no run's Budget in scope says so
    create_provider_usage_ledger(ProviderUsageLedgerDeps::default())
        .record(served(), &run_billed("capability-triage"))
        .unwrap();
    assert_eq!(unscoped_warnings(), 1);
}

fn rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Per `crate/src/...` file, how many code lines (comments left out) contain `needle`.
fn code_line_counts(needle: &str) -> Vec<(String, usize)> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for entry in std::fs::read_dir(crates).unwrap() {
        let src = entry.unwrap().path().join("src");
        if src.is_dir() {
            rust_sources(&src, &mut files);
        }
    }
    let mut counts: Vec<(String, usize)> = files
        .iter()
        .filter_map(|file| {
            let hits = std::fs::read_to_string(file)
                .unwrap()
                .lines()
                .map(str::trim)
                .filter(|l| !l.starts_with("//") && l.contains(needle))
                .count();
            let name = file.strip_prefix(crates).unwrap().components();
            let name: Vec<_> = name.map(|c| c.as_os_str().to_string_lossy()).collect();
            (hits > 0).then(|| (name.join("/"), hits))
        })
        .collect();
    counts.sort();
    counts
}

#[test]
fn only_the_two_funnels_and_the_shared_recorder_write_the_token_counters() {
    assert_eq!(
        code_line_counts(".record_token_usage("),
        [
            (
                "sb-engine/src/agent_core/engine/accounting.rs".to_owned(),
                2
            ),
            (
                "sb-turn/src/agents/orchestrator_supervisor_routing/accounting.rs".to_owned(),
                2
            ),
        ]
    );
}

#[test]
fn the_shared_recorder_is_imported_by_accounting_alone_and_called_once() {
    let accounting = "sb-engine/src/agent_core/engine/accounting.rs".to_owned();
    assert_eq!(
        code_line_counts("record_provider_usage as record_provider_usage_helper"),
        [(accounting.clone(), 1)]
    );
    assert_eq!(
        code_line_counts("record_provider_usage_helper("),
        [(accounting, 1)]
    );
    assert_eq!(
        code_line_counts("orchestrator_supervisor_routing::accounting::record_provider_usage"),
        []
    );
}

// ─── auxiliary-usage.test.ts (the recording funnel) ──────────────────────────

const MILLION: f64 = 1_000_000.0;

#[test]
fn a_free_reviewer_costs_nothing_and_does_not_trip_the_dollar_budget() {
    let (deps, limiter) = limited(RateLimitOptions {
        daily_budget_usd: Some(1.0),
        ..RateLimitOptions::default()
    });
    for _ in 0..3 {
        aux(
            &deps,
            &usage(MILLION, MILLION),
            "opencode",
            Some("grok-code-free"),
        );
    }
    assert_eq!(limiter.get_snapshot().tokens_today, 6_000_000.0);
    assert_eq!(limiter.get_snapshot().cost_today, 0.0);
    assert!(limiter.check_message_rate("user-1").unwrap().allowed);
}

#[test]
fn still_bills_a_paid_model() {
    let (deps, limiter) = limited(RateLimitOptions::default());
    aux(
        &deps,
        &usage(MILLION, MILLION),
        "opencode",
        Some("some-paid-model"),
    );
    assert!(limiter.get_snapshot().cost_today > 0.0);
}

#[test]
fn prices_the_cached_share_of_the_prompt_as_cached() {
    let (plain, uncached) = limited(RateLimitOptions::default());
    let (with_cache, cached) = limited(RateLimitOptions::default());
    aux(&plain, &usage(MILLION, 0.0), "claude", None);
    let mut read = usage(MILLION, 0.0);
    read.cache_read_input_tokens = Some(MILLION);
    aux(&with_cache, &read, "claude", None);
    assert!(cached.get_snapshot().cost_today < uncached.get_snapshot().cost_today);
}

#[test]
fn hands_the_sink_the_model_and_the_cache_split() {
    let (deps, _) = limited(RateLimitOptions::default());
    let seen: RefCell<Vec<TaskUsageEvent>> = RefCell::default();
    let mut spent = usage(MILLION, MILLION);
    spent.cache_read_input_tokens = Some(10.0);
    record_auxiliary_usage(
        &deps,
        "opencode",
        Some(&spent),
        Some(&|u| {
            seen.borrow_mut().push(u);
            Ok(())
        }),
        Some("grok-code-free"),
    )
    .unwrap();
    let seen = seen.borrow();
    assert_eq!(seen[0].provider, "opencode");
    assert_eq!(seen[0].model.as_deref(), Some("grok-code-free"));
    assert_eq!(seen[0].cache_read_input_tokens, Some(10.0));
}

#[test]
fn progress_assessment_bills_the_reviewers_model() {
    use sb_verify::agents::autonomy::progress_assessment::{
        AssessmentReviewer, BehavioralSnapshot, ErrorVelocity, RecordAuxiliaryUsage,
        run_progress_assessment,
    };
    struct Answers;
    #[async_trait::async_trait(?Send)]
    impl IAIProvider for Answers {
        fn name(&self) -> String {
            "opencode".to_owned()
        }
        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities::default()
        }
        async fn chat(
            &self,
            _system_prompt: &JsString,
            _messages: Vec<ConversationMessage>,
            _tools: Vec<ToolDefinition>,
            _options: Option<
                sb_contracts::agents::providers::provider_interface::ProviderCallOptions,
            >,
        ) -> Result<ProviderResponse, AppError> {
            Ok(ProviderResponse {
                text: "{}".into(),
                tool_calls: Vec::new(),
                stop_reason: StopReason::EndTurn,
                usage: Some(usage(10.0, 5.0)),
                served_by: None,
                meta: None,
                auxiliary_usage: None,
            })
        }
    }
    start_logger();
    type Billed = Vec<(String, Option<TokenUsage>, Option<String>)>;
    let billed: Rc<RefCell<Billed>> = Rc::default();
    let keep = billed.clone();
    let record: RecordAuxiliaryUsage = Box::new(move |provider, u, model| {
        keep.borrow_mut()
            .push((provider.to_owned(), u.cloned(), model.map(str::to_owned)));
        Ok(())
    });
    sb_rt::run(async move {
        run_progress_assessment(
            &BehavioralSnapshot {
                prompt: JsString::new(),
                prompt_targets: Vec::new(),
                current_phase: "executing".to_owned(),
                total_step_count: 0,
                mutation_step_count: 0,
                inspection_step_count: 0,
                verification_step_count: 0,
                consecutive_text_only_gates: 0.0,
                reflection_count: 0.0,
                failed_approach_count: 0,
                consecutive_errors: 0.0,
                touched_file_count: 0.0,
                has_active_plan: false,
                last_tool_name: None,
                error_velocity: ErrorVelocity::Stable,
                time_since_last_mutation_ms: 0.0,
                draft_excerpt: JsString::new(),
            },
            &AssessmentReviewer {
                provider: Rc::new(Answers),
                provider_name: "opencode".to_owned(),
                model_id: Some("grok-code-free".to_owned()),
            },
            &record,
        )
        .await;
    })
    .unwrap();
    assert_eq!(
        *billed.borrow(),
        [(
            "opencode".to_owned(),
            Some(usage(10.0, 5.0)),
            Some("grok-code-free".to_owned())
        )]
    );
}

// ─── consensus-usage-sink.test.ts ────────────────────────────────────────────

#[test]
fn the_consensus_sink_feeds_the_limiter_and_metrics_and_forwards() {
    let (deps, limiter) = limited(RateLimitOptions::default());
    let metrics = deps.metrics.clone();
    let forwarded: Rc<RefCell<Vec<TaskUsageEvent>>> = Rc::default();
    let keep = forwarded.clone();
    let sink = consensus_usage_sink(
        Rc::new(deps),
        Some(Rc::new(move |u| {
            keep.borrow_mut().push(u);
            Ok(())
        })),
    );
    let mut event = consensus_event("claude", Some("claude-sonnet-5"), MILLION, 0.0);
    event.cache_read_input_tokens = Some(MILLION);
    sink(event).unwrap();
    assert_eq!(*metrics.0.borrow(), [(MILLION, 0.0, "claude".to_owned())]);
    assert_eq!(limiter.get_snapshot().tokens_today, MILLION);
    assert!(limiter.get_snapshot().cost_today > 0.0);
    let forwarded = forwarded.borrow();
    assert_eq!(forwarded[0].provider, "claude");
    assert_eq!(forwarded[0].model.as_deref(), Some("claude-sonnet-5"));
    assert_eq!(forwarded[0].input_tokens, MILLION);
}

#[test]
fn an_interactive_run_still_reaches_the_limiter_and_metrics() {
    let (deps, limiter) = limited(RateLimitOptions::default());
    let metrics = deps.metrics.clone();
    consensus_usage_sink(Rc::new(deps), None)(consensus_event("opencode", None, 500.0, 50.0))
        .unwrap();
    assert_eq!(metrics.0.borrow().len(), 1);
    assert_eq!(limiter.get_snapshot().tokens_today, 550.0);
}

// ─── render.final-response.test.ts ───────────────────────────────────────────

struct Render {
    channel: Rc<Channel>,
    response: Option<RunResponse>,
    asked: RefCell<Vec<String>>,
}

impl RenderDeps for Render {
    fn budget_deps(&self) -> BudgetDeps {
        unreachable!("no budget notice is rendered")
    }
    fn session_manager(
        &self,
    ) -> Rc<sb_session::agents::orchestrator_session_manager::SessionManager> {
        session_manager(self.channel.clone())
    }
    fn user_profile_store(&self) -> Option<Rc<dyn ProfileStore>> {
        None
    }
    fn default_language(&self) -> String {
        "en".to_owned()
    }
    fn run_response(&self, chat_id: &str) -> Result<Option<RunResponse>, AppError> {
        self.asked.borrow_mut().push(chat_id.to_owned());
        Ok(self.response.clone())
    }
}

fn render_with(response: Option<RunResponse>) -> (Rc<Render>, Rc<Channel>) {
    let channel: Rc<Channel> = Rc::default();
    let deps = Rc::new(Render {
        channel: channel.clone(),
        response,
        asked: RefCell::default(),
    });
    (deps, channel)
}

fn emit(deps: &Rc<Render>, visible: &str) {
    let deps = deps.clone();
    let visible = JsString::from(visible);
    sb_rt::run(async move {
        emit_visible_boundary(deps, "chat-1".to_owned(), session(), Some(visible))
            .await
            .unwrap();
    })
    .unwrap();
}

#[test]
fn passes_the_runs_footer_and_attribution_with_the_answer() {
    let (deps, channel) = render_with(Some(RunResponse {
        footer: "⚠️ Learned rule warned before x: y".to_owned(),
        attribution: ResponseAttribution {
            instinct_ids: vec!["a".to_owned()],
            warned_rules: Vec::new(),
            run_id: Some("run-1".to_owned()),
            requester_user_id: Some("u1".to_owned()),
        },
    }));
    emit(&deps, "Done.");
    assert_eq!(*deps.asked.borrow(), ["chat-1"]);
    let sent = channel.sent.borrow();
    assert_eq!(sent.len(), 1);
    let parts = sent[0].as_array().unwrap();
    let body = parts[2].as_str().unwrap().to_string_lossy();
    assert!(body.starts_with("Done."), "{body}");
    assert!(
        body.ends_with("⚠️ Learned rule warned before x: y"),
        "{body}"
    );
    let attribution = parts[3].get("responseAttribution").unwrap();
    assert_eq!(
        attribution.get("runId").and_then(Value::as_str),
        Some(&JsString::from("run-1"))
    );
}

#[test]
fn sends_the_answer_bare_without_a_run_response_and_nothing_for_an_empty_one() {
    let (bare, channel) = render_with(None);
    emit(&bare, "Done.");
    assert_eq!(channel.sent.borrow().len(), 1);
    let parts = channel.sent.borrow()[0].as_array().unwrap().to_vec();
    assert_eq!(parts[2].as_str(), Some(&JsString::from("Done.")));
    assert_eq!(parts[3], Value::Null);

    let (empty, channel) = render_with(None);
    emit(&empty, "");
    assert!(channel.sent.borrow().is_empty());
    assert!(empty.asked.borrow().is_empty());
}

// ─── render.run-ending-cause.test.ts ─────────────────────────────────────────

fn render_ending(reason: &str, language: &str) -> Vec<JsString> {
    let mut out = Vec::new();
    render_interactive_resilience_event(
        &AgentEvent {
            base: AgentEventBase::default(),
            body: EmittableEvent::RunEnding {
                reason: reason.to_owned(),
            },
        },
        language,
        &mut |text, _| out.push(text),
    )
    .unwrap();
    out
}

fn message(key: MessageKey, language: &str) -> JsString {
    get_resilience_message(key, language, None).unwrap()
}

#[test]
fn a_reflection_that_settled_as_failed_gets_no_provider_notice() {
    assert!(render_ending("failed", "en").is_empty());
}

#[test]
fn a_write_the_review_refused_gets_no_provider_notice() {
    assert!(render_ending("self-managed-write-rejected", "en").is_empty());
}

#[test]
fn the_cost_cap_says_it_is_the_spending_limit_in_the_users_language() {
    let en = render_ending("budget-exhausted:cost", "en");
    assert_eq!(en.len(), 1);
    assert_ne!(en[0], message(MessageKey::ProviderAbort, "en"));
    assert_eq!(en[0], message(MessageKey::CostBudgetExceeded, "en"));
    let lower = en[0].to_string_lossy().to_ascii_lowercase();
    assert!(lower.contains("budget") || lower.contains("spending"));
    assert_eq!(
        render_ending("budget-exhausted:cost", "tr")[0],
        message(MessageKey::CostBudgetExceeded, "tr")
    );
}

#[test]
fn a_cancel_that_was_asked_for_is_not_blamed_on_the_provider() {
    for reason in [
        "user-cancel",
        "task-winddown",
        "parent-cancelled(user-cancel)",
    ] {
        assert!(render_ending(reason, "en").is_empty(), "{reason}");
    }
}

#[test]
fn a_loop_stop_says_the_run_got_stuck() {
    assert_eq!(
        render_ending("verdict-stop:loop-detected", "en"),
        [message(MessageKey::TaskStuck, "en")]
    );
}

#[test]
fn a_provider_cause_still_says_the_provider_failed() {
    for reason in [
        "provider-stall:call",
        "provider-stall:task",
        "hard-timeout:call",
        "hard-timeout:task",
        "task-inactivity",
        "verdict-stop:health",
        "provider-failure",
        "parent-cancelled(provider-stall:call)",
    ] {
        assert_eq!(
            render_ending(reason, "en"),
            [message(MessageKey::ProviderAbort, "en")],
            "{reason}"
        );
    }
}

// ─── synthesis-trace.test.ts ─────────────────────────────────────────────────

struct Catalog;
impl PickedProviders for Catalog {}
impl RoutingProviders for Catalog {
    fn get_provider(&self, _k: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        Ok(provider("none"))
    }
}
impl EngineProviderManager for Catalog {
    fn get_catalog_snapshot(&self, _key: &str) -> Result<Option<f64>, AppError> {
        Ok(None)
    }
}
struct Synthesis;
impl SynthesisDeps for Synthesis {
    fn provider_manager(&self) -> Rc<dyn EngineProviderManager> {
        Rc::new(Catalog)
    }
}

fn row(name: &str, id: &str, success: bool, result: Option<&str>) -> ToolTraceRow {
    ToolTraceRow {
        tool_name: name.to_owned(),
        success,
        args: None,
        tool_call_id: id.to_owned(),
        result_text: result.map(JsString::from),
    }
}

fn projected(
    trace: Vec<ToolTraceRow>,
) -> sb_engine::agent_core::runner::orchestrator_port::AgentRunResultProjection {
    build_result_projection(
        &Synthesis,
        &ResultProjectionParams {
            r#final: SynthesizedFinal {
                text: JsString::new(),
                summary: "done".into(),
            },
            tool_trace: trace,
            touched_files: Vec::new(),
        },
        &run_context(),
    )
    .unwrap()
}

#[test]
fn projects_the_tools_result_text_into_the_trace_summary() {
    let out = projected(vec![
        row(
            "unity_playmode_verify",
            "c1",
            true,
            Some("PlayMode verification FAILED — 3 of 40 tests failed"),
        ),
        row("file_read", "c2", true, None),
    ]);
    assert!(
        out.tool_trace[0]
            .summary
            .to_string_lossy()
            .contains("3 of 40 tests failed")
    );
    assert_eq!(out.tool_trace[1].summary, JsString::new());
}

#[test]
fn carries_the_providers_tool_call_id_onto_the_trace_row() {
    let out = projected(vec![row(
        "unity_playmode_verify",
        "toolu_01ABC",
        false,
        Some("3 of 40 tests failed"),
    )]);
    assert_eq!(
        out.tool_trace[0].tool_call_id.as_deref(),
        Some("toolu_01ABC")
    );
}

// ─── prepare-iteration.test.ts ───────────────────────────────────────────────

#[test]
fn health_awareness_is_absent_while_no_failure_has_occurred() {
    let tracker = IterationHealthTracker::new();
    assert_eq!(build_provider_health_awareness(&tracker).unwrap(), None);
}

#[test]
fn health_awareness_states_the_count_and_rate() {
    let tracker = IterationHealthTracker::new();
    for _ in 0..2 {
        tracker.record_success();
        tracker.record_failure("p");
    }
    let section = build_provider_health_awareness(&tracker).unwrap().unwrap();
    for part in [
        "## Provider Health Awareness",
        "2 failure(s)",
        "50%",
        "**PROVIDER HEALTH**",
        "Adapt your approach",
    ] {
        assert!(section.contains(part), "{part} in {section}");
    }
    assert!(!section.contains("[Provider Health Report]"));
}

const SYSTEM: &str = "You are the worker.\n\n## Project\nA tiny project.";

fn task() -> TaskClassification {
    TaskClassification {
        r#type: TaskType::CodeGeneration,
        complexity: TaskComplexity::Moderate,
        criticality: TaskCriticality::Medium,
    }
}

fn strategy() -> SupervisorExecutionStrategy {
    let assign = |role| SupervisorAssignment {
        role,
        provider_name: "worker".to_owned(),
        model_id: Some("worker-model".to_owned()),
        provider: provider("worker"),
        reason: "pinned by the test".to_owned(),
        trace_source: None,
        assignment_version: None,
        catalog_version: None,
        served_by: None,
        substitution: None,
    };
    SupervisorExecutionStrategy {
        task: task(),
        planner: assign(ExecutionRole::Planner),
        executor: assign(ExecutionRole::Executor),
        reviewer: assign(ExecutionRole::Reviewer),
        synthesizer: assign(ExecutionRole::Synthesizer),
        uses_multiple_providers: false,
        provider_pinned: true,
    }
}

#[derive(Default)]
struct Shell {
    asked: RefCell<Vec<TaskClassification>>,
    steps: Cell<u32>,
}

impl RoutingContextSource for Shell {
    fn get_supervisor_routing_context(&self) -> SupervisorRoutingContext {
        self.steps.set(self.steps.get() + 1);
        routing(None, None)
    }
}

impl PrepareIterationDeps for Shell {
    fn build_worker_tool_definitions(
        &self,
        task: &TaskClassification,
    ) -> Result<Vec<ToolDefinition>, AppError> {
        self.asked.borrow_mut().push(*task);
        let mut schema = Object::new();
        schema.insert("type", "object");
        Ok(["file_read", "file_write"]
            .into_iter()
            .map(|name| ToolDefinition {
                name: name.to_owned(),
                description: name.to_owned(),
                input_schema: schema.clone(),
            })
            .collect())
    }
}

fn executing() -> AgentState {
    let mut state = create_initial_state("write two files".into());
    state.phase = AgentPhase::Executing;
    state.plan = Some("1. write a\n2. write b".into());
    state.iteration = 1.0;
    state
}

fn prepared(
    deps: &Shell,
    journal: &ExecutionJournal,
    health: &Rc<IterationHealthTracker>,
    agent_state: AgentState,
) -> PreparedIteration {
    prepare_iteration(
        deps,
        &PrepareIterationParams {
            prompt: "write two files".into(),
            identity_key: "user-1".to_owned(),
            agent_state,
            system_prompt: SYSTEM.into(),
            fallback_provider: provider("worker"),
            tool_turn_affinity: None,
            project_world_fingerprint: None,
            enable_goal_detection: false,
            fixed_execution_strategy: Some(strategy()),
            iteration_health: Some(health.clone()),
        },
        journal,
    )
    .unwrap()
}

#[test]
fn consecutive_executing_steps_send_the_same_system_prompt_and_tools() {
    let deps = Shell::default();
    let mut journal = ExecutionJournal::new(&"write two files".into());
    let health = Rc::new(IterationHealthTracker::new());
    let first = prepared(&deps, &journal, &health, executing());
    let mut input = Object::new();
    input.insert("path", "a.txt");
    journal.record_tool_batch(&ToolBatch {
        phase: AgentPhase::Executing,
        tool_calls: &[ToolCall {
            id: Value::from("c1"),
            name: "file_write".into(),
            input: Value::Object(input),
            provider_metadata: None,
        }],
        tool_results: &[ToolResult {
            tool_call_id: Value::from("c1"),
            content: "File written: a.txt".into(),
            is_error: Some(false),
            metadata: None,
        }],
        provider_name: None,
        model_id: None,
    });
    health.record_failure("worker");
    let mut next = executing();
    next.iteration = 2.0;
    next.last_reflection = Some("Continue with b.".into());
    let second = prepared(&deps, &journal, &health, next);

    let system = JsString::from(SYSTEM);
    assert_eq!(first.active_prompt, system);
    assert_eq!(second.active_prompt, first.active_prompt);
    assert_eq!(
        second.current_tool_definitions,
        first.current_tool_definitions
    );

    let one = first.turn_context.to_string_lossy();
    let two = second.turn_context.to_string_lossy();
    assert!(one.starts_with(TURN_CONTEXT_HEADER));
    assert!(one.contains("## Current Plan\n\n1. write a\n2. write b"));
    assert!(one.contains("Current iteration: 1"));
    assert!(one.contains("Current worker role: executor"));
    assert!(!one.contains("## Provider Health Awareness"));
    assert!(two.contains("Current iteration: 2"));
    assert!(two.contains("### Last Reflection\n\nContinue with b."));
    assert!(two.contains("Recent execution memory:\n- OK file_write: File written: a.txt"));
    assert!(two.contains("## Provider Health Awareness"));
}

fn in_phase(deps: &Shell, phase: AgentPhase) -> PreparedIteration {
    let journal = ExecutionJournal::new(&"write two files".into());
    let health = Rc::new(IterationHealthTracker::new());
    let mut state = executing();
    state.phase = phase;
    prepared(deps, &journal, &health, state)
}

#[test]
fn the_system_prompt_and_tool_list_hold_across_every_phase_change() {
    use AgentPhase::*;
    let deps = Shell::default();
    let steps: Vec<_> = [Planning, Executing, Reflecting, Replanning]
        .into_iter()
        .map(|phase| in_phase(&deps, phase))
        .collect();
    for step in &steps {
        assert_eq!(step.active_prompt, steps[0].active_prompt);
        assert_eq!(
            step.current_tool_definitions,
            steps[1].current_tool_definitions
        );
    }
    assert_eq!(steps[1].current_tool_names, ["file_read", "file_write"]);
    // The shell is given the task alone.
    assert!(deps.asked.borrow().iter().all(|t| *t == task()));
    for (step, role) in steps
        .iter()
        .zip(["planner", "executor", "reviewer", "planner"])
    {
        let context = step.turn_context.to_string_lossy();
        assert!(context.contains(&format!("Current worker role: {role}")));
    }
}

#[test]
fn a_phase_that_does_not_write_says_that_a_write_is_refused() {
    use AgentPhase::*;
    let deps = Shell::default();
    let context = |phase| in_phase(&deps, phase).turn_context.to_string_lossy();
    for phase in [Planning, Replanning, Reflecting] {
        let text = context(phase);
        assert!(text.contains("## Writes in this phase"));
        assert!(text.contains(&format!("The agent is {}.", phase.as_str())));
        assert!(text.contains("writes run in the executing phase."));
        assert!(phase_write_refusal(phase).contains("writes run in the executing phase"));
    }
    for phase in [Planning, Replanning] {
        assert!(context(phase).contains(
            "a write tool called now does not run: it is answered with a refusal, and writes run in the executing phase."
        ));
    }
    let reflecting = context(Reflecting);
    assert!(
        reflecting
            .contains("no tool called in this turn runs, a read or a write, and none is answered")
    );
    assert!(!reflecting.contains("answered with a refusal"));
    assert!(reflecting.contains("A tool call made in it is not run."));
    assert!(!context(Executing).contains("## Writes in this phase"));
}
