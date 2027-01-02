//! The cases of the `engine/tool-turn.*.test.ts` files, named as in
//! `rust/fixtures/sb-engine/W7-ENG2/ported-tests.txt`.
#![allow(clippy::unwrap_used, clippy::too_many_lines, clippy::float_cmp)]

mod common_eng2;
#[path = "../../sb-turn/tests/common_w7t2/mod.rs"]
mod common_w7t2;
#[allow(dead_code)]
#[path = "../../sb-session/tests/support/found.rs"]
mod found;
#[path = "../../sb-session/tests/mock_memory/mod.rs"]
mod mock_memory;
#[path = "ported_eng2_tool_turn_support/mod.rs"]
mod support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_config::config::config_types::ConsensusMode;
use sb_config::config::config_types::types::memory::ReRetrievalConfig;
use sb_contracts::agent_core::events::agent_event::ProgressInput;
use sb_contracts::agent_core::routing::routing_types::{
    ConsensusResult, ConsensusStrategy, TaskClassification, TaskComplexity, TaskCriticality,
    TaskType,
};
use sb_contracts::agent_core::runner::agent_runner::TerminalStatus;
use sb_contracts::agents::agent_state::{AgentPhase, AgentState};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, TokenUsage, ToolCall,
    ToolDefinition, ToolResult, UserContent,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::agents::supervisor::supervisor_types::WorkerUsageEvent;
use sb_contracts::core::event_bus::ToolResultEvent;
use sb_contracts::learning::types::{
    DEFAULT_LEARNING_CONFIG, Instinct, InstinctStats, InstinctStatus, InstinctType,
};
use sb_contracts::memory::manager::MemoryResult;
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_contracts::rag::types::{EmbeddingBatch, EmbeddingUsage};
use sb_contracts::tasks::types::GoalContext;
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::engine::dispatch::context::build_reflection_core_context;
use sb_engine::agent_core::engine::engine_deps::{EngineRunContext, ToolExecutionMode};
use sb_engine::agent_core::engine::port::create_agent_core_port;
use sb_engine::agent_core::engine::reflection::ReflectionDeps;
use sb_engine::agent_core::engine::review::{EngineClassifier, ReviewDeps};
use sb_engine::agent_core::engine::tool_turn::{is_plain_loop, summarize_plain_loop_batch};
use sb_engine::agent_core::runner::agent_runner::AgentRunner;
use sb_engine::agent_core::runner::v2_agent_runner::{V2AgentRunner, V2RunnerDeps};
use sb_js::JsString;
use sb_js::json::{Object, Value, stringify};
use sb_kernel::agent_core::control::control_plane::{ControlPlaneDeps, create_control_plane};
use sb_kernel::agent_core::engine::phase_write_access::{
    phase_write_refusal_result, split_calls_by_phase,
};
use sb_kernel::agent_core::model::model_gateway::{ModelGateway, SilentStreamPort};
use sb_kernel::agent_core::routing::confidence_estimator::{ConfidenceEstimator, EstimateContext};
use sb_kernel::agent_core::routing::consensus_manager::{
    ConsensusConfig, ConsensusManager, DEFAULT_CONSENSUS_CONFIG, VerifyParams,
};
use sb_kernel::agent_core::routing::task_classifier::TaskClassifier;
use sb_kernel::agent_core::runner::agent_runner::{AgentRunRequest, IOStrategy, RunnerMode};
use sb_learning::agents::instinct_retriever::InsightResult;
use sb_learning::learning::pipeline::learning_pipeline::{
    GuidanceShown, LearningPipeline, TerminalVerdict,
};
use sb_learning::learning::storage::learning_storage::{CreditFilter, LearningStorage};
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_rt::agent_core::control::clock::{Clock, FakeClock};
use sb_rt::{AbortController, AbortSignal, Thrown};
use sb_session::agents::memory_refresher::{InsightSource, MemoryRefresher, MemoryRefresherDeps};
use sb_session::agents::message::Message;
use sb_session::agents::orchestrator_session_manager::SessionRef;
use sb_sqlite::Db;
use sb_turn::agents::orchestrator_consensus::Consulting;
use sb_turn::agents::orchestrator_loop_shared::Estimating;
use sb_verify::agents::autonomy::control_loop_tracker::{ControlLoopConfig, ControlLoopTracker};
use support::*;

fn run<T: Clone + 'static>(test: impl std::future::Future<Output = T> + 'static) -> T {
    sb_rt::run(test).unwrap()
}

// ─── Reading the session ─────────────────────────────────────────────────────

fn messages(session: &SessionRef) -> Vec<Message> {
    session.borrow().messages.clone()
}

fn role(message: &Message) -> String {
    text_of(message.get("role"))
}

fn text_of(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

fn blocks(message: &Message) -> Vec<Value> {
    message
        .get("content")
        .and_then(Value::as_array)
        .unwrap_or_default()
        .to_vec()
}

fn block_type(block: &Value) -> String {
    text_of(block.get("type"))
}

fn json(message: &Message) -> String {
    stringify(&Value::Object((**message).clone())).unwrap()
}

/// The text of every user turn, in order.
fn user_texts(session: &SessionRef) -> Vec<String> {
    let mut out = Vec::new();
    for message in messages(session).iter().filter(|m| role(m) == "user") {
        match message.get("content") {
            Some(Value::String(text)) => out.push(text.to_string_lossy()),
            _ => out.extend(
                blocks(message)
                    .iter()
                    .filter(|b| block_type(b) == "text")
                    .map(|b| text_of(b.get("text"))),
            ),
        }
    }
    out
}

fn has_tool_result(message: &Message) -> bool {
    blocks(message)
        .iter()
        .any(|b| block_type(b) == "tool_result")
}

/// Each call answered `<verb> <its path>`.
fn answered_with_path(verb: &str, calls: &[ToolCall]) -> Vec<ToolResult> {
    calls
        .iter()
        .map(|c| {
            let path = text_of(c.input.get("path"));
            result(c, &format!("{verb} {path}"), None)
        })
        .collect()
}

fn reads(prefix: &str, n: usize, path: &str) -> ToolCall {
    call(&format!("{prefix}-{n}"), "file_read", &[("path", path)])
}

fn last_extracted(deps: &Deps, session: &SessionRef) -> String {
    deps.session_manager
        .extract_last_user_message(session)
        .unwrap()
        .to_string_lossy()
}

/// The end-turn handlers' `ctx.prompt`, had the model stopped here. The strategy the context
/// carries is one the handlers read later; it is lent for the build.
fn end_turn_prompt(deps: &Rc<Deps>, ctx: &Rc<EngineRunContext>) -> String {
    let held = ctx.execution_strategy.replace(Some(strategy("p")));
    let shared: Rc<dyn ReflectionDeps> = deps.clone();
    let core = build_reflection_core_context(&shared, ctx, Some("done".into()), None).unwrap();
    ctx.execution_strategy.replace(held);
    core.prompt.to_string_lossy()
}

// ─── Classifier, reviewer and estimator stand-ins ────────────────────────────

fn destructive() -> TaskClassification {
    TaskClassification {
        r#type: TaskType::DestructiveOperation,
        complexity: TaskComplexity::Moderate,
        criticality: TaskCriticality::Critical,
    }
}

/// Rates every call destructive, and counts the calls asked about.
#[derive(Default)]
struct Destructive(Cell<usize>);

impl EngineClassifier for Destructive {
    fn classify(&self, _prompt: &str) -> TaskClassification {
        TaskClassification {
            r#type: TaskType::Analysis,
            complexity: TaskComplexity::Simple,
            criticality: TaskCriticality::Low,
        }
    }
    fn classify_tool_call(&self, _tool: &str) -> TaskClassification {
        self.0.set(self.0.get() + 1);
        destructive()
    }
}

struct Reviewer {
    strategy: ConsensusStrategy,
    agreed: bool,
    reasoning: &'static str,
    prompts: RefCell<Vec<String>>,
}

impl Reviewer {
    fn new(strategy: ConsensusStrategy, agreed: bool, reasoning: &'static str) -> Rc<Self> {
        Rc::new(Self {
            strategy,
            agreed,
            reasoning,
            prompts: RefCell::default(),
        })
    }
}

impl Consulting for Reviewer {
    fn should_consult(&self, _c: f64, _t: TaskClassification, _n: f64) -> ConsensusStrategy {
        self.strategy
    }
    fn verify(self: Rc<Self>, params: VerifyParams) -> LocalFuture<'static, ConsensusResult> {
        self.prompts
            .borrow_mut()
            .push(params.prompt.to_string_lossy());
        let result = ConsensusResult {
            agreed: self.agreed,
            strategy: self.strategy,
            original_provider: params.original_provider,
            review_provider: None,
            reasoning: Some(self.reasoning.into()),
            usages: None,
            unanswered: None,
        };
        Box::pin(std::future::ready(result))
    }
}

struct Sure(f64);
impl Estimating for Sure {
    fn estimate(&self, _context: &EstimateContext<'_>) -> f64 {
        self.0
    }
}

/// `deps` with a reviewer seat apart from the run's, and consensus on.
fn with_review(mut deps: Deps, reviewer: Rc<Reviewer>, confidence: f64, seats: &[&str]) -> Deps {
    deps.consensus = Some(reviewer);
    deps.consensus_mode = ConsensusMode::Always;
    deps.estimator = Some(Rc::new(Sure(confidence)));
    deps.router = true;
    deps.seats = Rc::new(Seats {
        seats: seats.iter().map(|s| common_eng2::provider(s)).collect(),
    });
    deps
}

// ─── A real MemoryRefresher over stand-in sources ────────────────────────────

fn refresher(interval: f64, topic_shift: bool, deps: MemoryRefresherDeps) -> MemoryRefresher {
    MemoryRefresher::new(
        ReRetrievalConfig {
            enabled: true,
            interval,
            topic_shift_enabled: topic_shift,
            topic_shift_threshold: 0.5,
            max_re_retrievals: 1.0,
            timeout_ms: 30_000.0,
            memory_limit: 5.0,
            rag_top_k: 5.0,
        },
        deps,
    )
}

/// Keeps the text of each drift check: what the refresher was asked about.
#[derive(Default)]
struct Queries(RefCell<Vec<String>>);

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Queries {
    fn name(&self) -> String {
        "queries".to_owned()
    }
    fn dimensions(&self) -> f64 {
        1.0
    }
    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        self.0
            .borrow_mut()
            .extend(texts.iter().map(JsString::to_string_lossy));
        Ok(EmbeddingBatch {
            embeddings: texts.iter().map(|_| vec![1.0]).collect(),
            usage: EmbeddingUsage {
                total_tokens: 0.0,
                prompt_tokens: None,
            },
            model: None,
            dimensions: Some(1.0),
        })
    }
}

/// A refresher that only records what it is asked about.
fn watching(queries: &Rc<Queries>) -> MemoryRefresher {
    refresher(
        1e12,
        true,
        MemoryRefresherDeps {
            embedding_provider: Some(queries.clone()),
            ..MemoryRefresherDeps::default()
        },
    )
}

/// A memory manager that finds `content`.
fn recalls(content: &'static str) -> Rc<mock_memory::Memory> {
    Rc::new(mock_memory::Memory {
        answer: Some(Box::new(move |_| {
            let found = found::entry(&content.into());
            Box::pin(std::future::ready(Ok(MemoryResult::Ok(vec![found]))))
        })),
        ..Default::default()
    })
}

/// Hands back one instinct, and notes when it was asked.
struct Showing {
    instinct: &'static str,
    shown_at: Rc<Cell<f64>>,
}

impl InsightSource for Showing {
    fn get_insights_for_task(
        &self,
        _task: JsString,
        _user_id: Option<String>,
    ) -> LocalFuture<'static, Result<InsightResult, AppError>> {
        self.shown_at.set(sb_rt::date_now());
        let found = InsightResult {
            insights: vec![format!("use {}", self.instinct).as_str().into()],
            matched_instinct_ids: vec![self.instinct.to_owned()],
        };
        Box::pin(std::future::ready(Ok(found)))
    }
}

// ═══ tool-turn.consensus-real-path ═══════════════════════════════════════════

const PROMPT: &str = "List the tide gauge exports in the station folder";
const CONSENSUS_APPROVAL: &str =
    r#"{"approved":true,"reasoning":"the listing is bounded and correct"}"#;
const MODEL_USAGE: (f64, f64) = (11.0, 5.0);
const REVIEW_USAGE: (f64, f64) = (17.0, 90.0);

#[derive(Default)]
struct Ledger {
    served: RefCell<Vec<&'static str>>,
    consensus_prompts: RefCell<Vec<String>>,
}

impl Ledger {
    fn count(&self, kind: &str) -> usize {
        self.served.borrow().iter().filter(|k| **k == kind).count()
    }
}

fn response(
    text: &str,
    tool_calls: Vec<ToolCall>,
    stop_reason: StopReason,
    usage: (f64, f64),
) -> ProviderResponse {
    ProviderResponse {
        text: text.into(),
        stop_reason,
        tool_calls,
        usage: Some(TokenUsage {
            input_tokens: usage.0,
            output_tokens: usage.1,
            total_tokens: usage.0 + usage.1,
            ..TokenUsage::default()
        }),
        served_by: None,
        meta: None,
        auxiliary_usage: None,
    }
}

struct Seat {
    name: &'static str,
    ledger: Rc<Ledger>,
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Seat {
    fn name(&self) -> String {
        self.name.to_owned()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            max_tokens: 4096.0,
            tool_calling: true,
            system_prompt: true,
            ..ProviderCapabilities::default()
        }
    }
    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        if !system_prompt
            .to_string_lossy()
            .contains("code review agent")
        {
            return Err(AppError::new("only the reviewer calls chat"));
        }
        // The content's text, not its escaped form, is what the assertions read.
        let asked = messages
            .iter()
            .filter_map(|m| match m {
                ConversationMessage::User(user) => match &user.content {
                    UserContent::Text(text) => Some(text.to_string_lossy()),
                    UserContent::Blocks(_) => None,
                },
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        self.ledger.consensus_prompts.borrow_mut().push(asked);
        self.ledger.served.borrow_mut().push("consensus");
        Ok(response(
            CONSENSUS_APPROVAL,
            Vec::new(),
            StopReason::EndTurn,
            REVIEW_USAGE,
        ))
    }
}

#[derive(Clone)]
struct Scripted {
    text: &'static str,
    calls: Vec<ToolCall>,
}

fn says(text: &'static str) -> Scripted {
    Scripted {
        text,
        calls: Vec::new(),
    }
}

fn calls(calls: Vec<ToolCall>) -> Scripted {
    Scripted { text: "", calls }
}

fn shell(id: &str, path: &str) -> ToolCall {
    call(id, "shell_exec", &[("command", &format!("ls {path}"))])
}

fn two_shell_turns() -> Vec<Scripted> {
    vec![
        says("here is the plan"),
        calls(vec![shell("tc-shell-1", "tide-logs")]),
        calls(vec![shell("tc-shell-2", "tide-exports")]),
        says("all done"),
    ]
}

struct Silent(AbortSignal);
impl IOStrategy for Silent {
    fn mode(&self) -> RunnerMode {
        RunnerMode::Worker
    }
    fn on_event(&self, _event: ProgressInput) -> Result<(), Thrown> {
        Ok(())
    }
    fn deliver_final(&self, _text: &JsString, _state: &AgentState) -> Result<(), Thrown> {
        Ok(())
    }
    fn external_signal(&self) -> AbortSignal {
        self.0.clone()
    }
}

/// One whole run of the real runner over the real engine port. `None`: no consensus manager.
/// The shell's executor and its command reviewer are stood in by the tool executor.
fn run_script(
    mode: Option<ConsensusMode>,
    script: Vec<Scripted>,
) -> (Rc<Ledger>, Vec<WorkerUsageEvent>) {
    run(async move {
        sb_rt::use_virtual_time();
        start_logger();
        let ledger = Rc::new(Ledger::default());
        let executed = ledger.clone();
        let mut deps = Deps::answering(move |calls| {
            calls
                .iter()
                .map(|c| {
                    if c.name == "shell_exec" {
                        executed.served.borrow_mut().push("shell-review");
                    }
                    result(c, &format!("{} result", c.name), None)
                })
                .collect()
        });
        deps.seats = Rc::new(Seats {
            seats: ["mock", "review-seat"]
                .into_iter()
                .map(|name| {
                    Rc::new(Seat {
                        name,
                        ledger: ledger.clone(),
                    }) as Rc<dyn IAIProvider>
                })
                .collect(),
        });
        if let Some(mode) = mode {
            let health = ProviderHealthRegistry::new(Default::default(), Default::default());
            let manager = ConsensusManager::new(
                ConsensusConfig {
                    mode,
                    ..DEFAULT_CONSENSUS_CONFIG
                },
                health,
            )
            .unwrap();
            deps.consensus_mode = manager.mode();
            deps.consensus = Some(Rc::new(manager));
            deps.estimator = Some(Rc::new(ConfidenceEstimator));
            deps.router = true;
        }

        let turns = RefCell::new(std::collections::VecDeque::from(script));
        let model = ledger.clone();
        let stream: SilentStreamPort = Rc::new(move |_args| {
            let turn = turns
                .borrow_mut()
                .pop_front()
                .unwrap_or_else(|| says("all done"));
            model.served.borrow_mut().push("model");
            let stop = if turn.calls.is_empty() {
                StopReason::EndTurn
            } else {
                StopReason::ToolUse
            };
            let reply = response(turn.text, turn.calls, stop, MODEL_USAGE);
            sb_rt::start(async move { Ok(reply) })
        });
        *deps.gateway.borrow_mut() = Some(Rc::new(ModelGateway::new(stream)));

        let core = create_agent_core_port(Rc::new(deps)).unwrap();
        let clock: Rc<dyn Clock> = Rc::new(FakeClock::new(0.0));
        let control_plane = create_control_plane(ControlPlaneDeps {
            clock: clock.clone(),
            seed: core.seed,
            create_health_core: core.create_health_core,
            learning: None,
            ring_capacity: None,
        });
        let runner = V2AgentRunner::new(V2RunnerDeps {
            control_plane,
            gateway: core.gateway,
            port: core.port,
            clock,
        });
        let usage: Rc<RefCell<Vec<WorkerUsageEvent>>> = Rc::default();
        let sink = usage.clone();
        let request = AgentRunRequest {
            prompt: PROMPT.into(),
            chat_id: "chat-consensus".to_owned(),
            channel_type: "web".to_owned(),
            conversation_id: None,
            user_id: None,
            instinct_owner: None,
            task_run_id: None,
            attachments: None,
            user_content: None,
            assigned_provider: None,
            assigned_model: None,
            parent_metric_id: None,
            workspace_lease: None,
            workspace_lease_retained: None,
            workspace_policy: None,
            supervisor_mode: None,
            goal_context: None,
            monitor_scope: None,
            worker_mode: None,
            on_usage: Some(Rc::new(move |u: WorkerUsageEvent| {
                sink.borrow_mut().push(u);
                Ok(())
            })),
            interactive_session: None,
            max_epochs: None,
            parent_clock_view: None,
            child_budget: None,
        };
        let abort = AbortController::new();
        let io = Rc::new(Silent(abort.signal().clone()));
        let outcome = sb_rt::start(runner.run(request, io)).await.unwrap();
        assert_eq!(
            outcome.status,
            TerminalStatus::Completed,
            "run ended {:?}: {:?}",
            outcome.status,
            outcome.reason
        );
        let usage = usage.borrow().clone();
        (ledger, usage)
    })
}

#[test]
fn consensus_classifier_is_the_real_one() {
    run(async {
        let deps = Deps::new();
        let classifier = ReviewDeps::task_classifier(&deps);
        for tool in ["shell_exec", "file_read", "file_write"] {
            assert_eq!(
                classifier.classify_tool_call(tool),
                TaskClassifier.classify_tool_call(tool)
            );
        }
        assert_eq!(
            classifier.classify_tool_call("shell_exec").criticality,
            TaskCriticality::Critical
        );
        assert_eq!(classifier.classify(PROMPT), TaskClassifier.classify(PROMPT));
    });
}

#[test]
fn consensus_always_reviews_each_destructive_turn() {
    let (ledger, usage) = run_script(Some(ConsensusMode::Always), two_shell_turns());
    assert_eq!(
        ledger.count("shell-review"),
        2,
        "the shell commands never ran"
    );
    assert_eq!(
        ledger.count("consensus"),
        2,
        "a destructive tool turn never reached the ConsensusManager"
    );
    let prompts = ledger.consensus_prompts.borrow();
    assert!(
        prompts[0].contains("Task type: destructive-operation, Criticality: critical"),
        "{}",
        prompts[0]
    );
    assert!(prompts[0].contains("shell_exec("));
    assert!(prompts[0].contains(PROMPT));
    let reviewer_spend = usage
        .iter()
        .filter(|u| (u.input_tokens, u.output_tokens) == REVIEW_USAGE)
        .count();
    assert_eq!(
        reviewer_spend, 2,
        "the reviewer's calls never reached the run's usage sink"
    );
}

#[test]
fn consensus_critical_only_reviews_a_low_confidence_turn() {
    let (ledger, _) = run_script(Some(ConsensusMode::CriticalOnly), two_shell_turns());
    assert_eq!(
        ledger.count("consensus"),
        2,
        "a low-confidence destructive turn was not reviewed"
    );
}

#[test]
fn consensus_no_destructive_call_no_review() {
    let (ledger, _) = run_script(
        Some(ConsensusMode::Always),
        vec![
            says("here is the plan"),
            calls(vec![call(
                "tc-read",
                "file_read",
                &[("path", "gauges.txt")],
            )]),
            calls(vec![call(
                "tc-write",
                "file_write",
                &[("path", "notes/gauges.md"), ("content", "a, b")],
            )]),
            says("all done"),
        ],
    );
    assert!(ledger.count("model") >= 4);
    assert_eq!(ledger.count("consensus"), 0);
}

#[test]
fn consensus_later_destructive_call_reviewed_once_with_every_call() {
    let (ledger, _) = run_script(
        Some(ConsensusMode::Always),
        vec![
            says("here is the plan"),
            calls(vec![
                call(
                    "tc-write",
                    "file_write",
                    &[("path", "notes/gauges.md"), ("content", "a, b")],
                ),
                shell("tc-shell", "tide-logs"),
            ]),
            says("all done"),
        ],
    );
    assert_eq!(ledger.count("consensus"), 1);
    let prompts = ledger.consensus_prompts.borrow();
    assert!(prompts[0].contains("file_write("));
    assert!(prompts[0].contains("shell_exec("));
}

#[test]
fn consensus_auto_and_disabled_change_no_calls() {
    let (without, without_usage) = run_script(None, two_shell_turns());
    let (auto, auto_usage) = run_script(Some(ConsensusMode::Auto), two_shell_turns());
    let (disabled, _) = run_script(Some(ConsensusMode::Disabled), two_shell_turns());
    assert_eq!(
        without.count("shell-review"),
        2,
        "the shell commands never ran"
    );
    assert_eq!(
        *auto.served.borrow(),
        *without.served.borrow(),
        "the default mode changed the run's provider calls"
    );
    assert_eq!(*disabled.served.borrow(), *without.served.borrow());
    assert_eq!(auto.count("consensus"), 0);
    assert_eq!(auto_usage, without_usage);
}

// ═══ tool-turn.guidance-exposure ═════════════════════════════════════════════

const CHAT: &str = "chat-1";
const RUN: &str = "run-mid-retrieval";
const INSTINCT: &str = "instinct_mid_run";

struct Learning {
    _dir: tempfile::TempDir,
    storage: LearningStorage,
    pipeline: LearningPipeline,
}

impl Drop for Learning {
    fn drop(&mut self) {
        self.pipeline.stop();
        let _ = self.storage.close();
    }
}

fn learning() -> Learning {
    start_logger();
    let dir = tempfile::tempdir().unwrap();
    let storage = LearningStorage::with_strada_home(
        Db::spawn().unwrap(),
        dir.path().join("learning.db").to_string_lossy(),
        dir.path().join("home").to_string_lossy(),
    );
    storage.initialize().unwrap();
    let now = sb_rt::date_now();
    storage
        .create_instinct(
            &Instinct {
                id: INSTINCT.into(),
                name: "mid-run rule".into(),
                r#type: InstinctType::from("error_fix"),
                status: InstinctStatus::from("active"),
                confidence: 0.8,
                trigger_pattern: "CS0246".into(),
                action: "Add the using directive".into(),
                context_conditions: Vec::new(),
                stats: InstinctStats {
                    times_suggested: 2.0,
                    times_applied: 2.0,
                    times_failed: 0.0,
                    success_rate: 1.0,
                    average_execution_ms: 5.0,
                    first_applied_at: None,
                    last_applied_at: None,
                    read_from: Object::new(),
                },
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
            },
            None,
        )
        .unwrap();
    let mut config = DEFAULT_LEARNING_CONFIG.clone();
    config.enabled = true;
    config.detection_interval_ms = 1000.0;
    config.evolution_interval_ms = 5000.0;
    config.min_confidence_for_creation = 0.5;
    config.batch_size = 5.0;
    let pipeline = LearningPipeline::new(storage.clone(), config, None, None, None).unwrap();
    Learning {
        _dir: dir,
        storage,
        pipeline,
    }
}

async fn exposure_turn(deps: Deps, shown_at: &Rc<Cell<f64>>) -> Rc<Deps> {
    let mut deps = deps;
    deps.task_run_id = Some(RUN.to_owned());
    let deps = Rc::new(deps);
    let mut ctx = run_context("do the thing", session_of(Vec::new()));
    ctx.user_id = Some("user-1".to_owned());
    ctx.conversation_scope = Some("conv-1".to_owned());
    ctx.memory_refresher = Some(refresher(
        0.0,
        false,
        MemoryRefresherDeps {
            instinct_retriever: Some(Rc::new(Showing {
                instinct: INSTINCT,
                shown_at: shown_at.clone(),
            })),
            ..MemoryRefresherDeps::default()
        },
    ));
    Turn::new(
        &[call("tc-1", "edit_file", &[])],
        state("do the thing", AgentPhase::Planning),
        "the plan text",
    )
    .run(&deps, &Rc::new(ctx))
    .await;
    deps
}

fn credited(learning: &Learning) -> Vec<Option<f64>> {
    learning
        .storage
        .get_instinct_credits(&CreditFilter {
            instinct_id: Some(INSTINCT.to_owned()),
            ..CreditFilter::default()
        })
        .unwrap()
        .iter()
        .map(|row| row.exposed_at)
        .collect()
}

async fn credit(learning: &Learning, timestamp: f64) {
    learning
        .pipeline
        .handle_tool_result(ToolResultEvent {
            session_id: CHAT.to_owned(),
            tool_name: "edit_file".to_owned(),
            input: Object::new().into(),
            output: "ok".into(),
            success: true,
            error_details: None,
            retry_count: None,
            task_run_id: Some(RUN.to_owned()),
            applied_instinct_ids: Some(vec![INSTINCT.to_owned()]),
            timestamp,
        })
        .await
        .unwrap();
    learning
        .pipeline
        .clear_run_instinct_credits(
            CHAT,
            Some(TerminalVerdict {
                success: true,
                verdict_score: None,
            }),
            Some(RUN),
        )
        .unwrap();
}

#[test]
fn guidance_credit_row_is_dated_from_the_merge() {
    run(async {
        let learning = learning();
        let shown_at = Rc::new(Cell::new(0.0));
        let mut deps = Deps::new();
        let pipeline = learning.pipeline.clone();
        deps.guidance = Some(Box::new(move |chat, ids, task_run_id| {
            pipeline.note_guidance_shown(&GuidanceShown {
                session_id: chat.to_owned(),
                instinct_ids: ids.to_vec(),
                task_run_id: task_run_id.map(str::to_owned),
                ..GuidanceShown::default()
            });
        }));
        let deps = exposure_turn(deps, &shown_at).await;

        assert!(shown_at.get() > 0.0, "the re-retrieval never ran");
        assert!(
            deps.instincts
                .borrow()
                .values()
                .flatten()
                .any(|id| id == INSTINCT)
        );

        std::thread::sleep(std::time::Duration::from_millis(40));
        let processed_at = sb_rt::date_now();
        credit(&learning, processed_at + 60_000.0).await;

        let rows = credited(&learning);
        assert_eq!(rows.len(), 1, "the run left no credit row at all");
        let exposed_at = rows[0].expect("no exposure was recorded");
        assert!(exposed_at >= shown_at.get());
        assert!(
            exposed_at < processed_at,
            "the exposure was dated from the event, not the prompt"
        );
    });
}

#[test]
fn guidance_no_exposure_seam_still_credits_the_run() {
    run(async {
        let learning = learning();
        let shown_at = Rc::new(Cell::new(0.0));
        exposure_turn(Deps::new(), &shown_at).await;

        let at = sb_rt::date_now();
        credit(&learning, at).await;

        let rows = credited(&learning);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0], Some(at));
    });
}

// ═══ tool-turn.memory-refresh-query ══════════════════════════════════════════

#[test]
fn memory_query_is_the_request_on_every_turn() {
    const REQUEST: &str = "Add a watering reminder to the greenhouse planner";
    run(async {
        let queries = Rc::new(Queries::default());
        let mut deps = with_review(
            Deps::answering(|calls| answered_with_path("read", calls)),
            Reviewer::new(ConsensusStrategy::Skip, true, ""),
            0.9,
            &["p"],
        );
        deps.consensus_mode = ConsensusMode::Auto;
        let deps = Rc::new(deps);
        let mut ctx = run_context(REQUEST, user_session(REQUEST));
        ctx.request_text = REQUEST.into();
        ctx.execution_strategy = RefCell::new(Some(strategy("p")));
        ctx.last_assignment = RefCell::new(Some(assignment("chat-seat")));
        ctx.memory_refresher = Some(watching(&queries));
        let ctx = Rc::new(ctx);
        let state = state(REQUEST, AgentPhase::Executing);

        Turn::new(
            &[reads("tc", 1, "src/planner-1.ts")],
            state.clone(),
            "Reading the planner",
        )
        .run(&deps, &ctx)
        .await;
        let last = messages(&ctx.session).pop().unwrap();
        assert_eq!(role(&last), "user");
        assert!(has_tool_result(&last));

        Turn::new(
            &[reads("tc", 2, "src/planner-2.ts")],
            state,
            "Reading the second file",
        )
        .run(&deps, &ctx)
        .await;
        assert_eq!(*queries.0.borrow(), [REQUEST, REQUEST]);
    });
}

// ═══ tool-turn.pairing ═══════════════════════════════════════════════════════

#[test]
fn pairing_results_lead_then_objection_and_reflection() {
    run(async {
        let mut deps = with_review(
            Deps::answering(|calls| {
                calls
                    .iter()
                    .map(|c| result(c, &format!("{} ok", c.name), None))
                    .collect()
            }),
            Reviewer::new(
                ConsensusStrategy::Review,
                false,
                "the edit targets the wrong file",
            ),
            0.5,
            &["p", "r"],
        );
        deps.classifier = Rc::new(Destructive::default());
        let deps = Rc::new(deps);
        let mut ctx = run_context("fix the build", user_session("fix the build"));
        ctx.tool_exec_mode = ToolExecutionMode::Background;
        ctx.joins_parent_episode = true;
        ctx.execution_strategy = RefCell::new(Some(strategy("r")));
        let ctx = Rc::new(ctx);
        let mut state = state("fix the build", AgentPhase::Executing);
        state.consequential_step_count = Some(2.0);

        Turn::new(
            &[
                call("tc-1", "file_read", &[]),
                call("tc-2", "file_write", &[]),
            ],
            state,
            "",
        )
        .run(&deps, &ctx)
        .await;

        let all = messages(&ctx.session);
        assert_eq!(
            all.iter().map(role).collect::<Vec<_>>(),
            ["user", "assistant", "user"]
        );
        let answer = blocks(&all[2]);
        for (block, (id, content)) in answer
            .iter()
            .zip([("tc-1", "file_read ok"), ("tc-2", "file_write ok")])
        {
            assert_eq!(block_type(block), "tool_result");
            assert_eq!(text_of(block.get("tool_use_id")), id);
            assert_eq!(text_of(block.get("content")), content);
            assert!(matches!(
                block.get("is_error"),
                None | Some(Value::Undefined)
            ));
        }
        let rest = &answer[2..];
        assert!(
            rest.iter()
                .any(|b| text_of(b.get("text")).starts_with("[CONSENSUS REVIEWER OBJECTION]"))
        );
        assert!(rest.iter().all(|b| block_type(b) == "text"));
    });
}

// ═══ tool-turn.recall-not-user-message ═══════════════════════════════════════

const PAUSE_TASK: &str = "Add a pause menu to the main scene";
const RECALLED: &str = "[user] what colour should the loading bar be? [assistant] amber";

fn recall_setup() -> (Rc<Deps>, Rc<EngineRunContext>) {
    let deps = Rc::new(Deps::answering(|calls| {
        calls
            .iter()
            .map(|c| result(c, &format!("read {}", text_of(Some(&c.id))), None))
            .collect()
    }));
    let session = deps
        .session_manager
        .get_or_create_session("worker-1")
        .unwrap();
    let mut ctx = run_context(PAUSE_TASK, session);
    ctx.chat_id = "worker-1".to_owned();
    ctx.tool_exec_mode = ToolExecutionMode::Background;
    ctx.joins_parent_episode = true;
    ctx.memory_refresher = Some(refresher(
        0.0,
        false,
        MemoryRefresherDeps {
            memory_manager: Some(recalls(RECALLED)),
            ..MemoryRefresherDeps::default()
        },
    ));
    (deps, Rc::new(ctx))
}

fn task_prompts(deps: &Deps) -> Vec<String> {
    deps.executed
        .borrow()
        .iter()
        .map(|(_, o)| o.task_prompt.clone().unwrap().to_string_lossy())
        .collect()
}

#[test]
fn recall_is_neither_the_next_task_nor_the_end_turn_prompt() {
    run(async {
        let (deps, ctx) = recall_setup();
        let state = state(PAUSE_TASK, AgentPhase::Executing);
        let turn = |n| [reads("tc", n, &format!("Assets/file-{n}.cs"))];

        Turn::new(&turn(1), state.clone(), "Reading the first file")
            .run(&deps, &ctx)
            .await;
        assert!(json(&messages(&ctx.session).pop().unwrap()).contains(RECALLED));

        let prompt = end_turn_prompt(&deps, &ctx);
        assert!(!prompt.contains(RECALLED));
        assert!(!prompt.contains("strada:recall"));
        assert_eq!(last_extracted(&deps, &ctx.session), "");

        Turn::new(&turn(2), state, "Reading the second file")
            .run(&deps, &ctx)
            .await;
        assert_eq!(task_prompts(&deps), [PAUSE_TASK, PAUSE_TASK]);
    });
}

#[test]
fn recall_restored_reads_the_same_way() {
    run(async {
        let (deps, ctx) = recall_setup();
        let recall: JsString =
            format!("## Recalled during this task\n\n## Relevant Memory\n{RECALLED}")
                .as_str()
                .into();
        ctx.recall_ledger
            .borrow_mut()
            .add(&mut ctx.session.borrow_mut().messages, &recall)
            .unwrap();
        ctx.session.borrow_mut().messages.clear();
        let restored = ctx
            .recall_ledger
            .borrow_mut()
            .restore(&mut ctx.session.borrow_mut().messages)
            .unwrap();
        assert_eq!(restored, 1);
        assert!(
            messages(&ctx.session)
                .iter()
                .any(|m| json(m).contains(RECALLED))
        );
        assert_eq!(last_extracted(&deps, &ctx.session), "");
        let content = deps
            .session_manager
            .extract_last_user_content(&ctx.session)
            .unwrap();
        assert!(!content.is_some_and(|c| stringify(&c).unwrap().contains(RECALLED)));
    });
}

// ═══ tool-turn.reflection-not-user-message ═══════════════════════════════════

const WATER_TASK: &str = "Add a watering reminder to the greenhouse planner";
const SAID: &str = "make the reminder fire at dawn";
const REFLECTION_HEADER: &str = "## Reflection Phase";

/// Every call fails: two in a row put the run into the reflection phase.
fn reflection_setup(
    mode: ToolExecutionMode,
    first_turn: Option<&str>,
    queries: &Rc<Queries>,
) -> (Rc<Deps>, Rc<EngineRunContext>) {
    let deps = Rc::new(Deps::answering(|calls| {
        calls
            .iter()
            .map(|c| result(c, &format!("ENOENT: {}", text_of(Some(&c.id))), Some(true)))
            .collect()
    }));
    let session = deps
        .session_manager
        .get_or_create_session("chat-1")
        .unwrap();
    if let Some(text) = first_turn {
        deps.session_manager
            .append_visible_user_message(&session, value(text));
    }
    let mut ctx = run_context(WATER_TASK, session);
    ctx.request_text = first_turn.unwrap_or_default().into();
    ctx.tool_exec_mode = mode;
    ctx.joins_parent_episode = true;
    ctx.memory_refresher = Some(watching(queries));
    (deps, Rc::new(ctx))
}

fn batch(n: usize) -> Vec<ToolCall> {
    (1..=2)
        .map(|k| reads(&format!("tc-{n}"), k, &format!("src/part-{n}-{k}.ts")))
        .collect()
}

#[test]
fn reflection_worker_read_is_the_opening_task() {
    run(async {
        let queries = Rc::default();
        let (deps, ctx) =
            reflection_setup(ToolExecutionMode::Background, Some(WATER_TASK), &queries);
        let state = state(WATER_TASK, AgentPhase::Executing);

        Turn::new(&batch(1), state.clone(), "Reading")
            .run(&deps, &ctx)
            .await;
        assert!(json(&messages(&ctx.session).pop().unwrap()).contains(REFLECTION_HEADER));

        assert_eq!(last_extracted(&deps, &ctx.session), WATER_TASK);
        assert_eq!(end_turn_prompt(&deps, &ctx), WATER_TASK);

        Turn::new(&batch(2), state, "Reading again")
            .run(&deps, &ctx)
            .await;
        assert_eq!(task_prompts(&deps), [WATER_TASK, WATER_TASK]);
    });
}

#[test]
fn reflection_no_user_turn_falls_back_to_the_task_description() {
    run(async {
        let queries = Rc::default();
        let (deps, ctx) = reflection_setup(ToolExecutionMode::Background, None, &queries);
        let state = state(WATER_TASK, AgentPhase::Executing);

        Turn::new(&batch(1), state.clone(), "Reading")
            .run(&deps, &ctx)
            .await;
        assert!(json(&messages(&ctx.session).pop().unwrap()).contains(REFLECTION_HEADER));

        assert_eq!(last_extracted(&deps, &ctx.session), "");
        assert!(!end_turn_prompt(&deps, &ctx).contains(REFLECTION_HEADER));

        Turn::new(&batch(2), state, "Reading again")
            .run(&deps, &ctx)
            .await;
        assert_eq!(task_prompts(&deps), [WATER_TASK, WATER_TASK]);
    });
}

#[test]
fn reflection_interactive_read_is_the_persons_words() {
    run(async {
        let queries: Rc<Queries> = Rc::default();
        let (deps, ctx) = reflection_setup(ToolExecutionMode::Interactive, Some(SAID), &queries);
        let state = state(WATER_TASK, AgentPhase::Executing);

        Turn::new(&batch(1), state, "Reading")
            .run(&deps, &ctx)
            .await;
        assert!(json(&messages(&ctx.session).pop().unwrap()).contains(REFLECTION_HEADER));

        assert_eq!(*queries.0.borrow(), [SAID]);
        assert_eq!(last_extracted(&deps, &ctx.session), SAID);
    });
}

// ═══ tool-turn.request-text ══════════════════════════════════════════════════

#[test]
fn request_text_reaches_the_reviewer_on_the_next_turn() {
    const TASK: &str = "Write docs/greenhouse.md describing the watering schedule";
    run(async {
        let reviewer = Reviewer::new(ConsensusStrategy::Review, true, "fine");
        let mut deps = with_review(
            Deps::answering(|calls| answered_with_path("wrote", calls)),
            reviewer.clone(),
            0.2,
            &["worker-seat", "review-seat"],
        );
        deps.classifier = Rc::new(Destructive::default());
        let deps = Rc::new(deps);
        let mut ctx = run_context(TASK, user_session(TASK));
        ctx.request_text = TASK.into();
        ctx.chat_id = "worker-1".to_owned();
        ctx.tool_exec_mode = ToolExecutionMode::Background;
        ctx.joins_parent_episode = true;
        ctx.execution_strategy = RefCell::new(Some(strategy("review-seat")));
        ctx.last_assignment = RefCell::new(Some(assignment("worker-seat")));
        let ctx = Rc::new(ctx);
        let state = state(TASK, AgentPhase::Executing);
        let write = |n: usize| {
            [call(
                &format!("tc-{n}"),
                "file_write",
                &[("path", &format!("docs/part-{n}.md")), ("content", "x")],
            )]
        };

        Turn::new(&write(1), state.clone(), "Writing the first part")
            .run(&deps, &ctx)
            .await;
        assert!(messages(&ctx.session).len() > 1);
        let last = messages(&ctx.session).pop().unwrap();
        assert_eq!(role(&last), "user");
        assert!(has_tool_result(&last));

        Turn::new(&write(2), state, "Writing the second part")
            .run(&deps, &ctx)
            .await;
        assert_eq!(*reviewer.prompts.borrow(), [TASK, TASK]);
    });
}

// ═══ tool-turn.run-scope ═════════════════════════════════════════════════════

#[test]
fn run_scope_reaches_tool_execution() {
    run(async {
        let controller = AbortController::new();
        let scope = run_scope(&controller);
        let deps = Rc::new(Deps::new());
        let mut ctx = run_context("build the level", user_session("build the level"));
        ctx.tool_exec_mode = ToolExecutionMode::Background;
        ctx.joins_parent_episode = true;
        let mut turn = Turn::new(
            &[call("tc-1", "swarm_tasks", &[])],
            state("build the level", AgentPhase::Executing),
            "",
        );
        turn.run_scope = scope.clone();
        turn.run(&deps, &Rc::new(ctx)).await;

        let executed = deps.executed.borrow();
        let options = &executed[0].1;
        let signal = options.signal.clone().unwrap();
        assert!(!signal.aborted());
        controller.abort(sb_rt::AbortReason::Aborted);
        assert!(signal.aborted(), "the run's own cancel signal");
        assert!(std::ptr::addr_eq(
            Rc::as_ptr(options.parent_run.as_ref().unwrap()),
            Rc::as_ptr(&scope)
        ));
    });
}

// ═══ tool-turn.plain-loop-monitor ════════════════════════════════════════════

fn plain_ctx() -> EngineRunContext {
    let mut ctx = run_context("do the thing", session_of(Vec::new()));
    ctx.user_id = Some("user-1".to_owned());
    ctx.conversation_scope = Some("conv-1".to_owned());
    ctx
}

fn tool_calls() -> Vec<ToolCall> {
    vec![
        call("tc-1", "read_file", &[]),
        call("tc-2", "edit_file", &[]),
    ]
}

async fn plain_turn(deps: &Rc<Deps>, ctx: &Rc<EngineRunContext>) {
    Turn::new(
        &tool_calls(),
        state("do the thing", AgentPhase::Planning),
        "the plan text",
    )
    .run(deps, ctx)
    .await;
}

#[test]
fn plain_loop_without_goal_context_or_parent() {
    assert!(is_plain_loop(&plain_ctx()));
}

#[test]
fn plain_loop_false_for_a_supervisor_node() {
    let mut ctx = plain_ctx();
    ctx.goal_context = Some(GoalContext {
        root_id: "r".into(),
        node_id: "n".into(),
    });
    assert!(!is_plain_loop(&ctx));
}

#[test]
fn plain_loop_false_for_a_joined_worker() {
    let mut ctx = plain_ctx();
    ctx.joins_parent_episode = true;
    assert!(!is_plain_loop(&ctx));
}

#[test]
fn plain_loop_ignores_goals_decomposed() {
    let ctx = plain_ctx();
    ctx.goals_decomposed.set(true);
    assert!(is_plain_loop(&ctx));
}

#[test]
fn summary_dedupes_and_joins() {
    let mut calls = tool_calls();
    assert_eq!(summarize_plain_loop_batch(&calls), "read_file, edit_file");
    calls.push(call("tc-3", "read_file", &[]));
    assert_eq!(summarize_plain_loop_batch(&calls), "read_file, edit_file");
}

#[test]
fn summary_caps_at_three() {
    let many: Vec<ToolCall> = ["a", "b", "c", "d", "e"]
        .iter()
        .enumerate()
        .map(|(i, n)| call(&format!("t{i}"), n, &[]))
        .collect();
    assert_eq!(summarize_plain_loop_batch(&many), "a, b, c +2");
}

#[test]
fn summary_falls_back_without_names() {
    assert_eq!(summarize_plain_loop_batch(&[]), "Working…");
}

#[test]
fn emits_one_step_per_batch() {
    run(async {
        let deps = Rc::new(Deps::new());
        let ctx = Rc::new(plain_ctx());
        plain_turn(&deps, &ctx).await;
        let steps = deps.plain_steps.borrow();
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].conversation_scope, "conv-1");
        assert_eq!(steps[0].monitor_scope, None);
        assert_eq!(steps[0].batch_index, 0.0);
        assert_eq!(steps[0].tool_label, "read_file, edit_file");
        assert!(!steps[0].prior_batch_failed);
        assert_eq!(ctx.plain_loop_step_index.get(), 1.0);
    });
}

#[test]
fn says_when_every_call_failed() {
    run(async {
        let failing = Rc::new(Deps::answering(|calls| {
            calls
                .iter()
                .map(|c| result(c, "error CS0103", Some(true)))
                .collect()
        }));
        plain_turn(&failing, &Rc::new(plain_ctx())).await;
        assert!(failing.plain_steps.borrow()[0].prior_batch_failed);

        let mixed = Rc::new(Deps::answering(|calls| {
            calls
                .iter()
                .enumerate()
                .map(|(i, c)| result(c, "ok", Some(i == 0)))
                .collect()
        }));
        plain_turn(&mixed, &Rc::new(plain_ctx())).await;
        assert!(!mixed.plain_steps.borrow()[0].prior_batch_failed);
    });
}

#[test]
fn batch_index_advances() {
    run(async {
        let deps = Rc::new(Deps::new());
        let ctx = Rc::new(plain_ctx());
        plain_turn(&deps, &ctx).await;
        plain_turn(&deps, &ctx).await;
        let steps = deps.plain_steps.borrow();
        assert_eq!(steps[0].batch_index, 0.0);
        assert_eq!(steps[1].batch_index, 1.0);
        assert_eq!(ctx.plain_loop_step_index.get(), 2.0);
    });
}

#[test]
fn threads_the_worker_monitor_scope() {
    run(async {
        let deps = Rc::new(Deps::new());
        let mut ctx = plain_ctx();
        ctx.worker_monitor_scope = Some("conv-1".to_owned());
        plain_turn(&deps, &Rc::new(ctx)).await;
        assert_eq!(
            deps.plain_steps.borrow()[0].monitor_scope.as_deref(),
            Some("conv-1")
        );
    });
}

#[test]
fn emits_nothing_for_a_supervisor_node() {
    run(async {
        let deps = Rc::new(Deps::new());
        let mut ctx = plain_ctx();
        ctx.goal_context = Some(GoalContext {
            root_id: "goal-root".into(),
            node_id: "node-3".into(),
        });
        let ctx = Rc::new(ctx);
        plain_turn(&deps, &ctx).await;
        assert!(deps.plain_steps.borrow().is_empty());
        assert_eq!(ctx.plain_loop_step_index.get(), 0.0);
    });
}

#[test]
fn still_emits_when_goals_decomposed() {
    run(async {
        let deps = Rc::new(Deps::new());
        let ctx = Rc::new(plain_ctx());
        ctx.goals_decomposed.set(true);
        plain_turn(&deps, &ctx).await;
        let steps = deps.plain_steps.borrow();
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].batch_index, 0.0);
        assert_eq!(ctx.plain_loop_step_index.get(), 1.0);
    });
}

#[test]
fn emits_nothing_for_a_joined_worker() {
    run(async {
        let deps = Rc::new(Deps::new());
        let mut ctx = plain_ctx();
        ctx.joins_parent_episode = true;
        ctx.worker_monitor_scope = Some("parent-scope".to_owned());
        let ctx = Rc::new(ctx);
        plain_turn(&deps, &ctx).await;
        assert!(deps.plain_steps.borrow().is_empty());
        assert_eq!(ctx.plain_loop_step_index.get(), 0.0);
    });
}

// ─── The read-only streak ────────────────────────────────────────────────────

const LIMIT: u32 = ControlLoopTracker::READ_ONLY_STREAK_LIMIT;
const STALL: u32 = ControlLoopTracker::READ_ONLY_STALL_THRESHOLD;

/// The run context with a tracker whose text-only gate is out of reach.
fn tracked_ctx() -> (Rc<EngineRunContext>, Rc<RefCell<ControlLoopTracker>>) {
    let mut ctx = plain_ctx();
    let tracker = Rc::new(RefCell::new(ControlLoopTracker::new(ControlLoopConfig {
        stale_analysis_threshold: Some(100.0),
        ..ControlLoopConfig::default()
    })));
    ctx.control_loop_tracker = Some(tracker.clone());
    (Rc::new(ctx), tracker)
}

fn mark(tracker: &RefCell<ControlLoopTracker>, name: &str, fingerprint: &str) {
    tracker
        .borrow_mut()
        .mark_tool_execution(Some(name), Some(&fingerprint.into()), None);
}

fn gate(session: &SessionRef, prefix: &str) -> Option<String> {
    user_texts(session)
        .into_iter()
        .find(|t| t.starts_with(prefix))
}

#[test]
fn streak_adds_the_gate_after_the_results() {
    run(async {
        let deps = Rc::new(Deps::new());
        let (ctx, tracker) = tracked_ctx();
        for i in 0..LIMIT - 2 {
            mark(
                &tracker,
                "vault_search",
                &format!(r#"vault_search:{{"query":"q{i}"}}"#),
            );
        }
        plain_turn(&deps, &ctx).await;
        let found = gate(&ctx.session, "[READ-ONLY STREAK]").expect("the gate");
        assert!(found.contains("Do not read more first"));
        let answer = blocks(&messages(&ctx.session).pop().unwrap());
        assert_eq!(
            answer.iter().take(2).map(block_type).collect::<Vec<_>>(),
            ["tool_result", "tool_result"]
        );
    });
}

#[test]
fn streak_second_one_restricts_the_tools() {
    run(async {
        let deps = Rc::new(Deps::new());
        let (ctx, tracker) = tracked_ctx();
        let fill = |prefix: &str| {
            for i in 0..LIMIT - 2 {
                mark(
                    &tracker,
                    "vault_search",
                    &format!(r#"vault_search:{{"query":"{prefix}{i}"}}"#),
                );
            }
        };
        fill("a");
        plain_turn(&deps, &ctx).await;
        assert!(!ctx.restrict_to_progress_tools.get());
        assert!(gate(&ctx.session, "[READ-ONLY STREAK]").is_some());
        fill("b");
        plain_turn(&deps, &ctx).await;
        assert!(ctx.restrict_to_progress_tools.get());
        assert!(gate(&ctx.session, "[READ-ONLY STREAK ×2]").is_some());
    });
}

fn building(build: &'static str) -> Deps {
    Deps::answering(move |calls| {
        calls
            .iter()
            .map(|c| {
                let content = if c.name == "dotnet_build" {
                    build
                } else {
                    "ok"
                };
                result(c, content, Some(false))
            })
            .collect()
    })
}

#[test]
fn streak_level_restarts_on_a_verified_change() {
    run(async {
        let deps = Rc::new(building(
            "Build succeeded.\n    0 Warning(s)\n    0 Error(s)",
        ));
        let (ctx, tracker) = tracked_ctx();
        for round in 0..2 {
            for i in 0..LIMIT {
                mark(
                    &tracker,
                    "file_read",
                    &format!(r#"file_read:{{"path":"r{round}-{i}"}}"#),
                );
            }
            assert!(
                tracker
                    .borrow_mut()
                    .take_unreported_read_only_stall()
                    .is_some()
            );
        }
        assert_eq!(tracker.borrow().get_read_only_streak_reports(), 2);

        let fix_and_build = [
            call(
                "tc-w",
                "file_write",
                &[
                    ("path", "Assets/Scripts/Player.cs"),
                    ("content", "class Player {}"),
                ],
            ),
            call("tc-b", "dotnet_build", &[]),
        ];
        Turn::new(&fix_and_build, state("fix it", AgentPhase::Planning), "")
            .run(&deps, &ctx)
            .await;

        assert_eq!(ctx.self_verification.borrow().get_clean_verdict_count(), 1);
        assert_eq!(tracker.borrow().get_stall_episodes(), 0);
        assert_eq!(tracker.borrow().get_read_only_streak_reports(), 0);
    });
}

#[test]
fn streak_clean_check_with_no_change_earns_nothing() {
    run(async {
        let deps = Rc::new(building("Build succeeded.\n    0 Error(s)"));
        let (ctx, tracker) = tracked_ctx();
        for round in 0..2 {
            for i in 0..LIMIT {
                mark(
                    &tracker,
                    "file_read",
                    &format!(r#"file_read:{{"path":"q{round}-{i}"}}"#),
                );
            }
            tracker.borrow_mut().take_unreported_read_only_stall();
        }
        assert!(!tracker.borrow().had_mutations_since_last_reset());
        Turn::new(
            &[call("tc-b", "dotnet_build", &[])],
            state("check", AgentPhase::Planning),
            "",
        )
        .run(&deps, &ctx)
        .await;
        assert_eq!(ctx.self_verification.borrow().get_clean_verdict_count(), 1);
        assert_eq!(tracker.borrow().get_stall_episodes(), 2);
    });
}

#[test]
fn streak_short_adds_nothing() {
    run(async {
        let deps = Rc::new(Deps::new());
        let (ctx, _tracker) = tracked_ctx();
        plain_turn(&deps, &ctx).await;
        assert!(gate(&ctx.session, "[READ-ONLY STREAK]").is_none());
    });
}

// ─── A check polled with the same answer ─────────────────────────────────────

async fn poll(deps: &Rc<Deps>, ctx: &Rc<EngineRunContext>) {
    Turn::new(
        &[call("tc-p", "unity_compile_status", &[])],
        state("wait for compile", AgentPhase::Planning),
        "",
    )
    .run(deps, ctx)
    .await;
}

#[test]
fn polling_identical_answers_raise_the_gate() {
    run(async {
        let deps = Rc::new(Deps::answering(|calls| {
            calls
                .iter()
                .map(|c| result(c, "Compilation idle.", Some(false)))
                .collect()
        }));
        let (ctx, _tracker) = tracked_ctx();
        for _ in 0..STALL {
            poll(&deps, &ctx).await;
        }
        assert!(gate(&ctx.session, "[READ-ONLY STREAK]").is_some_and(|g| g.contains("same check")));
    });
}

#[test]
fn polling_changing_answers_raise_nothing() {
    run(async {
        let n = Cell::new(0);
        let deps = Rc::new(Deps::answering(move |calls| {
            calls
                .iter()
                .map(|c| {
                    n.set(n.get() + 1);
                    result(c, &format!("Compiling, {}% done", n.get()), Some(false))
                })
                .collect()
        }));
        let (ctx, _tracker) = tracked_ctx();
        for _ in 0..STALL * 2 {
            poll(&deps, &ctx).await;
        }
        assert!(gate(&ctx.session, "[READ-ONLY STREAK]").is_none());
    });
}

// ─── A write refused while planning ──────────────────────────────────────────

/// The tool turn's arguments as the spine passes them: the turn's calls, split by its phase.
fn split_turn(made: &[ToolCall], state: AgentState) -> Turn {
    let split = split_calls_by_phase(made, state.phase, &|name, phase| {
        name == "file_write" && phase != AgentPhase::Executing
    });
    let mut turn = Turn::new(&[], state, "");
    turn.split = split;
    turn
}

fn file_reads(n: usize) -> Vec<ToolCall> {
    (0..n)
        .map(|i| {
            call(
                &format!("tc-r{i}"),
                "file_read",
                &[("path", &format!("f{i}.txt"))],
            )
        })
        .collect()
}

fn write_call() -> ToolCall {
    call(
        "tc-w",
        "file_write",
        &[("path", "notes/a.txt"), ("content", "A")],
    )
}

fn writing(write_result: fn(&ToolCall) -> ToolResult) -> Deps {
    Deps::answering(move |calls| {
        calls
            .iter()
            .map(|c| {
                if c.name == "file_write" {
                    write_result(c)
                } else {
                    result(c, "read", Some(false))
                }
            })
            .collect()
    })
}

fn refused(c: &ToolCall) -> ToolResult {
    phase_write_refusal_result(&c.id, AgentPhase::Planning)
}

fn written(c: &ToolCall) -> ToolResult {
    result(c, "File written: notes/a.txt", Some(false))
}

fn planning() -> AgentState {
    state("write a note", AgentPhase::Planning)
}

fn executing() -> AgentState {
    let mut state = planning();
    state.phase = AgentPhase::Executing;
    state
}

fn reads_and_write(n: usize) -> Vec<ToolCall> {
    let mut made = file_reads(n);
    made.push(write_call());
    made
}

#[test]
fn refused_write_is_neither_progress_nor_a_change() {
    run(async {
        let (ctx, tracker) = tracked_ctx();
        let deps = Rc::new(writing(refused));
        split_turn(&reads_and_write(2), planning())
            .run(&deps, &ctx)
            .await;
        assert_eq!(tracker.borrow().get_consecutive_read_only_tool_calls(), 2);
        assert!(!tracker.borrow().had_mutations_since_last_reset());
    });
}

#[test]
fn write_that_ran_does_both() {
    run(async {
        let (ctx, tracker) = tracked_ctx();
        let deps = Rc::new(writing(written));
        split_turn(&reads_and_write(2), executing())
            .run(&deps, &ctx)
            .await;
        assert_eq!(tracker.borrow().get_consecutive_read_only_tool_calls(), 0);
        assert!(tracker.borrow().had_mutations_since_last_reset());
    });
}

#[test]
fn progress_line_names_the_calls_that_ran() {
    run(async {
        let mut deps = writing(refused);
        deps.progress = true;
        let deps = Rc::new(deps);
        let only_refused = split_turn(&[write_call()], planning())
            .run(&deps, &Rc::new(plain_ctx()))
            .await;
        assert!(deps.progress_calls.borrow().is_empty());
        assert!(only_refused.progress_signal.is_none());

        let mut mixed = writing(refused);
        mixed.progress = true;
        let mixed = Rc::new(mixed);
        split_turn(&reads_and_write(1), planning())
            .run(&mixed, &Rc::new(plain_ctx()))
            .await;
        assert_eq!(mixed.progress_calls.borrow().last(), Some(&file_reads(1)));
    });
}

#[test]
fn consensus_skips_a_batch_in_which_nothing_ran() {
    run(async {
        let consensus = |write_result: fn(&ToolCall) -> ToolResult| {
            let classifier = Rc::new(Destructive::default());
            let mut deps = writing(write_result);
            deps.consensus = Some(Reviewer::new(ConsensusStrategy::Skip, true, ""));
            deps.consensus_mode = ConsensusMode::Always;
            deps.estimator = Some(Rc::new(Sure(0.1)));
            deps.router = true;
            deps.classifier = classifier.clone();
            (Rc::new(deps), classifier)
        };
        let (deps, classifier) = consensus(refused);
        split_turn(&[write_call()], planning())
            .run(&deps, &Rc::new(plain_ctx()))
            .await;
        assert_eq!(classifier.0.get(), 0);

        let (deps, classifier) = consensus(written);
        split_turn(&[write_call()], executing())
            .run(&deps, &Rc::new(plain_ctx()))
            .await;
        assert!(classifier.0.get() > 0);
    });
}

#[test]
fn session_answers_every_call_in_order() {
    run(async {
        let deps = Rc::new(Deps::answering(|calls| {
            calls
                .iter()
                .map(|c| result(c, &format!("read {}", text_of(Some(&c.id))), Some(false)))
                .collect()
        }));
        let ctx = Rc::new(plain_ctx());
        let mut made = file_reads(2);
        made.insert(1, write_call());
        let turn = split_turn(&made, planning()).run(&deps, &ctx).await;

        let executed: Vec<String> = deps
            .executed
            .borrow()
            .iter()
            .flat_map(|(calls, _)| calls.iter().map(|c| text_of(Some(&c.id))))
            .collect();
        assert_eq!(executed, ["tc-r0", "tc-r1"]);
        assert_eq!(
            turn.trace
                .iter()
                .map(|t| t.row.tool_call_id.clone())
                .collect::<Vec<_>>(),
            ["tc-r0", "tc-r1"].map(Value::from)
        );
        assert_eq!(
            turn.advanced_state
                .unwrap()
                .step_results
                .iter()
                .map(|s| s.tool_name.clone())
                .collect::<Vec<_>>(),
            ["file_read", "file_read"]
        );
        let all = messages(&ctx.session);
        let made_ids: Vec<String> = all[0]
            .get("tool_calls")
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .map(|c| text_of(c.get("id")))
            .collect();
        assert_eq!(made_ids, ["tc-r0", "tc-w", "tc-r1"]);
        let answers: Vec<Value> = blocks(&all[1])
            .into_iter()
            .filter(|b| block_type(b) == "tool_result")
            .collect();
        assert_eq!(
            answers
                .iter()
                .map(|b| (
                    text_of(b.get("tool_use_id")),
                    b.get("is_error").and_then(Value::as_bool) == Some(true)
                ))
                .collect::<Vec<_>>(),
            [
                ("tc-r0".to_owned(), false),
                ("tc-w".to_owned(), true),
                ("tc-r1".to_owned(), false)
            ]
        );
        assert_eq!(
            answers[1].get("content").and_then(Value::as_str),
            Some(&refused(&write_call()).content)
        );
    });
}

#[test]
fn turn_in_which_nothing_ran_takes_no_step() {
    run(async {
        let deps = Rc::new(Deps::answering(|_| Vec::new()));
        let turn = split_turn(&[write_call()], planning())
            .run(&deps, &Rc::new(plain_ctx()))
            .await;
        assert!(deps.executed.borrow().is_empty());
        assert!(turn.trace.is_empty());
        let advanced = turn.advanced_state.unwrap();
        assert!(advanced.step_results.is_empty());
        assert_eq!(advanced.iteration, planning().iteration);
    });
}

#[test]
fn only_a_write_that_ran_and_failed_marks_the_step_failed() {
    run(async {
        let refused_only = Rc::new(writing(refused));
        split_turn(&[write_call()], planning())
            .run(&refused_only, &Rc::new(plain_ctx()))
            .await;
        assert!(!refused_only.plain_steps.borrow()[0].prior_batch_failed);

        let failed = Rc::new(writing(|c| {
            result(c, "Error: could not write file (EISDIR)", Some(true))
        }));
        split_turn(&[write_call()], executing())
            .run(&failed, &Rc::new(plain_ctx()))
            .await;
        assert!(failed.plain_steps.borrow()[0].prior_batch_failed);
    });
}
