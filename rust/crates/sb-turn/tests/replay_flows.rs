//! Replays `flows.ts`: tool result tracking, consensus verification and the loop transitions,
//! with collaborators that record every call.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::*;
use sb_contracts::agent_core::routing::routing_types::*;
use sb_contracts::agents::agent_state::{AgentPhase, AgentState, create_initial_state};
use sb_contracts::agents::providers::provider_core_interface::{ToolCall, ToolResult};
use sb_contracts::agents::supervisor::supervisor_types::WorkerRunResult;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value, stringify};
use sb_kernel::agent_core::routing::consensus_manager::VerifyParams;
use sb_replay::{Case, Outcome, to_number};
use sb_turn::agents::orchestrator_consensus::*;
use sb_turn::agents::orchestrator_loop_utils::*;
use sb_turn::agents::orchestrator_supervisor_routing::{SupervisorAssignment, SupervisorRole};
use sb_turn::agents::orchestrator_tool_execution::*;
use sb_verify::agents::autonomy::error_recovery::{ErrorAnalysis, ErrorRecoveryEngine};
use sb_verify::agents::autonomy::execution_journal::{ExecutionJournal, ToolBatch};

fn json(v: &Value) -> String {
    stringify(v).unwrap()
}

fn quoted(t: &JsString) -> String {
    json(&Value::String(t.clone()))
}

fn null_or(v: Option<Value>) -> Value {
    v.unwrap_or(Value::Null)
}

fn js_or_null(v: Option<&JsString>) -> Value {
    null_or(v.cloned().map(Value::String))
}

fn number_or_null(v: Option<f64>) -> Value {
    null_or(v.map(Value::Number))
}

fn str_or_null(v: Option<&str>) -> Value {
    null_or(v.map(s))
}

fn array(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(items.into_iter().collect())
}

/// The trace, with the log lines written before each entry in front of it.
struct Trace {
    lines: RefCell<Vec<String>>,
    logs: Logs,
}

impl Trace {
    fn new() -> Rc<Self> {
        Rc::new(Trace {
            lines: RefCell::default(),
            logs: Logs::new(),
        })
    }

    fn push(&self, line: String) {
        for log in self.logs.take() {
            self.lines.borrow_mut().push(format!("log {log}"));
        }
        self.lines.borrow_mut().push(line);
    }

    fn value(&self) -> Value {
        array(self.lines.borrow().iter().map(|l| s(l.as_str())))
    }
}

// ─── tool result tracking ────────────────────────────────────────────────────

struct Fake {
    trace: Rc<Trace>,
    fail: Option<(String, usize)>,
    counted: RefCell<std::collections::HashMap<&'static str, usize>>,
    engine: ErrorRecoveryEngine,
}

impl Fake {
    fn new(trace: Rc<Trace>, spec: &Value) -> Self {
        Fake {
            trace,
            fail: spec
                .get("fail")
                .map(|f| (string(f, "who"), to_number(f.get("at").unwrap()) as usize)),
            counted: RefCell::default(),
            engine: ErrorRecoveryEngine::new(),
        }
    }

    fn maybe_fail(&self, who: &'static str) -> Result<(), AppError> {
        let mut counted = self.counted.borrow_mut();
        let at = *counted.entry(who).and_modify(|n| *n += 1).or_insert(0);
        match &self.fail {
            Some((failing, n)) if failing == who && *n == at => {
                Err(AppError::new(format!("{who} broke")))
            }
            _ => Ok(()),
        }
    }
}

fn object_json(o: &Object) -> String {
    json(&Value::Object(o.clone()))
}

fn metadata_json(m: Option<&Object>) -> String {
    m.map_or_else(|| "undefined".to_owned(), object_json)
}

fn worker_seen(w: &WorkerRunResult) -> String {
    json(&array([
        s(w.status.as_str()),
        Value::String(w.final_summary.clone()),
        Value::String(w.visible_response.clone()),
        str_or_null(w.model.as_deref()),
        strings(&w.touched_files),
        array(w.verification_results.iter().map(|v| s(v.status.as_str()))),
        array(w.review_findings.iter().map(|f| s(f.severity.as_str()))),
    ]))
}

struct Planner(Rc<Trace>);

impl PlanTracking for Planner {
    fn track_tool_call(
        &mut self,
        name: &str,
        is_error: bool,
        input: &Object,
        output: &JsString,
        metadata: Option<&Object>,
    ) {
        self.0.push(format!(
            "plan {name} {is_error} {} {} {}",
            object_json(input),
            quoted(output),
            metadata_json(metadata)
        ));
    }

    fn record_error(&mut self, summary: JsString) {
        self.0.push(format!("planError {}", quoted(&summary)));
    }
}

struct Verifier(Rc<Fake>);

impl Verifying for Verifier {
    fn track(&mut self, name: &str, input: &Object, result: &ToolResult) -> Result<(), AppError> {
        self.0.trace.push(format!(
            "verify {name} {} {} {}",
            object_json(input),
            quoted(&result.content),
            result
                .is_error
                .map_or_else(|| "null".to_owned(), |b| b.to_string())
        ));
        self.0.maybe_fail("verify")
    }

    fn ingest_worker_result(&mut self, result: &WorkerRunResult) {
        self.0.trace.push(format!("ingest {}", worker_seen(result)));
    }
}

struct Conformance(Rc<Fake>);

impl Conforming for Conformance {
    fn track_tool_call(
        &mut self,
        name: &str,
        input: &Object,
        is_error: bool,
        content: &JsString,
        metadata: Option<&Object>,
    ) -> Result<(), AppError> {
        self.0.trace.push(format!(
            "conform {name} {} {is_error} {} {}",
            object_json(input),
            quoted(content),
            metadata_json(metadata)
        ));
        self.0.maybe_fail("conform")
    }
}

struct Recovery(Rc<Fake>);

impl Recovering for Recovery {
    fn analyze(
        &mut self,
        name: &str,
        result: &ToolResult,
    ) -> Result<Option<ErrorAnalysis>, AppError> {
        self.0
            .trace
            .push(format!("analyze {name} {}", quoted(&result.content)));
        self.0.maybe_fail("recover")?;
        self.0.engine.analyze(name, result)
    }
}

struct Journal(Rc<Trace>);

impl BatchJournal for Journal {
    fn record_tool_batch(&mut self, batch: &ToolBatch<'_>) {
        self.0.push(format!(
            "journal {} {} {} {} {}",
            batch.phase.as_str(),
            json(&array(batch.tool_calls.iter().map(|c| s(c.name.as_str())))),
            json(&array(
                batch
                    .tool_results
                    .iter()
                    .map(|r| Value::String(r.content.clone()))
            )),
            batch.provider_name.unwrap_or("undefined"),
            batch.model_id.unwrap_or("-"),
        ));
    }
}

fn phase(name: &str) -> AgentPhase {
    AgentPhase::parse(name).unwrap()
}

fn track(v: &Value) -> Value {
    let trace = Trace::new();
    let fake = Rc::new(Fake::new(Rc::clone(&trace), v));
    let calls: Vec<ToolCall> = list(v, "calls").iter().map(tool_call).collect();
    let mut results: Vec<ToolResult> = list(v, "results").iter().map(tool_result).collect();
    let mut collector = (flag(v, "collector") == Some(true)).then(WorkerCollector::default);
    let emitted = Rc::clone(&trace);
    let emit =
        move |chat: &str,
              call: &ToolCall,
              result: &ToolResult,
              signature: Option<&sb_contracts::learning::error_signature::ErrorSignature>| {
            let signature = signature.map_or_else(
                || "-".to_owned(),
                |g| {
                    json(&array([
                        s(g.category.as_str()),
                        str_or_null(g.code.as_deref()),
                        str_or_null(g.file.as_deref()),
                        number_or_null(g.line),
                    ]))
                },
            );
            emitted.push(format!(
                "emit {chat} {} {} {signature}",
                call.name,
                quoted(&result.content)
            ));
            Ok(())
        };
    let workspace = text(v, "workspaceId");
    let model = text(v, "modelId");
    let provider = string(v, "provider");
    let done = track_and_record_tool_results(ToolTrackingParams {
        chat_id: "chat-1",
        tool_calls: &calls,
        tool_results: &mut results,
        task_planner: &mut Planner(Rc::clone(&trace)),
        self_verification: &mut Verifier(Rc::clone(&fake)),
        strada_conformance: &mut Conformance(Rc::clone(&fake)),
        error_recovery: &mut Recovery(Rc::clone(&fake)),
        execution_journal: &mut Journal(Rc::clone(&trace)),
        agent_phase: phase(&string(v, "phase")),
        provider_name: &provider,
        model_id: model.as_deref(),
        emit_tool_result: &emit,
        worker_collector: collector.as_mut(),
        workspace_id: workspace.as_deref(),
    });
    trace.push("end".to_owned());
    let collected = collector.map(|c| {
        of(vec![
            (
                "children",
                Some(array(
                    c.child_worker_results
                        .iter()
                        .map(|w| s(worker_seen(w).as_str())),
                )),
            ),
            (
                "trace",
                Some(array(c.tool_trace.iter().map(|t| {
                    array([
                        s(t.tool_name.as_str()),
                        Value::Bool(t.success),
                        Value::String(t.summary.clone()),
                        str_or_null(t.workspace_id.as_deref()),
                        js_or_null(t.args.as_ref()),
                    ])
                }))),
            ),
        ])
    });
    of(vec![
        ("trace", Some(trace.value())),
        (
            "thrown",
            Some(null_or(
                done.err()
                    .map(|e| s(format!("{}: {}", e.name, e.message).as_str())),
            )),
        ),
        (
            "results",
            Some(array(
                results.iter().map(|r| Value::String(r.content.clone())),
            )),
        ),
        ("collector", Some(null_or(collected))),
    ])
}

// ─── consensus ───────────────────────────────────────────────────────────────

struct Manager {
    trace: Rc<Trace>,
    spec: Value,
}

impl Consulting for Manager {
    fn should_consult(
        &self,
        confidence: f64,
        task: TaskClassification,
        count: f64,
    ) -> ConsensusStrategy {
        self.trace.push(format!(
            "shouldConsult {confidence} {} {count}",
            task.r#type.as_str()
        ));
        ConsensusStrategy::parse(&string(&self.spec, "strategy")).unwrap()
    }

    fn verify(self: Rc<Self>, p: VerifyParams) -> LocalFuture<'static, ConsensusResult> {
        let output = of(vec![(
            "text",
            p.original_output.text.clone().map(Value::String),
        )]);
        self.trace.push(format!(
            "verify {} {} {} {} {}",
            p.original_provider,
            p.confidence,
            p.review_provider.name(),
            quoted(&p.prompt),
            json(&output)
        ));
        let r = self.spec.get("result").unwrap();
        let result = ConsensusResult {
            agreed: flag(r, "agreed").unwrap(),
            strategy: ConsensusStrategy::parse(&string(r, "strategy")).unwrap(),
            original_provider: p.original_provider,
            review_provider: None,
            reasoning: js(r, "reasoning"),
            usages: r.get("usages").map(|_| {
                list(r, "usages")
                    .iter()
                    .map(|u| ConsensusUsageEntry {
                        provider: text(u, "provider"),
                        model: text(u, "model"),
                        input_tokens: num(u, "inputTokens").unwrap(),
                        output_tokens: num(u, "outputTokens").unwrap(),
                        cache_creation_input_tokens: num(u, "cacheCreationInputTokens"),
                        cache_read_input_tokens: num(u, "cacheReadInputTokens"),
                    })
                    .collect()
            }),
            unanswered: r.get("unanswered").map(|u| ConsensusUnanswered {
                error: string(u, "error"),
            }),
        };
        Box::pin(async move { result })
    }
}

fn consensus(v: &Value) -> Value {
    let trace = Trace::new();
    let assignment = v.get("assignment").map(|a| SupervisorAssignment {
        role: SupervisorRole::Reviewer,
        provider_name: string(a, "providerName"),
        model_id: text(a, "modelId"),
        provider: named(&string(a, "name")),
        reason: string(a, "reason"),
        trace_source: None,
        assignment_version: None,
        catalog_version: None,
        served_by: None,
        substitution: None,
    });
    let (usage, traced, outcomes) = (Rc::clone(&trace), Rc::clone(&trace), Rc::clone(&trace));
    let params = ConsensusVerificationParams {
        consensus_manager: Rc::new(Manager {
            trace: Rc::clone(&trace),
            spec: v.clone(),
        }),
        available_provider_count: num(v, "count").unwrap(),
        task_class: TaskClassification {
            r#type: TaskType::CodeGeneration,
            complexity: TaskComplexity::Moderate,
            criticality: TaskCriticality::High,
        },
        confidence: num(v, "confidence").unwrap(),
        original_output: OriginalOutput {
            text: Some("answer".into()),
            tool_calls: None,
        },
        original_provider_name: "orig".to_owned(),
        prompt: "the prompt".into(),
        review_assignment: assignment,
        chat_id: text(v, "chatId"),
        identity_key: "id-1".to_owned(),
        log_label: text(v, "logLabel"),
        on_usage: (flag(v, "onUsage") == Some(true)).then(|| {
            Rc::new(move |u: sb_contracts::tasks::types::TaskUsageEvent| {
                usage.push(format!(
                    "usage {}",
                    json(&array([
                        s(u.provider.as_str()),
                        str_or_null(u.model.as_deref()),
                        Value::Number(u.input_tokens),
                        Value::Number(u.output_tokens),
                        number_or_null(u.cache_creation_input_tokens),
                        number_or_null(u.cache_read_input_tokens),
                    ]))
                ));
                Ok(())
            }) as Rc<dyn Fn(_) -> _>
        }),
        record_execution_trace: Rc::new(move |p: ConsensusTraceCall<'_>| {
            traced.push(format!(
                "trace {} {} {} {} {} {}",
                p.chat_id.unwrap_or("-"),
                p.identity_key,
                p.assignment.provider_name,
                p.phase.as_str(),
                p.source.as_str(),
                json(&s(p.reason))
            ));
        }),
        record_phase_outcome: Rc::new(move |p: ConsensusOutcomeCall<'_>| {
            outcomes.push(format!(
                "outcome {} {} {} {} {} {} {}",
                p.chat_id.unwrap_or("-"),
                p.identity_key,
                p.assignment.provider_name,
                p.phase.as_str(),
                p.source.as_str(),
                p.status.as_str(),
                quoted(&p.reason)
            ));
        }),
    };
    let verdict = sb_rt::run(run_consensus_verification(params))
        .unwrap()
        .unwrap();
    trace.push("end".to_owned());
    let verdict = verdict.map(|v| {
        of(vec![
            ("agreed", Some(Value::Bool(v.agreed))),
            ("reasoning", Some(js_or_null(v.reasoning.as_ref()))),
        ])
    });
    of(vec![
        ("trace", Some(trace.value())),
        ("verdict", Some(null_or(verdict))),
    ])
}

// ─── loop transitions ────────────────────────────────────────────────────────

fn state_out(state: &AgentState) -> Value {
    of(vec![
        ("phase", Some(s(state.phase.as_str()))),
        ("iteration", Some(Value::Number(state.iteration))),
        ("plan", Some(js_or_null(state.plan.as_ref()))),
        (
            "stepResults",
            Some(array(state.step_results.iter().map(|r| {
                array([
                    s(r.tool_name.as_str()),
                    Value::Bool(r.success),
                    Value::String(r.summary.clone()),
                    str_or_null(r.error_category.as_ref().map(|c| c.as_str())),
                    str_or_null(r.input_signature.as_deref()),
                    js_or_null(r.target_path.as_ref()),
                    js_or_null(r.command.as_ref()),
                ])
            }))),
        ),
        (
            "consequentialStepCount",
            Some(number_or_null(state.consequential_step_count)),
        ),
        (
            "failedApproaches",
            Some(array(
                state.failed_approaches.iter().cloned().map(Value::String),
            )),
        ),
        (
            "reflectionCount",
            Some(Value::Number(state.reflection_count)),
        ),
        (
            "lastReflection",
            Some(js_or_null(state.last_reflection.as_ref())),
        ),
        (
            "consecutiveErrors",
            Some(Value::Number(state.consecutive_errors)),
        ),
        (
            "reflectionOverrideCount",
            Some(Value::Number(state.reflection_override_count)),
        ),
    ])
}

async fn loop_steps(v: Value) -> Value {
    // The original's clock stands still while it records: the journal orders by time.
    sb_rt::use_virtual_time();
    let v = &v;
    let task = js(v, "task").unwrap();
    let mut state = create_initial_state(task.clone());
    state.phase = phase(&string(v, "first"));
    let mut journal = ExecutionJournal::new(&task);
    let logs = Logs::new();
    let mut rows = Vec::new();
    for step in list(v, "steps") {
        let reply = js(step, "text");
        let auto = flag(step, "auto").unwrap_or(true);
        let mut row: Vec<(&str, Option<Value>)> = Vec::new();
        let done: Result<(), String> = match string(step, "op").as_str() {
            "record" => {
                let calls: Vec<ToolCall> = list(step, "calls").iter().map(tool_call).collect();
                let results: Vec<ToolResult> =
                    list(step, "results").iter().map(tool_result).collect();
                record_step_results_and_check_reflection(
                    &state,
                    &calls,
                    &results,
                    num(step, "interval").unwrap(),
                )
                .map(|r| {
                    state = r.agent_state;
                    row.push(("shouldReflect", Some(Value::Bool(r.should_reflect))));
                })
                .map_err(|e| e.to_string())
            }
            "plan" => handle_plan_phase_transition(&state, &mut journal, reply.as_ref(), auto)
                .map(|next| state = next)
                .map_err(|e| e.to_string()),
            "replan" => handle_replan_decision(&state, &mut journal, reply.as_ref(), auto)
                .map(|next| state = next)
                .map_err(|e| e.to_string()),
            "preamble" => process_reflection_preamble(
                &state,
                &mut journal,
                reply.as_ref(),
                text(step, "label").as_deref(),
            )
            .await
            .map(|r| {
                row.push(("decision", Some(s(r.decision.as_str()))));
                row.push(("wasOverride", Some(Value::Bool(r.was_override))));
            })
            .map_err(|e| e.to_string()),
            "continuation" => apply_reflection_continuation(
                &state,
                reply.as_ref(),
                flag(step, "skip") == Some(true),
            )
            .map(|next| state = next)
            .map_err(|e| e.to_string()),
            "verifierReplan" => {
                let reason = js(step, "reason").unwrap();
                let mut before = None;
                let mut note = |a: &AgentState| before = Some(s(a.phase.as_str()));
                let done = handle_verifier_replan(
                    &state,
                    &mut journal,
                    reply.as_ref(),
                    &reason,
                    Some(&mut note),
                );
                if let Some(before) = before {
                    row.push(("before", Some(before)));
                }
                done.map(|next| state = next).map_err(|e| e.to_string())
            }
            "prompt" => {
                build_phase_prompt_section(&state, &journal, flag(step, "goals") == Some(true))
                    .map(|p| row.push(("prompt", Some(Value::String(p)))))
                    .map_err(|e| e.message)
            }
            "blocks" => {
                let results: Vec<ToolResult> =
                    list(step, "results").iter().map(tool_result).collect();
                let blocks = build_tool_result_content_blocks(
                    js(step, "context").as_ref(),
                    &state,
                    &results,
                    js(step, "health").as_ref(),
                    &texts(step, "notes"),
                );
                row.push(("blocks", Some(array(blocks.into_iter().map(block)))));
                Ok(())
            }
            other => panic!("unknown step {other}"),
        };
        if let Err(message) = done {
            row.push(("thrown", Some(s(message.as_str()))));
        }
        row.push(("state", Some(state_out(&state))));
        row.push((
            "journal",
            Some(Value::String(journal.build_prompt_section(&state.phase))),
        ));
        row.push((
            "logs",
            Some(array(logs.take().iter().map(|l| s(l.as_str())))),
        ));
        rows.push(of(row));
    }
    Value::Array(rows)
}

fn block(
    content: sb_contracts::agents::providers::provider_core_interface::MessageContent,
) -> Value {
    use sb_contracts::agents::providers::provider_core_interface::MessageContent;
    match content {
        MessageContent::Text { text } => array([s("text"), Value::String(text)]),
        MessageContent::ToolResult {
            tool_use_id,
            content,
            is_error,
        } => array([
            s("tool_result"),
            tool_use_id.clone(),
            Value::String(content),
            null_or(is_error.map(Value::Bool)),
        ]),
        other => panic!("unexpected block {other:?}"),
    }
}

fn run(case: &Case) -> Value {
    let v = decode(&case.input);
    match case.op.as_str() {
        "track" => track(&v),
        "consensus" => consensus(&v),
        "loop" => sb_rt::run(loop_steps(v.clone())).unwrap(),
        other => panic!("unknown op {other}"),
    }
}

#[test]
fn the_recorded_flows_replay_equal() {
    let logs = sb_replay::TempDir::new().unwrap();
    sb_log::create_logger("debug", &format!("{}/flows.log", logs.path())).unwrap();
    replay_named("flows", |case| Outcome::Ok(run(case)));
}
