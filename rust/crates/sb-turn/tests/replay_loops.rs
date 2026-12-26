//! Replays `W7-TURN2/loops.ts`: running and tracking a turn's calls, the memory refresh and the
//! consensus review, each collaborator call on its microtask turn. `SB_HELD_OUT_TURN2` names a
//! folder with further recordings.
#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use sb_config::config::config_types::ConsensusMode;
use sb_contracts::agent_core::routing::routing_types::*;
use sb_contracts::agents::agent_state::{AgentPhase, create_initial_state};
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::agents::supervisor::supervisor_types::WorkerRunResult;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value, stringify};
use sb_kernel::agent_core::engine::phase_write_access::PhaseCallSplit;
use sb_kernel::agent_core::routing::confidence_estimator::ConfidenceEstimator;
use sb_kernel::agent_core::routing::consensus_manager::VerifyParams;
use sb_kernel::agent_core::routing::task_classifier::TaskClassifier;
use sb_log::get_log_ring_buffer;
use sb_replay::{Outcome, assert_replay};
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

fn json(v: &Value) -> String {
    stringify(v).unwrap()
}

fn list(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(items.into_iter().collect())
}

fn obj<const N: usize>(members: [(&str, Value); N]) -> Value {
    Value::Object(
        members
            .into_iter()
            .filter(|(_, v)| !matches!(v, Value::Undefined))
            .collect::<Object>(),
    )
}

fn text(v: &Value, key: &str) -> Option<JsString> {
    v.get(key).and_then(Value::as_str).cloned()
}

fn lossy(v: &Value, key: &str) -> Option<String> {
    text(v, key).map(|t| t.to_string_lossy())
}

fn number(v: &Value, key: &str) -> Option<f64> {
    v.get(key).and_then(Value::as_number)
}

fn truthy(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn array(v: &Value, key: &str) -> Option<Vec<Value>> {
    match v.get(key) {
        Some(Value::Array(items)) => Some(items.clone()),
        _ => None,
    }
}

fn texts(v: &Value, key: &str) -> Option<Vec<JsString>> {
    array(v, key).map(|a| a.iter().filter_map(|i| i.as_str().cloned()).collect())
}

fn strings(items: &[String]) -> Value {
    list(items.iter().map(|i| i.as_str().into()))
}

/// One case: its input, and the calls it makes.
struct Stage {
    input: Value,
    ticks: Cell<u32>,
    lines: RefCell<Vec<String>>,
}

impl Stage {
    fn push(&self, line: &str) {
        let line = format!("{} {line}", self.ticks.get());
        self.lines.borrow_mut().push(line);
    }

    fn thrown(&self, who: &str) -> Result<(), AppError> {
        if lossy(&self.input, "fail").as_deref() == Some(who) {
            return Err(AppError::new(format!("{who} broke")));
        }
        Ok(())
    }
}

/// The lines the shared steps log themselves, since `mark`.
fn logs(mark: &str) -> Vec<String> {
    let all = get_log_ring_buffer();
    let from = all
        .iter()
        .rposition(|e| e.message == *mark)
        .map_or(0, |i| i + 1);
    all[from..]
        .iter()
        .map(|e| {
            format!(
                "{}|{}|{}",
                e.level.name(),
                e.message.to_string_lossy(),
                json(&Value::Object(e.meta.clone().unwrap_or_default()))
            )
        })
        .filter(|l| l.contains("Memory re-retrieval") || l.contains("Consensus"))
        .map(|l| format!("log {l}"))
        .collect()
}

fn calls(v: &Value, key: &str) -> Vec<ToolCall> {
    array(v, key)
        .unwrap_or_default()
        .iter()
        .map(|c| ToolCall {
            id: lossy(c, "id").unwrap(),
            name: lossy(c, "name").unwrap(),
            input: c.get("input").and_then(Value::as_object).cloned().unwrap(),
            provider_metadata: c
                .get("providerMetadata")
                .and_then(Value::as_object)
                .cloned(),
        })
        .collect()
}

fn results(v: &Value, key: &str) -> Vec<ToolResult> {
    array(v, key)
        .unwrap_or_default()
        .iter()
        .map(|r| ToolResult {
            tool_call_id: lossy(r, "toolCallId").unwrap(),
            content: text(r, "content").unwrap(),
            is_error: r.get("isError").and_then(Value::as_bool),
            metadata: None,
        })
        .collect()
}

struct Tracker(Rc<Stage>);

impl PlanTracking for Tracker {
    fn track_tool_call(&mut self, _: &str, _: bool, _: &Object, _: &JsString, _: Option<&Object>) {}
    fn record_error(&mut self, _: JsString) {}
}

impl Verifying for Tracker {
    fn track(&mut self, _: &str, _: &Object, _: &ToolResult) -> Result<(), AppError> {
        self.0.thrown("track")
    }
    fn ingest_worker_result(&mut self, _: &WorkerRunResult) {}
}

impl Conforming for Tracker {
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

impl Recovering for Tracker {
    fn analyze(&mut self, _: &str, _: &ToolResult) -> Result<Option<ErrorAnalysis>, AppError> {
        Ok(None)
    }
}

impl BatchJournal for Tracker {
    fn record_tool_batch(&mut self, _: &ToolBatch<'_>) {}
}

async fn execute(stage: &Rc<Stage>, session: &SessionRef) -> Result<Value, AppError> {
    let x = &stage.input;
    let split = x.get("split").map(|s| {
        // A `Map` by call id.
        let mut refusals: Vec<ToolResult> = Vec::new();
        for refusal in results(s, "refusals") {
            match refusals
                .iter_mut()
                .find(|r| r.tool_call_id == refusal.tool_call_id)
            {
                Some(kept) => *kept = refusal,
                None => refusals.push(refusal),
            }
        }
        PhaseCallSplit {
            as_made: calls(s, "asMade"),
            runnable: calls(x, "calls"),
            refusals,
        }
    });
    let (running, tracking, at) = (Rc::clone(stage), Rc::clone(stage), Rc::clone(session));
    let out = sb_rt::start(execute_and_track_tools(ExecuteAndTrackToolsParams {
        chat_id: "chat-1".to_owned(),
        response_text: text(x, "text").unwrap(),
        tool_calls: calls(x, "calls"),
        split,
        session: Rc::clone(session),
        execute_tool_calls: Box::new(move |chat_id, calls| {
            Box::pin(async move {
                let made = calls.iter().map(|c| {
                    obj([
                        ("id", c.id.as_str().into()),
                        ("name", c.name.as_str().into()),
                        ("input", Value::Object(c.input.clone())),
                        (
                            "providerMetadata",
                            c.provider_metadata
                                .clone()
                                .map_or(Value::Undefined, Value::Object),
                        ),
                    ])
                });
                running.push(&format!(
                    "execute {}",
                    json(&list([
                        chat_id.as_str().into(),
                        list(made),
                        Value::Number(at.borrow().messages.len() as f64),
                    ]))
                ));
                running.thrown("execute")?;
                Ok(results(&running.input, "results"))
            })
        }),
        track: Box::new(move |chat_id, tool_calls, tool_results| {
            let tracker = || Tracker(Rc::clone(&tracking));
            track_and_record_tool_results(ToolTrackingParams {
                chat_id,
                tool_calls,
                tool_results,
                task_planner: &mut tracker(),
                self_verification: &mut tracker(),
                strada_conformance: &mut tracker(),
                error_recovery: &mut tracker(),
                execution_journal: &mut tracker(),
                agent_phase: AgentPhase::Executing,
                provider_name: "p",
                model_id: None,
                emit_tool_result: &|_, _, _, _| {},
                worker_collector: None,
                workspace_id: None,
            })
        }),
    }))
    .await?;
    Ok(list(out.into_iter().map(|r| {
        list([
            r.tool_call_id.as_str().into(),
            Value::String(r.content),
            r.is_error.map_or(Value::Undefined, Value::Bool),
        ])
    })))
}

struct Refresher(Rc<Stage>);

fn reason_of(x: &Value) -> RefreshReason {
    match lossy(x, "reason").as_deref() {
        Some("topic_shift") => RefreshReason::TopicShift,
        _ => RefreshReason::Periodic,
    }
}

fn block(x: &Value, key: &str) -> Option<JsString> {
    let spec = x.get(key)?;
    let mut units = Vec::new();
    for _ in 0..number(spec, "times").unwrap() as usize {
        units.extend_from_slice(text(spec, "text").unwrap().units());
    }
    units.extend_from_slice(text(spec, "tail").unwrap().units());
    Some(JsString::from_units(units))
}

impl Refreshing for Refresher {
    fn should_refresh(
        &self,
        iteration: f64,
        recent_context: JsString,
        chat_id: String,
    ) -> LocalFuture<'static, Result<ShouldRefreshResult, AppError>> {
        let stage = Rc::clone(&self.0);
        Box::pin(async move {
            stage.push(&format!(
                "shouldRefresh {}",
                json(&list([
                    Value::Number(iteration),
                    Value::String(recent_context),
                    chat_id.as_str().into(),
                ]))
            ));
            stage.thrown("should")?;
            Ok(ShouldRefreshResult {
                should: truthy(&stage.input, "should"),
                reason: reason_of(&stage.input),
                cosine_distance: number(&stage.input, "distance"),
            })
        })
    }

    fn refresh(
        &self,
        query: JsString,
        chat_id: String,
        reason: RefreshReason,
        iteration: f64,
        cosine_distance: Option<f64>,
    ) -> LocalFuture<'static, Result<RefreshResult, AppError>> {
        let stage = Rc::clone(&self.0);
        Box::pin(async move {
            stage.push(&format!(
                "refresh {}",
                json(&list([
                    Value::String(query),
                    chat_id.as_str().into(),
                    reason.as_str().into(),
                    Value::Number(iteration),
                    cosine_distance.map_or(Value::Undefined, Value::Number),
                ]))
            ));
            stage.thrown("refresh")?;
            let x = &stage.input;
            Ok(RefreshResult {
                triggered: truthy(x, "triggered"),
                reason: reason_of(x),
                new_memory_context: block(x, "memory"),
                new_rag_context: block(x, "rag"),
                new_insights: texts(x, "insights"),
                new_instinct_ids: texts(x, "ids")
                    .map(|ids| ids.iter().map(JsString::to_string_lossy).collect()),
                duration_ms: 1.0,
                retrieval_number: 1.0,
            })
        })
    }
}

fn shown(t: Option<&JsString>) -> Value {
    let Some(t) = t else {
        return Value::Null;
    };
    let len = t.len() as i64;
    list([
        Value::Number(len as f64),
        Value::String(t.slice(0, Some(80))),
        Value::String(t.slice(5950, Some(6060))),
        Value::String(t.slice(-60, None)),
    ])
}

async fn refresh(stage: &Rc<Stage>) -> Value {
    let x = &stage.input;
    let mut agent_state = create_initial_state("t".into());
    agent_state.learned_insights = texts(x, "known").unwrap();
    let told = Rc::clone(stage);
    let params = RefreshMemoryParams {
        memory_refresher: (!truthy(x, "absent"))
            .then(|| Rc::new(Refresher(Rc::clone(stage))) as Rc<dyn Refreshing>),
        iteration: number(x, "iteration").unwrap(),
        query_context: text(x, "query").unwrap(),
        chat_id: "chat-1".to_owned(),
        agent_state,
        on_new_instinct_ids: truthy(x, "told").then(|| {
            Box::new(move |ids: &[String]| {
                told.push(&format!("told {}", json(&strings(ids))));
                told.thrown("told")
            }) as NewInstinctIds
        }),
    };
    let out = sb_rt::start(async { Rc::new(refresh_memory_if_needed(params).await) }).await;
    list([
        list(
            out.agent_state
                .learned_insights
                .iter()
                .cloned()
                .map(Value::String),
        ),
        shown(out.recalled.as_ref()),
        Value::Bool(out.recalled.is_some()),
    ])
}

struct Seat(&'static str);

#[async_trait::async_trait(?Send)]
impl IAIProvider for Seat {
    fn name(&self) -> String {
        format!("n-{}", self.0)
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
        unreachable!("the scripted manager asks nobody")
    }
}

fn seat(role: SupervisorRole, name: &'static str) -> SupervisorAssignment {
    SupervisorAssignment {
        role,
        provider_name: format!("p-{name}"),
        model_id: Some(format!("m-{name}")),
        provider: Rc::new(Seat(name)),
        reason: format!("r-{name}"),
        trace_source: None,
        assignment_version: None,
        catalog_version: None,
        served_by: None,
        substitution: None,
    }
}

fn role_of(assignment: &SupervisorAssignment) -> Value {
    let name = assignment.provider_name.strip_prefix("p-").unwrap();
    name.into()
}

fn task_value(task: TaskClassification) -> Value {
    obj([
        ("type", task.r#type.as_str().into()),
        ("complexity", task.complexity.as_str().into()),
        ("criticality", task.criticality.as_str().into()),
    ])
}

fn strategy_of(name: &str) -> ConsensusStrategy {
    match name {
        "skip" => ConsensusStrategy::Skip,
        "review" => ConsensusStrategy::Review,
        "re-execute" => ConsensusStrategy::ReExecute,
        other => panic!("unknown strategy {other}"),
    }
}

struct Manager(Rc<Stage>);

impl Consulting for Manager {
    fn should_consult(
        &self,
        confidence: f64,
        task: TaskClassification,
        count: f64,
    ) -> ConsensusStrategy {
        self.0.push(&format!(
            "consult {}",
            json(&list([
                Value::Number((confidence * 1e6 + 0.5).floor()),
                task_value(task),
                Value::Number(count),
            ]))
        ));
        strategy_of(&lossy(&self.0.input, "strategy").unwrap())
    }

    fn verify(self: Rc<Self>, p: VerifyParams) -> LocalFuture<'static, ConsensusResult> {
        Box::pin(async move {
            let made = p
                .original_output
                .tool_calls
                .iter()
                .flatten()
                .map(|c| {
                    obj([
                        ("name", c.name.as_str().into()),
                        ("input", Value::Object(c.input.clone())),
                    ])
                })
                .collect::<Vec<_>>();
            self.0.push(&format!(
                "verify {}",
                json(&list([
                    obj([
                        (
                            "text",
                            p.original_output
                                .text
                                .map_or(Value::Undefined, Value::String),
                        ),
                        ("toolCalls", list(made)),
                    ]),
                    p.original_provider.as_str().into(),
                    task_value(p.task),
                    p.review_provider.name().as_str().into(),
                    Value::String(p.prompt),
                ]))
            ));
            let verdict = self.0.input.get("verdict").unwrap();
            ConsensusResult {
                agreed: truthy(verdict, "agreed"),
                strategy: strategy_of(&lossy(verdict, "strategy").unwrap()),
                original_provider: "p".to_owned(),
                review_provider: None,
                reasoning: text(verdict, "reasoning"),
                usages: array(verdict, "usages").map(|all| {
                    all.iter()
                        .map(|u| ConsensusUsageEntry {
                            provider: lossy(u, "provider"),
                            model: lossy(u, "model"),
                            input_tokens: number(u, "inputTokens").unwrap(),
                            output_tokens: number(u, "outputTokens").unwrap(),
                            cache_creation_input_tokens: None,
                            cache_read_input_tokens: number(u, "cacheReadInputTokens"),
                        })
                        .collect()
                }),
                unanswered: verdict.get("unanswered").map(|u| ConsensusUnanswered {
                    error: lossy(u, "error").unwrap(),
                }),
            }
        })
    }
}

async fn consensus(stage: &Rc<Stage>) -> Value {
    let x = &stage.input;
    let mut agent_state = create_initial_state("t".into());
    agent_state.consecutive_errors = number(x, "errors").unwrap();
    let executor = seat(SupervisorRole::Executor, "executor");
    let [listed, booked, resolved, traced, outcome] = [(); 5].map(|()| Rc::clone(stage));
    let out = sb_rt::start(run_consensus_if_available(ConsensusContext {
        consensus_manager: (!truthy(x, "noManager"))
            .then(|| Rc::new(Manager(Rc::clone(stage))) as Rc<dyn Consulting>),
        consensus_mode: ConsensusMode::parse(&lossy(x, "mode").unwrap()).unwrap(),
        confidence_estimator: (!truthy(x, "noEstimator"))
            .then(|| Rc::new(ConfidenceEstimator) as Rc<dyn Estimating>),
        available_provider_count: Box::new(move || {
            listed.push("list");
            listed.thrown("list")?;
            Ok(number(&listed.input, "providers").unwrap())
        }),
        task_classifier: Rc::new(TaskClassifier),
        prompt: text(x, "prompt").unwrap(),
        response_text: text(x, "response").unwrap(),
        tool_calls: calls(x, "calls"),
        current_assignment: executor.clone(),
        current_provider_capabilities: None,
        agent_state,
        execution_strategy: SupervisorExecutionStrategy {
            task: TaskClassification {
                r#type: TaskType::CodeGeneration,
                complexity: TaskComplexity::Moderate,
                criticality: TaskCriticality::Medium,
            },
            planner: executor.clone(),
            executor: executor.clone(),
            reviewer: seat(SupervisorRole::Reviewer, "reviewer"),
            synthesizer: executor,
            uses_multiple_providers: true,
            provider_pinned: false,
        },
        identity_key: "user-1".to_owned(),
        chat_id: "chat-1".to_owned(),
        log_label: lossy(x, "label"),
        on_usage: truthy(x, "booked").then(|| {
            Rc::new(move |u: sb_contracts::tasks::types::TaskUsageEvent| {
                let some = |n: Option<f64>| n.map_or(Value::Undefined, Value::Number);
                booked.push(&format!(
                    "usage {}",
                    json(&obj([
                        ("provider", u.provider.as_str().into()),
                        (
                            "model",
                            u.model.as_deref().map_or(Value::Undefined, Value::from),
                        ),
                        ("inputTokens", Value::Number(u.input_tokens)),
                        ("outputTokens", Value::Number(u.output_tokens)),
                        (
                            "cacheCreationInputTokens",
                            some(u.cache_creation_input_tokens)
                        ),
                        ("cacheReadInputTokens", some(u.cache_read_input_tokens)),
                    ]))
                ));
            }) as Rc<dyn Fn(_)>
        }),
        resolve_consensus_review_assignment: Box::new(move |reviewer, current, key| {
            resolved.push(&format!(
                "resolve {}",
                json(&list([role_of(reviewer), role_of(current), key.into()]))
            ));
            resolved.thrown("resolve")?;
            Ok((!truthy(&resolved.input, "unseated")).then(|| reviewer.clone()))
        }),
        record_execution_trace: Rc::new(move |p| {
            traced.push(&format!(
                "trace {}",
                json(&list([
                    role_of(p.assignment),
                    p.phase.as_str().into(),
                    task_value(p.task),
                    p.reason.into(),
                ]))
            ));
        }),
        record_phase_outcome: Rc::new(move |p| {
            outcome.push(&format!(
                "outcome {}",
                json(&list([
                    role_of(p.assignment),
                    p.phase.as_str().into(),
                    p.status.as_str().into(),
                    Value::String(p.reason),
                ]))
            ));
        }),
    }))
    .await;
    out.map_or(Value::Undefined, |v| {
        list([
            Value::Bool(v.agreed),
            v.reasoning.map_or(Value::Null, Value::String),
        ])
    })
}

async fn play(op: String, input: Value, mark: String) -> Value {
    let stage = Rc::new(Stage {
        input,
        ticks: Cell::new(0),
        lines: RefCell::default(),
    });
    let _ = sb_log::get_logger_safe().debug(mark.as_str(), None);
    sb_rt::yield_now().await;
    let running = Rc::new(Cell::new(true));
    let (spinning, ticked) = (Rc::clone(&running), Rc::clone(&stage));
    let spinner = sb_rt::start(async move {
        loop {
            sb_rt::yield_now().await;
            if !spinning.get() || ticked.ticks.get() >= 400 {
                break;
            }
            ticked.ticks.set(ticked.ticks.get() + 1);
        }
    });
    let session: SessionRef = Rc::new(RefCell::new(Session::default()));
    let (acting, kept, step) = (Rc::clone(&stage), Rc::clone(&session), op.clone());
    let result = sb_rt::start(async move {
        match step.as_str() {
            "execute" => execute(&acting, &kept).await,
            "refresh" => Ok(refresh(&acting).await),
            "consensus" => Ok(consensus(&acting).await),
            other => panic!("unknown op {other}"),
        }
    })
    .await;
    match result {
        Ok(Value::Undefined) => stage.push("result undefined"),
        Ok(v) => stage.push(&format!("result {}", json(&v))),
        Err(e) => stage.push(&format!("threw {}", e.message)),
    }
    running.set(false);
    spinner.await;
    let mut lines = stage.lines.take();
    if op == "execute" {
        let messages = session
            .borrow()
            .messages
            .iter()
            .map(|m| Value::Object((**m).clone()))
            .collect::<Vec<_>>();
        lines.push(format!("session {}", json(&list(messages))));
    }
    lines.extend(logs(&mark));
    // Read back as the recording was: a lone surrogate is written as its escape.
    list(lines.iter().map(|l| l.as_str().into()))
}

#[test]
fn loop_steps_replay() {
    let dir = tempfile::tempdir().unwrap();
    sb_log::create_logger("debug", &dir.path().join("loops.log").to_string_lossy()).unwrap();
    let mut paths = vec![
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/sb-turn/W7-TURN2/loops.json"),
    ];
    if let Some(dir) = std::env::var_os("SB_HELD_OUT_TURN2") {
        paths.push(PathBuf::from(dir).join("loops.json"));
    }
    let marks = Cell::new(0);
    for path in paths {
        let report = assert_replay(&path, |case| {
            marks.set(marks.get() + 1);
            let mark = format!("trace mark {}", marks.get());
            Outcome::Ok(sb_rt::run(play(case.op.clone(), case.input.clone(), mark)).unwrap())
        });
        println!("{}: {report}", path.display());
    }
}
