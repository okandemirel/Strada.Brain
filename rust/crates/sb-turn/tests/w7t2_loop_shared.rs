//! The counterparts of `orchestrator-loop-shared.test.ts`.
#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Once;

use sb_config::config::config_types::ConsensusMode;
use sb_contracts::agent_core::routing::routing_types::*;
use sb_contracts::agents::agent_state::{AgentPhase, create_initial_state};
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::agents::supervisor::supervisor_types::WorkerRunResult;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value, stringify};
use sb_kernel::agent_core::engine::phase_write_access::{
    phase_write_refusal, split_calls_by_phase,
};
use sb_kernel::agent_core::routing::confidence_estimator::EstimateContext;
use sb_kernel::agent_core::routing::consensus_manager::VerifyParams;
use sb_kernel::agent_core::routing::task_classifier::TaskClassifier;
use sb_log::get_log_ring_buffer;
use sb_session::agents::memory_refresher::{RefreshReason, RefreshResult, ShouldRefreshResult};
use sb_session::agents::orchestrator_session_manager::{Session, SessionRef};
use sb_turn::agents::orchestrator_consensus::Consulting;
use sb_turn::agents::orchestrator_loop_shared::*;
use sb_turn::agents::orchestrator_supervisor_routing::{
    SupervisorAssignment, SupervisorExecutionStrategy, SupervisorRole,
};
use sb_turn::agents::orchestrator_tool_execution::*;
use sb_verify::agents::autonomy::error_recovery::ErrorAnalysis;
use sb_verify::agents::autonomy::execution_journal::ToolBatch;

fn run<F: std::future::Future<Output = ()> + 'static>(work: F) {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let dir = tempfile::tempdir().unwrap().keep();
        sb_log::create_logger("debug", &dir.join("test.log").to_string_lossy()).unwrap();
    });
    sb_rt::run(work).unwrap();
}

// ---------------------------------------------------------------------------
// executeAndTrackTools
// ---------------------------------------------------------------------------

fn call(id: &str, name: &str, path: Option<&str>) -> ToolCall {
    ToolCall {
        id: id.to_owned().into(),
        name: name.to_owned().into(),
        input: Value::Object(path.into_iter().map(|p| ("path", Value::from(p))).collect()),
        provider_metadata: None,
    }
}

fn read_call() -> ToolCall {
    call("tc-1", "read_file", Some("a.ts"))
}

fn contents(id: &str, is_error: Option<bool>) -> ToolResult {
    ToolResult {
        tool_call_id: id.to_owned().into(),
        content: "file contents".into(),
        is_error,
        metadata: None,
    }
}

/// `makeTrackingParams`: collaborators that record, and a planner that may throw.
#[derive(Clone, Default)]
struct Tracking {
    tracked: Rc<Cell<u32>>,
    throws: Option<&'static str>,
}

struct Planner(Tracking);

impl PlanTracking for Planner {
    fn track_tool_call(
        &mut self,
        _name: &str,
        _is_error: bool,
        _input: &Object,
        _output: &JsString,
        _metadata: Option<&Object>,
    ) {
        self.0.tracked.set(self.0.tracked.get() + 1);
    }

    fn record_error(&mut self, _summary: JsString) {}
}

struct Quiet(Tracking);

impl Verifying for Quiet {
    fn track(&mut self, _: &str, _: &Object, _: &ToolResult) -> Result<(), AppError> {
        // The planner's mock cannot fail here, so its throw is the next collaborator's.
        self.0
            .throws
            .map_or(Ok(()), |message| Err(AppError::new(message)))
    }

    fn ingest_worker_result(&mut self, _: &WorkerRunResult) {}
}

impl Conforming for Quiet {
    fn track_tool_call(
        &mut self,
        _: &str,
        _: &Object,
        _: bool,
        _: &JsString,
        _: Option<&Object>,
    ) -> Result<(), AppError> {
        Ok(())
    }
}

impl Recovering for Quiet {
    fn analyze(&mut self, _: &str, _: &ToolResult) -> Result<Option<ErrorAnalysis>, AppError> {
        Ok(None)
    }
}

impl BatchJournal for Quiet {
    fn record_tool_batch(&mut self, _: &ToolBatch<'_>) {}
}

fn tracker_of(tracking: Tracking) -> TrackToolResults {
    Box::new(move |chat_id, calls, results| {
        track_and_record_tool_results(ToolTrackingParams {
            chat_id,
            tool_calls: calls,
            tool_results: results,
            task_planner: &mut Planner(tracking.clone()),
            self_verification: &mut Quiet(tracking.clone()),
            strada_conformance: &mut Quiet(tracking.clone()),
            error_recovery: &mut Quiet(tracking.clone()),
            execution_journal: &mut Quiet(tracking.clone()),
            agent_phase: AgentPhase::Executing,
            provider_name: "test-provider",
            model_id: None,
            emit_tool_result: &|_, _, _, _| Ok(()),
            worker_collector: None,
            workspace_id: None,
        })
    })
}

type Executed = Rc<RefCell<Vec<(String, Vec<ToolCall>)>>>;

/// `vi.fn` over `executeToolCalls`.
fn executing(outcome: Result<Vec<ToolResult>, &'static str>, seen: &Executed) -> RunToolCalls {
    let seen = Rc::clone(seen);
    Box::new(move |chat_id, calls| {
        seen.borrow_mut().push((chat_id, calls));
        Box::pin(async move { outcome.map_err(AppError::new) })
    })
}

fn params(
    chat: &str,
    text: &str,
    calls: Vec<ToolCall>,
    run: RunToolCalls,
) -> (ExecuteAndTrackToolsParams, SessionRef, Tracking) {
    let session: SessionRef = Rc::new(RefCell::new(Session::default()));
    let tracking = Tracking::default();
    let params = ExecuteAndTrackToolsParams {
        chat_id: chat.to_owned(),
        response_text: text.into(),
        tool_calls: calls,
        split: None,
        session: Rc::clone(&session),
        execute_tool_calls: run,
        track: tracker_of(tracking.clone()),
    };
    (params, session, tracking)
}

async fn execute(params: ExecuteAndTrackToolsParams) -> Result<Vec<ToolResult>, AppError> {
    sb_rt::start(execute_and_track_tools(params)).await
}

fn message_json(session: &SessionRef, at: usize) -> String {
    let message = Value::Object((*session.borrow().messages[at]).clone());
    stringify(&message).unwrap()
}

#[test]
fn pushes_the_assistant_message_executes_tools_and_tracks_results() {
    run(async {
        let seen = Executed::default();
        let results = vec![contents("tc-1", Some(false))];
        let (p, session, _) = params(
            "c1",
            "Let me read the file.",
            vec![read_call()],
            executing(Ok(results.clone()), &seen),
        );
        let out = execute(p).await.unwrap();

        assert_eq!(session.borrow().messages.len(), 1);
        assert_eq!(
            message_json(&session, 0),
            r#"{"role":"assistant","content":"Let me read the file.","tool_calls":[{"id":"tc-1","name":"read_file","input":{"path":"a.ts"}}]}"#
        );
        assert_eq!(*seen.borrow(), vec![("c1".to_owned(), vec![read_call()])]);
        assert_eq!(out, results);
    });
}

#[test]
fn logs_one_tool_call_line_per_call_successes_included() {
    run(async {
        let seen = Executed::default();
        let (p, _, _) = params(
            "c3",
            "text",
            vec![read_call()],
            executing(Ok(vec![contents("tc-1", Some(false))]), &seen),
        );
        execute(p).await.unwrap();

        let lines: Vec<_> = get_log_ring_buffer()
            .into_iter()
            .filter(|e| e.message == *"Tool call")
            .filter_map(|e| e.meta)
            .filter(|m| {
                m.get("chatId")
                    .and_then(Value::as_str)
                    .is_some_and(|c| *c == *"c3")
            })
            .collect();
        assert_eq!(lines.len(), 1);
        let meta = &lines[0];
        assert!(*meta.get("tool").and_then(Value::as_str).unwrap() == *"read_file");
        assert!(*meta.get("target").and_then(Value::as_str).unwrap() == *"a.ts");
        assert_eq!(meta.get("ok").and_then(Value::as_bool), Some(true));
    });
}

#[test]
fn passes_tracking_params_through_to_track_and_record_tool_results() {
    run(async {
        let seen = Executed::default();
        let (p, _, tracking) = params(
            "c2",
            "text",
            vec![read_call()],
            executing(Ok(vec![contents("tc-1", Some(false))]), &seen),
        );
        execute(p).await.unwrap();
        assert_eq!(tracking.tracked.get(), 1);
    });
}

#[test]
fn answers_every_call_id_with_a_failed_tool_result_when_execution_throws_then_rethrows() {
    run(async {
        let seen = Executed::default();
        let calls = vec![read_call(), call("tc-2", "show_plan", None)];
        let (p, session, _) = params(
            "c4",
            "",
            calls,
            executing(Err("Bad Request: message is too long"), &seen),
        );
        let error = execute(p).await.unwrap_err();
        assert!(error.message.contains("message is too long"));

        assert_eq!(session.borrow().messages.len(), 2);
        assert_eq!(
            message_json(&session, 1),
            r#"{"role":"user","content":[{"type":"tool_result","tool_use_id":"tc-1","content":"Tool execution failed: Bad Request: message is too long","is_error":true},{"type":"tool_result","tool_use_id":"tc-2","content":"Tool execution failed: Bad Request: message is too long","is_error":true}]}"#
        );
    });
}

#[test]
fn answers_a_refused_call_with_its_refusal_in_the_models_order_when_the_run_calls_throw() {
    run(async {
        let seen = Executed::default();
        let write = call("tc-w", "file_write", Some("a.ts"));
        let split =
            split_calls_by_phase(&[write, read_call()], AgentPhase::Planning, &|name, _| {
                name == "file_write"
            });
        let (mut p, session, _) = params(
            "c6",
            "",
            split.runnable.clone(),
            executing(Err("Bad Request: message is too long"), &seen),
        );
        p.split = Some(split);
        let error = execute(p).await.unwrap_err();
        assert!(error.message.contains("message is too long"));

        assert_eq!(*seen.borrow(), vec![("c6".to_owned(), vec![read_call()])]);
        let session_ref = session.borrow();
        let ids: Vec<String> = match session_ref.messages[0].get("tool_calls") {
            Some(Value::Array(calls)) => calls
                .iter()
                .map(|c| {
                    c.get("id")
                        .and_then(Value::as_str)
                        .unwrap()
                        .to_string_lossy()
                })
                .collect(),
            _ => Vec::new(),
        };
        assert_eq!(ids, ["tc-w", "tc-1"]);
        drop(session_ref);
        let refusal = stringify(&Value::from(
            phase_write_refusal(AgentPhase::Planning).as_str(),
        ))
        .unwrap();
        assert_eq!(
            message_json(&session, 1),
            format!(
                r#"{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"tc-w","content":{refusal},"is_error":true}},{{"type":"tool_result","tool_use_id":"tc-1","content":"Tool execution failed: Bad Request: message is too long","is_error":true}}]}}"#
            )
        );
    });
}

#[test]
fn keeps_the_real_results_when_tracking_throws_after_the_tools_ran() {
    run(async {
        let seen = Executed::default();
        let (mut p, session, _) = params(
            "c5",
            "",
            vec![read_call()],
            executing(Ok(vec![contents("tc-1", None)]), &seen),
        );
        p.track = tracker_of(Tracking {
            throws: Some("tracker broke"),
            ..Tracking::default()
        });
        let error = execute(p).await.unwrap_err();
        assert!(error.message.contains("tracker broke"));

        // `is_error: undefined` is not written.
        assert_eq!(
            message_json(&session, 1),
            r#"{"role":"user","content":[{"type":"tool_result","tool_use_id":"tc-1","content":"file contents"}]}"#
        );
    });
}

// ---------------------------------------------------------------------------
// refreshMemoryIfNeeded
// ---------------------------------------------------------------------------

struct Refresher {
    check: Result<bool, &'static str>,
    refreshes: RefCell<VecDeque<RefreshResult>>,
    refresh_calls: Cell<u32>,
}

impl Refreshing for Refresher {
    fn should_refresh(
        &self,
        _iteration: f64,
        _recent_context: JsString,
        _chat_id: String,
    ) -> LocalFuture<'static, Result<ShouldRefreshResult, AppError>> {
        let check = self.check;
        Box::pin(async move {
            let should = check.map_err(AppError::new)?;
            Ok(ShouldRefreshResult {
                should,
                reason: if should {
                    RefreshReason::Periodic
                } else {
                    RefreshReason::None
                },
                cosine_distance: None,
            })
        })
    }

    fn refresh(
        &self,
        _query: JsString,
        _chat_id: String,
        _reason: RefreshReason,
        _iteration: f64,
        _cosine_distance: Option<f64>,
    ) -> LocalFuture<'static, Result<RefreshResult, AppError>> {
        self.refresh_calls.set(self.refresh_calls.get() + 1);
        let mut queue = self.refreshes.borrow_mut();
        // `mockResolvedValue`: the last one repeats.
        let next = if queue.len() > 1 {
            queue.pop_front()
        } else {
            queue.front().cloned()
        };
        Box::pin(async move { next.ok_or_else(|| AppError::new("not scripted")) })
    }
}

fn refresher(
    check: Result<bool, &'static str>,
    refreshes: impl IntoIterator<Item = RefreshResult>,
) -> Rc<Refresher> {
    Rc::new(Refresher {
        check,
        refreshes: RefCell::new(refreshes.into_iter().collect()),
        refresh_calls: Cell::new(0),
    })
}

fn refreshed() -> RefreshResult {
    RefreshResult {
        triggered: true,
        reason: RefreshReason::Periodic,
        new_memory_context: None,
        new_rag_context: None,
        new_insights: None,
        new_instinct_ids: None,
        duration_ms: 1.0,
        retrieval_number: 1.0,
    }
}

fn refresh_params(
    memory: Option<Rc<Refresher>>,
    iteration: f64,
    query_context: &str,
) -> RefreshMemoryParams {
    RefreshMemoryParams {
        memory_refresher: memory.map(|m| m as Rc<dyn Refreshing>),
        iteration,
        query_context: query_context.into(),
        chat_id: "c1".to_owned(),
        agent_state: create_initial_state("test task".into()),
        on_new_instinct_ids: None,
    }
}

async fn refresh(params: RefreshMemoryParams) -> RefreshMemoryResult {
    refresh_memory_if_needed(params).await
}

fn recalled(result: &RefreshMemoryResult) -> String {
    result.recalled.as_ref().unwrap().to_string_lossy()
}

#[test]
fn returns_the_state_unchanged_and_recalls_nothing_when_the_refresher_is_null() {
    run(async {
        let p = refresh_params(None, 1.0, "hello");
        let base = p.agent_state.clone();
        let result = refresh(p).await;
        assert_eq!(result.recalled, None);
        assert_eq!(result.agent_state, base);
    });
}

#[test]
fn recalls_nothing_when_should_refresh_returns_false() {
    run(async {
        let memory = refresher(Ok(false), []);
        let result = refresh(refresh_params(Some(Rc::clone(&memory)), 1.0, "hello")).await;
        assert_eq!(result.recalled, None);
        assert_eq!(memory.refresh_calls.get(), 0);
    });
}

#[test]
fn returns_the_new_memory_and_code_context_as_one_block_when_refresh_triggers() {
    run(async {
        let memory = refresher(
            Ok(true),
            [RefreshResult {
                new_memory_context: Some("new memory".into()),
                new_rag_context: Some("new rag".into()),
                duration_ms: 10.0,
                ..refreshed()
            }],
        );
        let result = refresh(refresh_params(Some(memory), 3.0, "context")).await;
        let text = recalled(&result);
        assert!(text.contains("## Relevant Memory\nnew memory"));
        assert!(text.contains("new rag"));
        assert!(text.starts_with("## Recalled during this task"));
        // No `systemPrompt`: these are all the members.
        let RefreshMemoryResult {
            agent_state: _,
            recalled: _,
        } = result;
    });
}

#[test]
fn returns_each_refreshs_own_recall_and_accumulates_insights() {
    run(async {
        let memory = refresher(
            Ok(true),
            [
                RefreshResult {
                    new_rag_context: Some("chunk Y".into()),
                    new_insights: Some(vec!["b".into()]),
                    ..refreshed()
                },
                RefreshResult {
                    new_rag_context: Some("chunk Z".into()),
                    new_memory_context: Some("memory M".into()),
                    retrieval_number: 2.0,
                    ..refreshed()
                },
            ],
        );
        let mut p = refresh_params(Some(Rc::clone(&memory)), 5.0, "q");
        p.agent_state.learned_insights = vec!["a".into()];
        let first = refresh(p).await;
        let mut p = refresh_params(Some(memory), 10.0, "q");
        p.agent_state = first.agent_state.clone();
        let second = refresh(p).await;

        for chunk in ["chunk Z", "## Relevant Memory\nmemory M"] {
            assert!(recalled(&second).contains(chunk));
        }
        assert!(recalled(&first).contains("chunk Y"));
        assert!(!recalled(&second).contains("chunk Y"));
        assert_eq!(
            second.agent_state.learned_insights,
            vec![JsString::from("a"), JsString::from("b")]
        );
    });
}

#[test]
fn bounds_what_one_refresh_adds_keeping_its_head_and_its_tail() {
    run(async {
        let memory = refresher(
            Ok(true),
            [RefreshResult {
                new_memory_context: Some(format!("FIRST {}", "i".repeat(8_000)).as_str().into()),
                new_rag_context: Some(format!("NEWEST {}", "n".repeat(8_000)).as_str().into()),
                ..refreshed()
            }],
        );
        let result = refresh(refresh_params(Some(memory), 5.0, "q")).await;
        assert!(result.recalled.as_ref().unwrap().len() < 13_000);
        assert!(recalled(&result).contains("FIRST"));
        assert!(recalled(&result).ends_with(&"n".repeat(100)));
    });
}

#[test]
fn updates_agent_state_insights_when_refresh_provides_them() {
    run(async {
        let memory = refresher(
            Ok(true),
            [RefreshResult {
                new_insights: Some(vec!["insight-1".into()]),
                duration_ms: 5.0,
                ..refreshed()
            }],
        );
        let result = refresh(refresh_params(Some(memory), 1.0, "q")).await;
        assert_eq!(
            result.agent_state.learned_insights,
            vec![JsString::from("insight-1")]
        );
    });
}

#[test]
fn calls_on_new_instinct_ids_when_refresh_provides_instinct_ids() {
    run(async {
        let memory = refresher(
            Ok(true),
            [RefreshResult {
                new_instinct_ids: Some(vec!["inst-1".to_owned(), "inst-2".to_owned()]),
                duration_ms: 5.0,
                ..refreshed()
            }],
        );
        let told: Rc<RefCell<Vec<Vec<String>>>> = Rc::default();
        let sink = Rc::clone(&told);
        let mut p = refresh_params(Some(memory), 1.0, "q");
        p.on_new_instinct_ids = Some(Box::new(move |ids| {
            sink.borrow_mut().push(ids.to_vec());
            Ok(())
        }));
        refresh(p).await;
        assert_eq!(*told.borrow(), [["inst-1", "inst-2"]]);
    });
}

#[test]
fn does_not_call_on_new_instinct_ids_when_no_callback_is_provided() {
    run(async {
        let memory = refresher(
            Ok(true),
            [RefreshResult {
                new_instinct_ids: Some(vec!["inst-1".to_owned()]),
                duration_ms: 5.0,
                ..refreshed()
            }],
        );
        let result = refresh(refresh_params(Some(memory), 1.0, "q")).await;
        assert_eq!(result.recalled, None);
    });
}

#[test]
fn swallows_errors_from_should_refresh() {
    run(async {
        let memory = refresher(Err("network error"), []);
        let result = refresh(refresh_params(Some(memory), 1.0, "q")).await;
        assert_eq!(result.recalled, None);
    });
}

// ---------------------------------------------------------------------------
// runConsensusIfAvailable
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Manager {
    consulted: RefCell<Vec<TaskClassification>>,
}

impl Consulting for Manager {
    fn should_consult(&self, _: f64, task: TaskClassification, _: f64) -> ConsensusStrategy {
        self.consulted.borrow_mut().push(task);
        ConsensusStrategy::Skip
    }

    fn verify(self: Rc<Self>, _: VerifyParams) -> LocalFuture<'static, ConsensusResult> {
        unreachable!("a skipped consultation verifies nothing")
    }
}

/// The mocked classifier: what it was asked about.
#[derive(Default)]
struct Classifier {
    asked: RefCell<Vec<JsString>>,
}

impl Classifying for Classifier {
    fn classify(&self, prompt: &JsString) -> TaskClassification {
        self.asked.borrow_mut().push(prompt.clone());
        plain_task()
    }

    fn classify_tool_call(&self, _: &str, _: &Object) -> TaskClassification {
        plain_task()
    }
}

#[derive(Default)]
struct Estimator(Cell<u32>);

impl Estimating for Estimator {
    fn estimate(&self, _: &EstimateContext<'_>) -> f64 {
        self.0.set(self.0.get() + 1);
        0.9
    }
}

struct Unused;

#[async_trait::async_trait(?Send)]
impl IAIProvider for Unused {
    fn name(&self) -> String {
        "unused".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }

    async fn chat(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        unreachable!("no reviewer is asked")
    }
}

fn plain_task() -> TaskClassification {
    TaskClassification {
        r#type: TaskType::CodeGeneration,
        complexity: TaskComplexity::Moderate,
        criticality: TaskCriticality::Medium,
    }
}

fn assignment(role: SupervisorRole, provider: &str, model: &str) -> SupervisorAssignment {
    SupervisorAssignment {
        role,
        provider_name: provider.to_owned(),
        model_id: Some(model.to_owned()),
        provider: Rc::new(Unused),
        reason: "because".to_owned(),
        trace_source: None,
        assignment_version: None,
        catalog_version: None,
        served_by: None,
        substitution: None,
    }
}

struct Consensus {
    manager: Rc<Manager>,
    classifier: Rc<Classifier>,
    estimator: Rc<Estimator>,
}

/// `makeCtx`.
fn consensus() -> (Consensus, ConsensusContext) {
    let mocks = Consensus {
        manager: Rc::default(),
        classifier: Rc::default(),
        estimator: Rc::default(),
    };
    let executor = assignment(SupervisorRole::Executor, "p1", "m1");
    let ctx = ConsensusContext {
        consensus_manager: Some(Rc::clone(&mocks.manager) as Rc<dyn Consulting>),
        consensus_mode: ConsensusMode::Auto,
        confidence_estimator: Some(Rc::clone(&mocks.estimator) as Rc<dyn Estimating>),
        available_provider_count: Box::new(|| Ok(2.0)),
        task_classifier: Rc::clone(&mocks.classifier) as Rc<dyn Classifying>,
        prompt: "test prompt".into(),
        response_text: "result text".into(),
        tool_calls: vec![call("tc-1", "read_file", None)],
        current_assignment: executor.clone(),
        current_provider_capabilities: None,
        agent_state: create_initial_state("task".into()),
        execution_strategy: SupervisorExecutionStrategy {
            task: plain_task(),
            planner: executor.clone(),
            executor: executor.clone(),
            reviewer: assignment(SupervisorRole::Reviewer, "p2", "m2"),
            synthesizer: executor,
            uses_multiple_providers: true,
            provider_pinned: false,
        },
        identity_key: "ik-1".to_owned(),
        chat_id: "c1".to_owned(),
        log_label: None,
        on_usage: None,
        resolve_consensus_review_assignment: Box::new(|_, _, _| Ok(None)),
        record_execution_trace: Rc::new(|_| {}),
        record_phase_outcome: Rc::new(|_| {}),
    };
    (mocks, ctx)
}

async fn consult(ctx: ConsensusContext) {
    sb_rt::start(run_consensus_if_available(ctx)).await;
}

#[test]
fn returns_immediately_when_the_consensus_manager_is_absent() {
    run(async {
        let (mocks, mut ctx) = consensus();
        ctx.consensus_manager = None;
        consult(ctx).await;
        assert!(mocks.classifier.asked.borrow().is_empty());
    });
}

#[test]
fn returns_immediately_when_the_confidence_estimator_is_absent() {
    run(async {
        let (mocks, mut ctx) = consensus();
        ctx.confidence_estimator = None;
        consult(ctx).await;
        assert!(mocks.classifier.asked.borrow().is_empty());
    });
}

#[test]
fn calls_classify_estimate_and_run_consensus_verification() {
    run(async {
        let (mocks, mut ctx) = consensus();
        ctx.tool_calls = Vec::new();
        consult(ctx).await;
        assert_eq!(
            *mocks.classifier.asked.borrow(),
            [JsString::from("test prompt")]
        );
        assert_eq!(mocks.estimator.0.get(), 1);
    });
}

#[test]
fn skips_consensus_for_non_critical_tool_batches() {
    run(async {
        let (mocks, ctx) = consensus();
        consult(ctx).await;
        assert_eq!(mocks.estimator.0.get(), 0);
    });
}

/// A tool turn under `mode`, classified by the real classifier.
fn turn(
    mode: ConsensusMode,
    tool_calls: Vec<ToolCall>,
    prompt: &str,
) -> (Consensus, ConsensusContext) {
    let (mocks, mut ctx) = consensus();
    ctx.consensus_mode = mode;
    ctx.task_classifier = Rc::new(TaskClassifier::new());
    ctx.tool_calls = tool_calls;
    ctx.prompt = prompt.into();
    (mocks, ctx)
}

#[test]
fn a_destructive_call_is_reviewed_as_one_whatever_the_prompt_says() {
    run(async {
        let mut shell = call("tc-1", "shell_exec", None);
        let mut input = sb_js::json::Object::new();
        input.insert("command", "ls tide-logs");
        shell.input = Value::Object(input);
        let (mocks, ctx) = turn(
            ConsensusMode::Always,
            vec![shell],
            "List the tide gauge exports",
        );
        consult(ctx).await;
        assert_eq!(
            *mocks.manager.consulted.borrow(),
            [TaskClassification {
                r#type: TaskType::DestructiveOperation,
                complexity: TaskComplexity::Moderate,
                criticality: TaskCriticality::Critical,
            }]
        );
    });
}

#[test]
fn a_turn_with_no_destructive_call_is_not_reviewed_even_under_always() {
    run(async {
        let (mocks, ctx) = turn(
            ConsensusMode::Always,
            vec![call("tc-1", "file_read", Some("a.txt"))],
            "delete every tide log in the station",
        );
        consult(ctx).await;
        assert_eq!(mocks.estimator.0.get(), 0);
        assert!(mocks.manager.consulted.borrow().is_empty());
    });
}

#[test]
fn auto_and_disabled_leave_a_destructive_turn_unreviewed() {
    run(async {
        for mode in [ConsensusMode::Auto, ConsensusMode::Disabled] {
            let (mocks, ctx) = turn(
                mode,
                vec![call("tc-1", "git_push", None)],
                "Publish the tide gauge branch",
            );
            consult(ctx).await;
            assert_eq!(mocks.estimator.0.get(), 0, "{mode:?}");
            assert!(mocks.manager.consulted.borrow().is_empty(), "{mode:?}");
        }
    });
}

#[test]
fn swallows_errors_from_consensus_verification() {
    run(async {
        let (mocks, mut ctx) = consensus();
        ctx.tool_calls = Vec::new();
        // `should_consult` cannot fail by type, so the collaborator asked just before it does.
        ctx.available_provider_count = Box::new(|| Err(AppError::new("boom")));
        let verdict = sb_rt::start(run_consensus_if_available(ctx)).await;
        assert_eq!(verdict, None);
        assert_eq!(mocks.estimator.0.get(), 1);
    });
}
