//! The parts of delegation recorded one by one from the original (`record-parts.ts`): tier
//! derivation, the tier router, the timeout learned from history, the budget tracker, the
//! delegation log, and the swarm and delegation tools over a scripted manager.
#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use sb_contracts::agent_core::control::run_clock::RunClockView;
use sb_contracts::agents::multi::delegation::delegation_types::{
    DelegationCommit, DelegationRequest, DelegationResult, DelegationResultMetadata,
    DelegationTypeConfig, ModelTier,
};
use sb_contracts::agents::supervisor::supervisor_types::{WorkerRunResult, WorkerRunStatus};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::traits::ParentRun;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_kernel::agent_core::control::budget::create_budget;
use sb_orchestrate::agents::multi::agent_budget_tracker::{
    AgentBudgetTracker, AgentBudgetUsage, CostOptions,
};
use sb_orchestrate::agents::multi::delegation::delegation_budget::{
    DelegationOutcomeLike, resolve_delegation_budget,
};
use sb_orchestrate::agents::multi::delegation::delegation_log::{
    DelegationCompletion, DelegationLog, DelegationLogEntry, DelegationStart,
};
use sb_orchestrate::agents::multi::delegation::delegation_tool::{
    DelegationParent, DelegationTool, Delegator,
};
use sb_orchestrate::agents::multi::delegation::swarm_tool::SwarmTool;
use sb_orchestrate::agents::multi::delegation::tier_resolution::{
    ResolveTierMapParams, family_key, resolve_tier_map,
};
use sb_orchestrate::agents::multi::delegation::tier_router::TierRouter;
use sb_providers::agents::providers::model_intelligence::ModelInfo;
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_replay::{Outcome, assert_replay, number, object};
use sb_rt::{AbortController, AbortReason, date_now, pass_virtual_time};

type Step = Result<Value, AppError>;

/// The clock of the recordings.
const T0: f64 = 1_790_000_000_000.0;
const TIMES: [&str; 4] = ["timestamp", "updated_at", "startedAt", "completedAt"];

/// A recorded input: what JSON could not hold is itself again, and `undefined` is absent.
fn plain(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(plain).collect()),
        Value::Object(o) => match o.get("$js").and_then(Value::as_str) {
            Some(s) if *s == "undefined" => Value::Undefined,
            Some(_) => Value::Number(sb_replay::to_number(value)),
            None => Value::Object(
                o.iter()
                    .map(|(k, v)| (k.clone(), plain(v)))
                    .filter(|(_, v)| *v != Value::Undefined)
                    .collect(),
            ),
        },
        other => other.clone(),
    }
}

/// An answer as the recorder writes one: odd numbers are marked, times count from `base`.
fn shown(value: &Value, base: f64) -> Value {
    match value {
        Value::Number(n) => number(*n),
        Value::Array(items) => Value::Array(items.iter().map(|v| shown(v, base)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(key, v)| {
                    let v = match v {
                        Value::Number(n) if TIMES.iter().any(|t| key == *t) && *n >= base => {
                            Value::Number(n - base)
                        }
                        other => shown(other, base),
                    };
                    (key.clone(), v)
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

fn text(v: &Value) -> String {
    v.as_str().unwrap().to_string_lossy()
}

fn field(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(|t| t.to_string_lossy())
}

fn num(v: &Value, key: &str) -> Option<f64> {
    v.get(key).and_then(Value::as_number)
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(Value::as_array).map_or(&[], |a| a)
}

fn flag(v: &Value, key: &str) -> bool {
    v.get(key) == Some(&Value::Bool(true))
}

fn tier(name: &str) -> ModelTier {
    ModelTier::parse(name).unwrap()
}

fn tier_map(v: &Value) -> Vec<(ModelTier, String)> {
    v.as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (tier(&k.to_string_lossy()), text(v)))
        .collect()
}

fn map_value(tiers: &[(ModelTier, String)]) -> Value {
    Value::Object(
        tiers
            .iter()
            .map(|(t, spec)| (JsString::from(t.as_str()), Value::from(spec.as_str())))
            .collect(),
    )
}

fn or_null<T: Into<Value>>(value: Option<T>) -> Value {
    value.map_or(Value::Null, Into::into)
}

fn step(answer: Step) -> Value {
    answer.unwrap_or_else(|e| {
        object([(
            "threw",
            Value::Array(vec![e.name.as_str().into(), e.message.as_str().into()]),
        )])
    })
}

fn put(o: &mut Object, key: &str, value: Option<Value>) {
    if let Some(value) = value {
        o.insert(key, value);
    }
}

fn rows(db: &sb_sqlite::Db, handle: &sb_sqlite::Handle, sql: &'static str) -> Value {
    let rows = db
        .with(handle, move |c| sb_sqlite::all(c, sql, &[]))
        .unwrap();
    Value::Array(rows.into_iter().map(Value::Object).collect())
}

// ─── tier derivation ─────────────────────────────────────────────────────────

fn tiers(input: &Value) -> Value {
    let configured = tier_map(input.get("configured").unwrap());
    let catalog: Vec<ModelInfo> = list(input, "catalog")
        .iter()
        .map(|m| ModelInfo {
            id: field(m, "id").unwrap(),
            provider: field(m, "provider").unwrap(),
            context_window: num(m, "contextWindow").unwrap(),
            max_output_tokens: num(m, "maxOutputTokens").unwrap(),
            input_price_per_million: num(m, "inputPricePerMillion"),
            output_price_per_million: num(m, "outputPricePerMillion"),
            supports_vision: flag(m, "supportsVision"),
            supports_thinking: flag(m, "supportsThinking"),
            supports_tool_calling: flag(m, "supportsToolCalling"),
            supports_streaming: true,
            last_updated: 0.0,
        })
        .collect();
    let words = |key: &str| list(input, key).iter().map(text).collect::<Vec<_>>();
    let score = |_: &str, id: &str| num(input.get("scores").unwrap(), id);
    let result = resolve_tier_map(&ResolveTierMapParams {
        configured: &configured,
        catalog: &catalog,
        available_providers: &words("availableProviders"),
        chain: &words("chain"),
        behavioral_score: Some(&score),
    });
    let derivations = result
        .derivations
        .iter()
        .map(|d| {
            let mut o = Object::new();
            o.insert("tier", d.tier.as_str());
            put(&mut o, "spec", d.spec.as_deref().map(Value::from));
            o.insert("source", d.source.as_str());
            o.insert("reason", d.reason.as_str());
            Value::Object(o)
        })
        .collect();
    object([
        ("tiers", map_value(&result.tiers)),
        ("derivations", Value::Array(derivations)),
    ])
}

// ─── tier router ─────────────────────────────────────────────────────────────

fn router(input: &Value) -> Value {
    let db = sb_sqlite::Db::spawn().unwrap();
    let handle = db.open(":memory:").unwrap();
    let given: Vec<Vec<Value>> = list(input, "rows")
        .iter()
        .map(|row| row.as_array().unwrap().to_vec())
        .collect();
    db.with(&handle, move |c| {
        sb_sqlite::exec(c, "CREATE TABLE daemon_state (key TEXT PRIMARY KEY, value TEXT NOT NULL, updated_at INTEGER NOT NULL)")?;
        for row in &given {
            sb_sqlite::run(c, "INSERT OR REPLACE INTO daemon_state VALUES (?, ?, 1)", row)?;
        }
        Ok::<_, sb_sqlite::DbError>(())
    })
    .unwrap();
    let router = TierRouter::new(
        &tier_map(input.get("map").unwrap()),
        Some((db.clone(), handle.clone())),
    )
    .unwrap();
    let name = |t: Option<ModelTier>| or_null(t.map(ModelTier::as_str));
    let answers = list(input, "ops")
        .iter()
        .map(|op| {
            let op = op.as_array().unwrap();
            let word = |i: usize| text(&op[i]);
            step(match word(0).as_str() {
                "set" => {
                    pass_virtual_time(5);
                    router
                        .set_override(&word(1), tier(&word(2)))
                        .map(|()| Value::Null)
                }
                "get" => Ok(name(router.get_override(&word(1)))),
                "effective" => Ok(name(Some(
                    router.get_type_effective_tier(&word(1), tier(&word(2))),
                ))),
                "escalate" => Ok(name(router.get_escalation_tier(tier(&word(1))))),
                "derive" => {
                    router.apply_derived_tiers(&tier_map(&op[1]));
                    Ok(Value::Null)
                }
                "spec" => Ok(or_null(
                    router
                        .resolve_provider_spec(tier(&word(1)))
                        .map(Value::from),
                )),
                "config" => router.resolve_provider_config(tier(&word(1))).map(|c| {
                    object([
                        ("name", c.name.as_str().into()),
                        ("model", c.model.as_str().into()),
                    ])
                }),
                other => panic!("op {other}"),
            })
        })
        .collect();
    object([
        ("answers", Value::Array(answers)),
        (
            "rows",
            rows(
                &db,
                &handle,
                "SELECT key, value, updated_at FROM daemon_state ORDER BY key",
            ),
        ),
    ])
}

// ─── the timeout learned from history ────────────────────────────────────────

fn learned(input: &Value) -> Value {
    let recent: Vec<DelegationOutcomeLike> = list(input, "recent")
        .iter()
        .map(|r| DelegationOutcomeLike {
            status: field(r, "status").unwrap(),
            duration_ms: num(r, "durationMs"),
            started_at: num(r, "startedAt"),
        })
        .collect();
    let budget = resolve_delegation_budget(
        &field(input, "type").unwrap(),
        num(input, "timeoutMs").unwrap(),
        &recent,
        num(input, "now"),
    );
    let mut o = Object::new();
    o.insert("timeoutMs", budget.timeout_ms);
    o.insert("consecutiveTimeouts", budget.consecutive_timeouts as f64);
    put(&mut o, "refusal", budget.refusal.map(Value::from));
    Value::Object(o)
}

// ─── the budget tracker ──────────────────────────────────────────────────────

fn usage(u: &AgentBudgetUsage) -> Value {
    let mut o = Object::new();
    o.insert("usedUsd", u.used_usd);
    put(&mut o, "limitUsd", u.limit_usd.map(Value::Number));
    o.insert("pct", u.pct);
    Value::Object(o)
}

fn tracker(input: &Value, scratch: &str) -> Value {
    let db = sb_sqlite::Db::spawn().unwrap();
    let storage = Rc::new(
        DaemonStorage::new(db.clone(), format!("{scratch}/daemon.db"))
            .with_strada_home(format!("{scratch}/home")),
    );
    storage.initialize().unwrap();
    let tracker = AgentBudgetTracker::new(storage.clone());
    tracker.initialize().unwrap();
    let ids: RefCell<Vec<String>> = RefCell::default();
    let id = |v: &Value| {
        ids.borrow()
            .get(v.as_number().unwrap() as usize)
            .cloned()
            .unwrap_or_else(|| "none".to_owned())
    };
    let answers = list(input, "ops")
        .iter()
        .map(|op| {
            let op = op.as_array().unwrap();
            let word = |i: usize| text(&op[i]);
            let n = |i: usize| op[i].as_number().unwrap();
            let cap = |i: usize| op.get(i).and_then(Value::as_number);
            step(match word(0).as_str() {
                "record" => {
                    let reservation = (n(4) >= 0.0).then(|| id(&op[4]));
                    let given = op[3] != Value::Undefined;
                    let opts = (given || reservation.is_some()).then(|| CostOptions {
                        model: field(&op[3], "model"),
                        tokens_in: num(&op[3], "tokensIn"),
                        tokens_out: num(&op[3], "tokensOut"),
                        trigger_name: field(&op[3], "triggerName"),
                        reservation_id: reservation,
                    });
                    tracker
                        .record_cost(&word(1), n(2), opts.as_ref())
                        .map(|()| Value::Null)
                }
                "reserve" => {
                    ids.borrow_mut().push(tracker.reserve(&word(1), n(2)));
                    Ok(Value::Null)
                }
                "release" => {
                    tracker.release(&id(&op[1]));
                    Ok(Value::Null)
                }
                "settle" => tracker
                    .settle(
                        &id(&op[1]),
                        &word(2),
                        n(3),
                        Some(&CostOptions {
                            model: Some("s".to_owned()),
                            tokens_in: Some(0.0),
                            tokens_out: Some(0.0),
                            ..CostOptions::default()
                        }),
                    )
                    .map(|()| Value::Null),
                "reserved" => Ok(tracker.get_agent_reserved_usd(&word(1)).into()),
                "commitment" => tracker.get_agent_commitment(&word(1), cap(2)).map(|c| {
                    let mut o = Object::new();
                    o.insert("usedUsd", c.used_usd);
                    o.insert("reservedUsd", c.reserved_usd);
                    o.insert("committedUsd", c.committed_usd);
                    put(&mut o, "limitUsd", c.limit_usd.map(Value::Number));
                    Value::Object(o)
                }),
                "exceeded" => tracker.is_agent_exceeded(&word(1), n(2)).map(Value::Bool),
                "usage" => tracker.get_agent_usage(&word(1), cap(2)).map(|u| usage(&u)),
                "global" => tracker.get_global_usage(cap(1)).map(|u| usage(&u)),
                "all" => tracker.get_all_agent_usages().map(|all| {
                    Value::Array(
                        all.into_iter()
                            .map(|(agent, used)| {
                                Value::Array(vec![agent.as_str().into(), used.into()])
                            })
                            .collect(),
                    )
                }),
                "pass" => {
                    pass_virtual_time(n(1) as u64);
                    Ok(Value::Null)
                }
                other => panic!("op {other}"),
            })
        })
        .collect();
    let handle = storage.get_database().unwrap();
    let kept = rows(
        &db,
        &handle,
        "SELECT agent_id, cost_usd, model, tokens_in, tokens_out, trigger_name, timestamp, source FROM budget_entries ORDER BY id",
    );
    object([("answers", Value::Array(answers)), ("rows", kept)])
}

// ─── the delegation log ──────────────────────────────────────────────────────

fn entry(e: &DelegationLogEntry) -> Value {
    let mut o = Object::new();
    o.insert("id", e.id);
    o.insert("parentAgentId", e.parent_agent_id.as_str());
    o.insert("subAgentId", e.sub_agent_id.as_str());
    o.insert("type", e.r#type.as_str());
    o.insert("model", e.model.as_str());
    o.insert("tier", e.tier.as_str());
    o.insert("depth", e.depth);
    put(&mut o, "durationMs", e.duration_ms.map(Value::Number));
    put(&mut o, "costUsd", e.cost_usd.map(Value::Number));
    o.insert("status", e.status.as_str());
    put(
        &mut o,
        "resultSummary",
        e.result_summary.clone().map(Value::String),
    );
    put(
        &mut o,
        "escalatedFrom",
        e.escalated_from.as_deref().map(Value::from),
    );
    o.insert("startedAt", e.started_at);
    put(&mut o, "completedAt", e.completed_at.map(Value::Number));
    Value::Object(o)
}

fn log(input: &Value) -> Value {
    let db = sb_sqlite::Db::spawn().unwrap();
    let handle = db.open(":memory:").unwrap();
    let log = DelegationLog::new(db, handle).unwrap();
    let entries = |found: Result<Vec<DelegationLogEntry>, AppError>| {
        found.map(|all| Value::Array(all.iter().map(entry).collect()))
    };
    let answers = list(input, "ops")
        .iter()
        .map(|op| {
            let op = op.as_array().unwrap();
            let word = |i: usize| text(&op[i]);
            let n = |i: usize| op.get(i).and_then(Value::as_number);
            let name = word(0);
            if ["start", "complete", "fail", "timeout", "cancel"].contains(&name.as_str()) {
                pass_virtual_time(7);
            }
            step(match name.as_str() {
                "start" => log
                    .start(&DelegationStart {
                        parent_agent_id: field(&op[1], "parentAgentId").unwrap(),
                        sub_agent_id: field(&op[1], "subAgentId").unwrap(),
                        r#type: field(&op[1], "type").unwrap(),
                        model: field(&op[1], "model").unwrap(),
                        tier: field(&op[1], "tier").unwrap(),
                        depth: num(&op[1], "depth").unwrap(),
                    })
                    .map(Value::Number),
                "complete" => log
                    .complete(
                        n(1).unwrap(),
                        &DelegationCompletion {
                            duration_ms: num(&op[2], "durationMs").unwrap(),
                            cost_usd: num(&op[2], "costUsd").unwrap(),
                            result_summary: op[2]
                                .get("resultSummary")
                                .and_then(Value::as_str)
                                .unwrap()
                                .clone(),
                            escalated_from: field(&op[2], "escalatedFrom"),
                            status: match field(&op[2], "status").as_deref() {
                                Some("blocked") => Some("blocked"),
                                Some(_) => Some("completed"),
                                None => None,
                            },
                        },
                    )
                    .map(|()| Value::Null),
                "fail" => log
                    .fail(
                        n(1).unwrap(),
                        &word(2),
                        op[3].as_str().map(|s| s.to_string_lossy()).as_deref(),
                    )
                    .map(|()| Value::Null),
                "timeout" => log
                    .timeout(
                        n(1).unwrap(),
                        num(&op[2], "durationMs"),
                        num(&op[2], "costUsd"),
                    )
                    .map(|()| Value::Null),
                "cancel" => log.cancel(n(1).unwrap()).map(|()| Value::Null),
                "history" => entries(log.get_history(n(1))),
                "recent" => entries(log.get_recent_by_type(&word(1), n(2))),
                "stats" => log.get_stats().map(|stats| {
                    Value::Array(
                        stats
                            .iter()
                            .map(|s| {
                                object([
                                    ("type", s.r#type.as_str().into()),
                                    ("count", s.count.into()),
                                    ("avgDurationMs", s.avg_duration_ms.into()),
                                    ("avgCostUsd", s.avg_cost_usd.into()),
                                    ("successRate", s.success_rate.into()),
                                    ("tierBreakdown", Value::Object(s.tier_breakdown.clone())),
                                ])
                            })
                            .collect(),
                    )
                }),
                other => panic!("op {other}"),
            })
        })
        .collect();
    object([("answers", Value::Array(answers))])
}

// ─── the tools, over a scripted manager ──────────────────────────────────────

struct Scripted {
    replies: Vec<Value>,
    at: Cell<usize>,
    calls: RefCell<Vec<Value>>,
}

impl Scripted {
    fn new(replies: Vec<Value>) -> Rc<Self> {
        Rc::new(Scripted {
            replies,
            at: Cell::new(0),
            calls: RefCell::default(),
        })
    }
}

fn worker(reply: &Value) -> Option<WorkerRunResult> {
    let content = reply.get("content").unwrap().as_str().unwrap().clone();
    let status = match field(reply, "status")?.as_str() {
        "completed" => WorkerRunStatus::Completed,
        "blocked" => WorkerRunStatus::Blocked,
        "failed" => WorkerRunStatus::Failed,
        other => panic!("status {other}"),
    };
    Some(WorkerRunResult {
        status,
        final_summary: reply
            .get("finalSummary")
            .and_then(Value::as_str)
            .cloned()
            .unwrap_or_else(|| content.clone()),
        visible_response: content,
        provider: "p".to_owned(),
        model: None,
        catalog_version: "c".to_owned(),
        assignment_version: 1.0,
        workspace_id: None,
        touched_files: Vec::new(),
        tool_trace: Vec::new(),
        verification_results: Vec::new(),
        review_findings: Vec::new(),
        artifacts: Vec::new(),
        reason: None,
    })
}

impl Delegator for Scripted {
    fn delegate(
        self: Rc<Self>,
        request: DelegationRequest,
    ) -> LocalFuture<'static, Result<DelegationResult, AppError>> {
        let mut call = Object::new();
        call.insert("parentAgentId", request.parent_agent_id.as_str());
        call.insert("type", request.r#type.as_str());
        call.insert("task", request.task.clone());
        put(&mut call, "context", request.context.map(Value::String));
        call.insert("depth", request.depth);
        call.insert("mode", request.mode.as_str());
        if let Some(slice) = request.budget_slice {
            call.insert(
                "budgetSlice",
                object([
                    ("outputTokens", slice.output_tokens.into()),
                    ("costUsd", slice.cost_usd.into()),
                ]),
            );
        }
        self.calls.borrow_mut().push(Value::Object(call));
        let at = self.at.get();
        self.at.set(at + 1);
        let reply = &self.replies[at % self.replies.len()];
        let answer = match field(reply, "fail") {
            Some(message) => {
                let mut error = AppError::new(message);
                if let Some(name) = field(reply, "named") {
                    error.name = name;
                }
                Err(error)
            }
            None => Ok(DelegationResult {
                content: reply.get("content").unwrap().as_str().unwrap().clone(),
                worker_result: worker(reply),
                metadata: DelegationResultMetadata {
                    model: "m".to_owned(),
                    tier: ModelTier::Cheap,
                    cost_usd: 0.5,
                    duration_ms: 3.0,
                    tools_used: Vec::new(),
                    escalated: false,
                    escalated_from: None,
                    commit: reply.get("commit").map(|c| {
                        let names = |key: &str| list(c, key).iter().map(text).collect();
                        DelegationCommit {
                            written: num(c, "written").unwrap(),
                            conflicts: names("conflicts"),
                            failed: names("failed"),
                            removed: names("removed"),
                            quarantined_under: field(c, "quarantinedUnder"),
                        }
                    }),
                },
            }),
        };
        Box::pin(std::future::ready(answer))
    }
}

struct Clock;

impl RunClockView for Clock {
    fn now(&self) -> f64 {
        date_now()
    }
    fn remaining_task_ms(&self) -> f64 {
        f64::INFINITY
    }
}

struct Caller(Rc<dyn sb_contracts::agent_core::control::budget::Budget>);

impl ParentRun for Caller {
    fn signal(&self) -> sb_rt::AbortSignal {
        AbortController::new().signal().clone()
    }
    fn budget(&self) -> Rc<dyn sb_contracts::agent_core::control::budget::Budget> {
        self.0.clone()
    }
    fn clock_view(&self) -> Rc<dyn RunClockView> {
        Rc::new(Clock)
    }
    fn metric_id(&self) -> Option<String> {
        None
    }
    fn instinct_user_id(&self) -> Option<String> {
        None
    }
}

fn type_config(t: &Value) -> DelegationTypeConfig {
    DelegationTypeConfig {
        name: field(t, "name").unwrap(),
        tier: tier(&field(t, "tier").unwrap()),
        timeout_ms: num(t, "timeoutMs").unwrap(),
        max_iterations: num(t, "maxIterations").unwrap(),
        system_prompt: t.get("systemPrompt").and_then(Value::as_str).cloned(),
    }
}

fn result_value(result: ToolExecutionResult) -> Value {
    let mut o = Object::new();
    o.insert("content", result.content);
    put(&mut o, "isError", result.is_error.map(Value::Bool));
    put(
        &mut o,
        "metadata",
        result.metadata.map(|m| Value::Object(m.extra)),
    );
    Value::Object(o)
}

async fn swarm(input: &Value) -> Step {
    let manager = Scripted::new(list(input, "replies").to_vec());
    let tool = SwarmTool::new(
        list(input, "types").iter().map(type_config).collect(),
        manager.clone(),
        DelegationParent::Id("p".to_owned()),
        num(input, "depth").unwrap(),
        num(input, "width").unwrap(),
    );
    let controller = AbortController::new();
    if flag(input, "aborted") {
        controller.abort(AbortReason::Aborted);
    }
    let mut given = Object::new();
    put(&mut given, "tasks", input.get("tasks").cloned());
    let context = ToolContext {
        signal: Some(controller.signal().clone()),
        parent_run: input.get("budget").map(|b| {
            Rc::new(Caller(create_budget(
                num(b, "outputTokens").unwrap(),
                num(b, "costUsd").unwrap(),
                None,
            ))) as Rc<dyn ParentRun>
        }),
        ..ToolContext::default()
    };
    let result = tool.execute(given, context).await?;
    let calls = manager.calls.borrow().clone();
    Ok(object([
        ("result", result_value(result)),
        ("calls", Value::Array(calls)),
    ]))
}

async fn tool(input: &Value) -> Step {
    let tool = DelegationTool::new(
        type_config(input.get("type").unwrap()),
        Scripted::new(vec![input.get("reply").unwrap().clone()]),
        DelegationParent::Id("p".to_owned()),
        2.0,
    );
    let given = input.get("input").unwrap().as_object().unwrap().clone();
    Ok(result_value(
        tool.execute(given, ToolContext::default()).await?,
    ))
}

fn replay(fixture: impl AsRef<Path>) {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-orchestrate/W8-DEL1")
        .join(fixture);
    assert_replay(&fixture, |case| {
        let input = plain(&case.input);
        let op = case.op.clone();
        let dir = tempfile::TempDir::new().unwrap();
        let scratch = dir.path().to_string_lossy().into_owned();
        let out: Rc<RefCell<Option<Outcome>>> = Rc::default();
        let kept = out.clone();
        sb_rt::run(async move {
            sb_rt::use_virtual_time();
            let base = if op == "learned" { T0 } else { date_now() };
            let answer = match op.as_str() {
                "tiers" => Ok(tiers(&input)),
                "family" => Ok(Value::Array(
                    list(&input, "ids")
                        .iter()
                        .map(|id| family_key("İx", &text(id)).into())
                        .collect(),
                )),
                "router" => Ok(router(&input)),
                "learned" => Ok(learned(&input)),
                "tracker" => Ok(tracker(&input, &scratch)),
                "log" => Ok(log(&input)),
                "swarm" => swarm(&input).await,
                "tool" => tool(&input).await,
                other => panic!("op {other}"),
            };
            *kept.borrow_mut() = Some(match answer {
                Ok(value) => Outcome::Ok(shown(&value, base)),
                Err(error) => Outcome::error(error.name, error.message),
            });
        })
        .unwrap();
        out.borrow_mut().take().unwrap()
    });
}

/// `SB_HELD_OUT_DEL1_PARTS`: a file of `record-parts.ts` under another seed.
#[test]
fn the_parts_of_delegation_answer_as_the_original_did() {
    replay("parts.json");
    if let Ok(more) = std::env::var("SB_HELD_OUT_DEL1_PARTS") {
        replay(more);
    }
}
