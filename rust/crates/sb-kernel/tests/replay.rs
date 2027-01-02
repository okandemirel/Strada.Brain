//! Replays the cases recorded from the TypeScript original by
//! `rust/fixtures/sb-kernel/W5-KRN1/record.ts`; the sinks, clocks, adapters and health doubles
//! here are the script's. One test, since the logger's ring buffer is the process's.
#![allow(clippy::unwrap_used, clippy::string_slice)]

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::control::budget::{BudgetSlice, ChildBudget, TokenUsage};
use sb_contracts::agent_core::control::run_clock::RunClockView;
use sb_contracts::agent_core::events::agent_event::{
    AgentEvent, EmittableEvent, HeartbeatSource, ModelDeltaChannel, ProgressInput,
};
use sb_contracts::agents::agent_state::{AgentPhase, AgentState, StepResult};
use sb_contracts::agents::providers::provider_core_interface::{
    TokenUsage as ProviderTokenUsage, ToolCall,
};
use sb_contracts::core::event_bus::LearningEvent;
use sb_js::JsString;
use sb_js::json::{Object, Value, stringify};
use sb_js::number::number_to_string;
use sb_kernel::agent_core::control::budget_scope::*;
use sb_kernel::agent_core::control::*;
use sb_kernel::agent_core::engine::instinct_scope::*;
use sb_kernel::agent_core::engine::phase_write_access::*;
use sb_kernel::agent_core::events::bounded_sink::*;
use sb_kernel::agent_core::events::event_bus::*;
use sb_kernel::agent_core::events::heartbeat_guard::*;
use sb_kernel::agent_core::events::learning_bridge::create_learning_bridge_sink;
use sb_kernel::agent_core::runner::agent_runner::{IOStrategy, RunnerMode};
use sb_kernel::agents::failure_classifier::*;
use sb_kernel::agents::iteration_health_tracker::*;
use sb_replay::{Case, Outcome, assert_replay, to_number};
use sb_rt::{AbortSignal, Emit, Task, Thrown, set_immediate, start, yield_now};

type Trace = Rc<RefCell<Vec<Value>>>;
type Off = Rc<Box<dyn Fn()>>;
type Gates = Rc<RefCell<VecDeque<Task<Result<(), Thrown>>>>>;

fn say(trace: &Trace, line: impl Into<Value>) {
    trace.borrow_mut().push(line.into());
}

fn taken(trace: &Trace) -> Value {
    Value::Array(trace.borrow().clone())
}

fn n(value: f64) -> String {
    number_to_string(value)
}

fn obj(pairs: Vec<(&str, Value)>) -> Value {
    let mut o = Object::new();
    for (k, v) in pairs {
        o.insert(k, v);
    }
    Value::Object(o)
}

fn at<'a>(v: &'a Value, key: &str) -> &'a Value {
    v.get(key).unwrap_or(const { &Value::Undefined })
}

fn present<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key)
        .filter(|v| !matches!(v, Value::Null | Value::Undefined) && !is_undefined(v))
}

fn is_undefined(v: &Value) -> bool {
    v.get("$js")
        .and_then(Value::as_str)
        .is_some_and(|s| *s == "undefined")
}

fn num(v: &Value, key: &str) -> f64 {
    to_number(at(v, key))
}

fn js<'a>(v: &'a Value, key: &str) -> &'a JsString {
    at(v, key).as_str().unwrap()
}

fn text(v: &Value, key: &str) -> String {
    js(v, key).to_string_lossy()
}

fn flag(v: &Value, key: &str) -> bool {
    at(v, key).as_bool().unwrap_or(false)
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    at(v, key).as_array().unwrap()
}

fn reason_at(i: f64) -> Option<CancelReason> {
    Some(match i as usize {
        1 => CancelReason::UserCancel,
        2 => CancelReason::TaskWinddown,
        3 => CancelReason::FirstSuccessSatisfied,
        4 => CancelReason::ProviderStall {
            scope: ScopeLevel::Call,
        },
        5 => CancelReason::HardTimeout {
            scope: ScopeLevel::Task,
        },
        6 => CancelReason::TaskInactivity,
        7 => CancelReason::BudgetExhausted {
            resource: TokenResource::Cost,
        },
        8 => CancelReason::VerdictStop {
            cause: VerdictCause::LoopDetected,
        },
        9 => CancelReason::ParentCancelled {
            root_cause: Rc::new(CancelReason::HardTimeout {
                scope: ScopeLevel::Call,
            }),
        },
        _ => return None,
    })
}

fn reason_text(r: Option<CancelReason>) -> String {
    r.map_or_else(|| "-".to_owned(), |r| r.describe())
}

// ─── verdicts ────────────────────────────────────────────────────────────────

struct Health {
    calls: RefCell<Vec<&'static str>>,
    abort: bool,
    ask: bool,
    consecutive: f64,
}

impl Health {
    fn note<T>(&self, name: &'static str, value: T) -> T {
        self.calls.borrow_mut().push(name);
        value
    }
}

impl HealthCore for Health {
    fn record_success(&self) {
        self.note("ok", ());
    }
    fn record_failure(&self) {
        self.note("fail", ());
    }
    fn should_abort(&self) -> bool {
        self.note("abort?", self.abort)
    }
    fn should_ask_user(&self) -> bool {
        self.note("ask?", self.ask)
    }
    fn backoff_ms(&self) -> f64 {
        self.note("backoff", 1234.0)
    }
    fn consecutive(&self) -> f64 {
        self.note("consecutive", self.consecutive)
    }
}

fn verdict_text(v: &RunVerdict) -> String {
    match v {
        RunVerdict::Stop { reason, finalize } => format!(
            "stop {} {}",
            reason.describe(),
            match finalize {
                Finalize::Graceful => "graceful",
                Finalize::Hard => "hard",
            }
        ),
        RunVerdict::Retry {
            backoff_ms,
            guidance,
        } => format!("retry {} {}", n(*backoff_ms), guidance.as_deref().unwrap()),
        RunVerdict::AskUser { backoff_ms, reason } => {
            format!("ask_user {} {reason}", n(*backoff_ms))
        }
        RunVerdict::Done => "done graceful".to_owned(),
        RunVerdict::Continue => "continue".to_owned(),
    }
}

fn verdict(input: &Value) -> Value {
    let rows = (0..16u32)
        .map(|bits| {
            let health = Rc::new(Health {
                calls: RefCell::default(),
                abort: flag(input, "abort"),
                ask: flag(input, "ask"),
                consecutive: num(input, "consecutive"),
            });
            let ledger = create_failure_ledger(health.clone());
            let v = ledger.verdict(&VerdictInput {
                task_cancel_reason: reason_at(num(input, "reason")),
                hard_timeout_blown: flag(input, "hard"),
                hard_timeout_scope: if text(input, "scope") == "task" {
                    ScopeLevel::Task
                } else {
                    ScopeLevel::Call
                },
                resource_exhausted: at(input, "resource").as_str().map(|r| {
                    if *r == "tokens" {
                        TokenResource::Tokens
                    } else {
                        TokenResource::Cost
                    }
                }),
                task_inactivity_exceeded: flag(input, "inactive"),
                last_step_failed: bits & 1 != 0,
                model_proposed_done: bits & 2 != 0,
                reflection_wants_extend: bits & 4 != 0,
                loop_detection_blocked: bits & 8 != 0,
            });
            let kind = if bits & 1 != 0 {
                SuccessKind::Real
            } else {
                SuccessKind::Probe
            };
            ledger.record_success("p", kind);
            ledger.record_failure("p", bits & 2 != 0);
            let actions: Vec<String> = [AbortControl::Break, AbortControl::Return]
                .into_iter()
                .map(|c| {
                    let a = map_verdict_to_loop_action(&v, c);
                    format!("{}/{}", a.control.as_str(), n(a.backoff_ms))
                })
                .collect();
            Value::from(format!(
                "{} | {} | {}",
                verdict_text(&v),
                actions.join(" "),
                health.calls.borrow().join(",")
            ))
        })
        .collect::<Vec<_>>();
    Value::Array(rows)
}

// ─── policy ──────────────────────────────────────────────────────────────────

fn mode(name: &str) -> RunMode {
    [
        RunMode::Interactive,
        RunMode::Background,
        RunMode::SupervisorNode,
        RunMode::Delegate,
    ]
    .into_iter()
    .find(|m| m.as_str() == name)
    .unwrap()
}

fn seed_of(v: &Value) -> PolicySeed {
    PolicySeed {
        stream_initial_timeout_ms: num(v, "streamInitialTimeoutMs"),
        stream_stall_timeout_ms: num(v, "streamStallTimeoutMs"),
        provider_first_response_ms: num(v, "providerFirstResponseMs"),
        task_inactivity_ms: num(v, "taskInactivityMs"),
        min_inactivity_over_stream_ratio: num(v, "minInactivityOverStreamRatio"),
        output_token_cap: num(v, "outputTokenCap"),
        cost_cap_usd: num(v, "costCapUsd"),
        task_hard_ms: present(v, "taskHardMs").map(to_number),
    }
}

fn policy(input: &Value) -> Value {
    let r = resolve_run_budget_policy(mode(&text(input, "mode")), &seed_of(at(input, "seed")));
    let p = r.policy;
    obj(vec![
        (
            "policy",
            obj(vec![
                ("mode", p.mode.as_str().into()),
                ("taskHardMs", p.task_hard_ms.into()),
                ("taskInactivityMs", p.task_inactivity_ms.into()),
                ("callFirstResponseMs", p.call_first_response_ms.into()),
                ("callStallMs", p.call_stall_ms.into()),
                ("callHardMs", p.call_hard_ms.into()),
                ("outputTokenCap", p.output_token_cap.into()),
                ("costCapUsd", p.cost_cap_usd.into()),
            ]),
        ),
        ("warnings", r.warnings.into()),
    ])
}

// ─── the run clock ───────────────────────────────────────────────────────────

struct LoggingClock {
    fake: FakeClock,
    trace: Trace,
    armed: Cell<u32>,
    ids: RefCell<HashMap<u64, u32>>,
}

impl Clock for LoggingClock {
    fn now(&self) -> f64 {
        say(&self.trace, "now");
        self.fake.now()
    }
    fn set_timer(&self, ms: f64, cb: Box<dyn FnOnce()>) -> TimerHandle {
        let number = self.armed.get() + 1;
        self.armed.set(number);
        say(&self.trace, format!("set#{number} {}", n(ms)));
        let trace = self.trace.clone();
        let handle = self.fake.set_timer(
            ms,
            Box::new(move || {
                say(&trace, format!("fire#{number}"));
                cb();
            }),
        );
        self.ids.borrow_mut().insert(handle.id, number);
        handle
    }
    fn clear_timer(&self, handle: TimerHandle) {
        let number = self.ids.borrow()[&handle.id];
        say(&self.trace, format!("clear#{number}"));
        self.fake.clear_timer(handle);
    }
}

fn listen(token: &CancelToken, trace: &Trace, name: String) {
    let trace = trace.clone();
    let _ = token
        .on_abort(move |r| {
            say(&trace, format!("{name} aborted {}", r.describe()));
            Ok(())
        })
        .unwrap();
}

fn clock(input: &Value) -> Value {
    let p = at(input, "policy");
    let policy = RunBudgetPolicy {
        mode: RunMode::Background,
        task_hard_ms: num(p, "taskHardMs"),
        task_inactivity_ms: num(p, "taskInactivityMs"),
        call_first_response_ms: 1.0,
        call_stall_ms: 1.0,
        call_hard_ms: 1.0,
        output_token_cap: 1.0,
        cost_cap_usd: 1.0,
    };
    let fake = FakeClock::new(num(input, "start"));
    let trace: Trace = Trace::default();
    let logging = Rc::new(LoggingClock {
        fake: fake.clone(),
        trace: trace.clone(),
        armed: Cell::new(0),
        ids: RefCell::default(),
    });
    let run = open_run_clock(logging, &policy);
    let mut calls: Vec<Rc<dyn CallScope>> = Vec::new();
    listen(&run.task_token(), &trace, "task".to_owned());
    for step in list(input, "steps") {
        let op = text(step, "op");
        let call =
            (!calls.is_empty()).then(|| calls[num(step, "call") as usize % calls.len()].clone());
        match op.as_str() {
            "enter" => {
                let scope = run.enter_call(CallLimits {
                    first_response_ms: num(step, "first"),
                    stall_ms: num(step, "stall"),
                    hard_ms: num(step, "hard"),
                });
                calls.push(scope.clone());
                listen(&scope.token(), &trace, format!("call{}", calls.len()));
            }
            "first" => {
                call.inspect(|c| c.first_token_seen());
            }
            "touch" => {
                call.inspect(|c| c.touch());
            }
            "leave" => {
                call.inspect(|c| c.leave());
            }
            "advance" => fake.advance(num(step, "ms")),
            "dispose" => run.dispose(),
            "cancel" => run
                .task_token()
                .cancel(reason_at(num(step, "reason")).unwrap()),
            "child" => {
                call.inspect(|c| c.token().cancel(reason_at(num(step, "reason")).unwrap()));
            }
            _ => {
                let view = run.view();
                let now = view.now();
                let remaining = view.remaining_task_ms();
                say(&trace, format!("view {} {}", n(now), n(remaining)));
            }
        }
        let silent = run.accumulated_silent_ms();
        let remaining = run.remaining_task_ms();
        let over = run.silence_ceiling_exceeded();
        let expired = run.hard_task_expired();
        let reasons: Vec<String> = calls
            .iter()
            .map(|c| reason_text(c.token().reason()))
            .collect();
        say(
            &trace,
            format!(
                "= {op} rem={} silent={} over={over} expired={expired} task={} calls={} pending={}",
                n(remaining),
                n(silent),
                reason_text(run.task_token().reason()),
                reasons.join(";"),
                fake.pending_timers()
            ),
        );
    }
    taken(&trace)
}

// ─── budgets ─────────────────────────────────────────────────────────────────

fn budget_text(b: &Rc<dyn Budget>) -> String {
    [
        b.remaining_output_tokens(),
        b.remaining_cost_usd(),
        b.output_token_cap(),
        b.spent_output_tokens(),
        b.input_tokens_seen(),
    ]
    .map(n)
    .join(" ")
}

fn budget(input: &Value) -> Value {
    let parent = create_budget(num(input, "cap"), num(input, "cost"), None);
    let pool = create_child_budget_pool(parent.clone(), num(input, "slots"));
    let mut children: Vec<PooledChildBudget> = Vec::new();
    let rows: Vec<Value> = list(input, "steps")
        .iter()
        .map(|s| {
            let op = text(s, "op");
            let mut out = op.clone();
            let usage = TokenUsage {
                input_tokens: num(s, "a"),
                output_tokens: num(s, "b"),
                cost_usd: (*at(s, "c") != Value::Null).then(|| num(s, "c")),
            };
            let child = (!children.is_empty()).then(|| num(s, "at") as usize % children.len());
            match op.as_str() {
                "debit" => parent.debit(usage),
                "raise" => out += &format!(" {}", parent.raise_output_cap(num(s, "a"))),
                "carve" => {
                    let x = parent.carve_child(num(s, "a"), num(s, "b"));
                    out += &format!(" {} {}", n(x.output_tokens), n(x.cost_usd));
                }
                "open" => {
                    let x = pool.open();
                    let slice = x.child_budget.slice;
                    out += &format!(" {} {}", n(slice.output_tokens), n(slice.cost_usd));
                    children.push(x);
                }
                "close" => {
                    child.inspect(|i| children[*i].close());
                }
                _ => {
                    child.inspect(|i| children[*i].child_budget.parent.debit(usage));
                }
            }
            let kids: Vec<String> = children
                .iter()
                .map(|c| budget_text(&c.child_budget.parent))
                .collect();
            Value::from(format!(
                "{out} | {} | {}",
                budget_text(&parent),
                kids.join(" / ")
            ))
        })
        .collect();
    Value::Array(rows)
}

fn log_lines(from: &Cell<usize>) -> Value {
    let all = sb_log::get_log_ring_buffer();
    let fresh: Vec<Value> = all
        .iter()
        .skip(from.get())
        .map(|e| {
            let meta = Value::Object(e.meta.clone().unwrap_or_default());
            let mut line = JsString::from(format!("{}|", e.level.name()));
            line.push(&e.message);
            line.push_str("|");
            line.push(&stringify(&meta).unwrap().into());
            Value::String(line)
        })
        .collect();
    from.set(all.len());
    Value::Array(fresh)
}

fn debit(input: &Value, logged: &Cell<usize>) -> Value {
    let usage = present(input, "usage").map(|u| ProviderTokenUsage {
        input_tokens: num(u, "inputTokens"),
        output_tokens: num(u, "outputTokens"),
        total_tokens: 0.0,
        cache_read_input_tokens: present(u, "cacheReadInputTokens").map(to_number),
        cache_creation_input_tokens: present(u, "cacheCreationInputTokens").map(to_number),
        cache_read_field: None,
    });
    let provider = text(input, "provider");
    let model = present(input, "model").map(|_| text(input, "model"));
    let budget = create_budget(1_000_000.0, 10.0, None);
    let call = || debit_run_budget(usage.as_ref(), &provider, model.as_deref());
    match text(input, "scope").as_str() {
        "none" => call(),
        "budget" => with_run_budget(Some(budget.clone()), call),
        "null" => with_run_budget(Some(budget.clone()), || with_run_budget(None, call)),
        _ => with_run_budget(Some(create_budget(1.0, 1.0, None)), || {
            with_run_budget(Some(budget.clone()), call)
        }),
    }
    let u = to_budget_usage(usage.as_ref(), &provider, model.as_deref());
    obj(vec![
        ("budget", budget_text(&budget).into()),
        (
            "usage",
            [u.input_tokens, u.output_tokens, u.cost_usd.unwrap()]
                .map(n)
                .join(" ")
                .into(),
        ),
        ("outside", run_budget().is_none().into()),
        ("logs", log_lines(logged)),
    ])
}

// ─── health ──────────────────────────────────────────────────────────────────

fn health(input: &Value) -> Value {
    let tracker = IterationHealthTracker::new();
    let adapter = IterationHealthCoreAdapter::new(Rc::new(IterationHealthTracker::new()), "p");
    let rows: Vec<Value> = list(input, "steps")
        .iter()
        .map(|step| {
            let action = if *step.as_str().unwrap() == "f" {
                let a = tracker.record_failure("p");
                adapter.record_failure();
                match &a {
                    FailureAction::Abort { reason } => format!("abort {reason}"),
                    FailureAction::Retry { backoff_ms } | FailureAction::AskUser { backoff_ms } => {
                        format!("{} {}", a.kind(), n(*backoff_ms))
                    }
                }
            } else {
                tracker.record_success();
                adapter.record_success();
                "ok".to_owned()
            };
            let status = match tracker.get_status_level() {
                StatusLevel::Ok => "ok",
                StatusLevel::Degraded => "degraded",
                StatusLevel::Critical => "critical",
            };
            Value::from(
                [
                    action,
                    n(tracker.get_failure_rate()),
                    tracker.should_abort().to_string(),
                    n(tracker.get_consecutive_failures()),
                    n(tracker.get_total_failures()),
                    tracker.get_total_results().to_string(),
                    tracker
                        .build_health_summary()
                        .unwrap_or_else(|| "-".to_owned()),
                    n(tracker.get_backoff_ms()),
                    status.to_owned(),
                    adapter.should_abort().to_string(),
                    adapter.should_ask_user().to_string(),
                    n(adapter.backoff_ms()),
                    n(adapter.consecutive()),
                ]
                .join("|"),
            )
        })
        .collect();
    Value::Array(rows)
}

fn classify(input: &Value) -> Value {
    let steps: Vec<StepResult> = list(input, "summaries")
        .iter()
        .map(|s| StepResult {
            tool_name: "t".to_owned(),
            success: false,
            summary: s.as_str().unwrap().clone(),
            timestamp: 0.0,
            error_category: None,
            input_signature: None,
            target_path: None,
            command: None,
        })
        .collect();
    let types: Vec<Value> = steps
        .iter()
        .map(|s| classify_failure(s).r#type.as_str().into())
        .collect();
    obj(vec![
        ("types", Value::Array(types)),
        ("replan", should_force_replan(&steps).into()),
    ])
}

// ─── capabilities ────────────────────────────────────────────────────────────

fn binding(input: &Value) -> Value {
    if *input == Value::Null {
        return capability_for_tool(None).into();
    }
    let category = text(input, "category");
    capability_for_tool(Some(&ToolCapabilityMeta {
        requires_bridge: present(input, "requiresBridge").and_then(Value::as_bool),
        category: Some(&category),
    }))
    .into()
}

fn status(name: &str) -> CapabilityStatus {
    [
        CapabilityStatus::Live,
        CapabilityStatus::Degraded,
        CapabilityStatus::Down,
        CapabilityStatus::Unknown,
    ]
    .into_iter()
    .find(|s| s.as_str() == name)
    .unwrap()
}

fn state_text(r: &CapabilityRegistry, id: &str) -> String {
    r.get_state(id).map_or_else(
        || "-".to_owned(),
        |s| {
            format!(
                "{} {} {} {} {}",
                s.status.as_str(),
                n(s.consecutive_failures),
                n(s.last_failure_at),
                n(s.cooldown_until),
                n(s.down_episodes)
            )
        },
    )
}

fn registry(input: &Value) -> Value {
    let c = at(input, "config");
    let d = DEFAULT_CAPABILITY_CONFIG;
    let or = |key: &str, default: f64| present(c, key).map_or(default, to_number);
    let config = CapabilityRegistryConfig {
        degraded_threshold: or("degradedThreshold", d.degraded_threshold),
        down_threshold: or("downThreshold", d.down_threshold),
        degraded_cooldown_ms: or("degradedCooldownMs", d.degraded_cooldown_ms),
        down_cooldown_ms: or("downCooldownMs", d.down_cooldown_ms),
        max_cooldown_ms: or("maxCooldownMs", d.max_cooldown_ms),
    };
    let clock = FakeClock::new(num(input, "start"));
    let reg = CapabilityRegistry::new(Rc::new(clock.clone()), config);
    let rows: Vec<Value> = list(input, "steps")
        .iter()
        .map(|s| {
            let id = text(s, "id");
            match text(s, "op").as_str() {
                "register" => reg.register(
                    &id,
                    present(s, "status").map(|_| status(&text(s, "status"))),
                ),
                "ok" => reg.record_real_success(&id),
                "probe" => reg.record_probe_success(&id),
                "fail" => reg.record_failure(&id, js(s, "error")),
                "advance" => clock.advance(num(s, "ms")),
                _ => seed_capabilities(
                    &reg,
                    CapabilitySeedSignals {
                        mcp_connected: present(s, "connected").and_then(Value::as_bool),
                    },
                ),
            }
            let a = reg.advertisement(&id);
            obj(vec![
                ("state", state_text(&reg, &id).into()),
                (
                    "error",
                    reg.get_state(&id)
                        .map_or_else(|| "-".into(), |s| Value::String(s.last_error)),
                ),
                (
                    "now",
                    format!(
                        "{} {} {} {} {}",
                        reg.effective_status(&id).as_str(),
                        a.advertise,
                        a.warn,
                        reg.is_live(&id),
                        reg.can_attempt(&id)
                    )
                    .into(),
                ),
            ])
        })
        .collect();
    Value::Array(rows)
}

fn blocked(input: &Value) -> Value {
    let feature = present(input, "feature").map(|_| text(input, "feature"));
    let why = JsString::from_units("why ".encode_utf16().chain([0xd800]).collect());
    let b = build_blocked("dotnet-cli", why, feature.as_deref());
    obj(vec![
        ("needs", b.needs.as_str().into()),
        ("feature", b.feature.as_deref().unwrap_or("-").into()),
        ("text", Value::String(format_blocked(&b))),
    ])
}

fn tool_error(input: &Value) -> Value {
    let reason = reason_at(num(input, "reason"));
    let class = if flag(input, "string") {
        classify_tool_error(js(input, "message"), reason.as_ref())
    } else {
        let error = AppError {
            name: text(input, "name"),
            ..AppError::new(text(input, "message"))
        };
        classify_tool_error(&error, reason.as_ref())
    };
    class.as_str().into()
}

// ─── async ───────────────────────────────────────────────────────────────────

/// Logs one line a microtask turn.
fn ticking(trace: &Trace, turns: u32) -> Task<()> {
    let done: Task<()> = Task::pending();
    let (trace, finished) = (trace.clone(), done.clone());
    start(async move {
        for i in 0..turns {
            yield_now().await;
            say(&trace, format!("t{i}"));
        }
        finished.settle(());
    });
    done
}

fn run_case(body: impl Future<Output = Value> + 'static) -> Value {
    let out: Rc<RefCell<Value>> = Rc::default();
    let slot = out.clone();
    sb_rt::run(async move {
        let value = body.await;
        slot.replace(value);
    })
    .unwrap();
    out.take()
}

struct Adapter {
    trace: Trace,
    answer: String,
}

impl CapabilityAdapter for Adapter {
    fn capability_id(&self) -> &str {
        "cap"
    }
    fn revive(&self) -> Task<Result<bool, AppError>> {
        let (trace, answer) = (self.trace.clone(), self.answer.clone());
        start(async move {
            say(&trace, "revive");
            if answer == "reject" {
                return Err(AppError::new("no"));
            }
            Ok(answer == "true")
        })
    }
}

async fn guard(input: Value) -> Value {
    let trace: Trace = Trace::default();
    let reg = Rc::new(CapabilityRegistry::new(
        Rc::new(FakeClock::new(0.0)),
        DEFAULT_CAPABILITY_CONFIG,
    ));
    let initial = text(&input, "initial");
    reg.register(
        "cap",
        if initial == "live" {
            CapabilityStatus::Live
        } else {
            CapabilityStatus::Unknown
        },
    );
    let failures = match initial.as_str() {
        "down" => 5,
        "degraded4" => 4,
        _ => 0,
    };
    for _ in 0..failures {
        reg.record_failure("cap", &"seed".into());
    }
    let done = ticking(&trace, 16);
    let call = {
        let (trace, reg, input) = (trace.clone(), reg.clone(), input.clone());
        start(async move {
            let adapter = Adapter {
                trace: trace.clone(),
                answer: text(&input, "adapter"),
            };
            let beats = trace.clone();
            let beat = move || say(&beats, "beat");
            let asked = trace.clone();
            let reason = num(&input, "reason");
            let read = move || {
                say(&asked, "reason?");
                reason_at(reason)
            };
            let ran = trace.clone();
            let kind = text(&input, "run");
            let message = text(&input, "message");
            let params: GuardExecuteParams<'_, f64, AppError> = GuardExecuteParams {
                registry: &reg,
                capability_id: "cap",
                adapter: (adapter.answer != "none").then_some(&adapter as &dyn CapabilityAdapter),
                emit_heartbeat: flag(&input, "heartbeat").then_some(&beat as &dyn Fn()),
                run: Box::new(move || {
                    start(async move {
                        say(&ran, "run");
                        match kind.as_str() {
                            "transport" => Err(AppError::new(format!("ECONNREFUSED {message}"))),
                            "logic" => Err(AppError {
                                name: "TypeError".to_owned(),
                                ..AppError::new(message)
                            }),
                            _ => Ok(7.0),
                        }
                    })
                }),
                cancel_reason: flag(&input, "read")
                    .then_some(&read as &dyn Fn() -> Option<CancelReason>),
            };
            guard_execute(params).await
        })
    };
    let after = trace.clone();
    let result = start(async move {
        match call.await {
            Ok(GuardExecuteResult::Ok(value)) => say(&after, format!("ok {}", n(value))),
            Ok(GuardExecuteResult::Blocked(b)) => {
                let mut line = JsString::from(format!("blocked {} ", b.needs));
                line.push(&b.reason);
                say(&after, line);
            }
            Err(e) => say(&after, format!("threw {}: {}", e.name, e.message)),
        }
    });
    result.await;
    done.await;
    obj(vec![
        ("trace", taken(&trace)),
        ("state", state_text(&reg, "cap").into()),
    ])
}

fn body_of(v: &Value) -> EmittableEvent {
    match text(v, "type").as_str() {
        "model.delta" => EmittableEvent::ModelDelta {
            channel: ModelDeltaChannel::from_str_value(&text(v, "channel")),
            text: js(v, "text").clone(),
        },
        "tool.finished" => EmittableEvent::ToolFinished {
            tool_name: "edit".to_owned(),
            tool_call_id: "c".to_owned(),
            success: flag(v, "success"),
            error_category: present(v, "errorCategory").map(|_| text(v, "errorCategory")),
            touched_files: None,
        },
        _ => beat(),
    }
}

trait FromStrValue {
    fn from_str_value(name: &str) -> Self;
}

impl FromStrValue for ModelDeltaChannel {
    fn from_str_value(name: &str) -> Self {
        match name {
            "answer" => Self::Answer,
            "reasoning" => Self::Reasoning,
            _ => Self::ToolArgs,
        }
    }
}

fn beat() -> EmittableEvent {
    EmittableEvent::Heartbeat {
        source: HeartbeatSource::LoopYield,
    }
}

fn event_text(e: &AgentEvent) -> JsString {
    let mut line = JsString::from(e.body.event_type());
    if let EmittableEvent::ModelDelta { channel, text } = &e.body {
        line.push_str(&format!(":{}:", channel.as_str()));
        line.push(text);
    }
    line.push_str(&format!(
        "#{}@{}/{}/{}",
        n(e.base.seq),
        n(e.base.ts),
        e.base.run_id,
        e.base.parent_run_id.as_deref().unwrap_or("-")
    ));
    line
}

fn joined(head: &str, parts: &[JsString]) -> JsString {
    let mut line = JsString::from(head);
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            line.push_str(",");
        }
        line.push(part);
    }
    line
}

struct Board {
    bus: Rc<dyn AgentRunEventBus>,
    trace: Trace,
    offs: RefCell<HashMap<String, Off>>,
    echoes: Cell<u32>,
    made: Cell<u32>,
}

impl Board {
    fn off(&self, id: &str) {
        let off = self.offs.borrow().get(id).cloned();
        off.inspect(|off| off());
    }

    fn add(self: &Rc<Self>, id: &str, kind: &str) {
        self.made.set(self.made.get() + 1);
        let sink = Rc::new(Probe {
            id: id.to_owned(),
            tag: format!("{id}{}", self.made.get()),
            kind: kind.to_owned(),
            board: Rc::downgrade(self),
        });
        let off = self.bus.add_sink(sink);
        self.offs.borrow_mut().insert(id.to_owned(), Rc::new(off));
    }
}

struct Probe {
    id: String,
    tag: String,
    kind: String,
    board: std::rc::Weak<Board>,
}

impl LiveSink for Probe {
    fn id(&self) -> &str {
        &self.id
    }

    fn deliver(&self, event: &Rc<AgentEvent>) -> Result<(), Thrown> {
        let Some(board) = self.board.upgrade() else {
            return Ok(());
        };
        let mut line = JsString::from(format!("{} ", self.tag));
        line.push(&event_text(event));
        say(&board.trace, line);
        match self.kind.as_str() {
            "throws" => return Err(Thrown("no".to_owned())),
            "quits" => board.off(&self.id),
            "adds" if board.made.get() < 8 => {
                board.add(&format!("n{}", board.made.get()), "plain");
            }
            "echoes" => {
                let so_far = board.echoes.get();
                board.echoes.set(so_far + 1);
                if so_far < 2 {
                    board.bus.emit(beat());
                }
            }
            "removes" => {
                board.off("y");
                board.off("z");
            }
            "rejoins" if board.made.get() < 8 => {
                board.off(&self.id);
                board.add(&self.id, "rejoins");
            }
            _ => {}
        }
        Ok(())
    }

    fn close(&self) -> Option<Task<Result<(), Thrown>>> {
        if self.id != "z"
            && let Some(board) = self.board.upgrade()
        {
            say(&board.trace, format!("close {}", self.tag));
        }
        None
    }
}

async fn bus(input: Value) -> Value {
    let clock = FakeClock::new(100.0);
    let bus = create_agent_run_event_bus(AgentRunEventBusOptions {
        run_id: "r".to_owned(),
        parent_run_id: present(&input, "parent").map(|_| text(&input, "parent")),
        clock: Rc::new(clock.clone()),
        ring_capacity: present(&input, "capacity").map(to_number),
    });
    let trace: Trace = Trace::default();
    let board = Rc::new(Board {
        bus: bus.clone(),
        trace: trace.clone(),
        offs: RefCell::default(),
        echoes: Cell::new(0),
        made: Cell::new(0),
    });
    for s in list(&input, "steps") {
        match text(s, "op").as_str() {
            "emit" => {
                let seq = bus.emit(body_of(at(s, "body")));
                say(&trace, format!("emitted {}", n(seq)));
            }
            "add" => board.add(&text(s, "id"), &text(s, "kind")),
            "off" => board.off(&text(s, "id")),
            "since" => {
                let x = bus.since(num(s, "cursor"));
                let seqs: Vec<String> = x.events.iter().map(|e| n(e.base.seq)).collect();
                say(
                    &trace,
                    format!(
                        "since {} {} {}",
                        n(x.from_seq_exclusive),
                        x.truncated,
                        seqs.join(",")
                    ),
                );
            }
            _ => clock.advance(3.0),
        }
    }
    let done = ticking(&trace, 8);
    for line in ["closed", "closed again"] {
        let (closing, trace) = (bus.close(), trace.clone());
        start(async move {
            closing.await;
            say(&trace, line);
        });
    }
    let seq = bus.emit(beat());
    say(&trace, format!("after close {}", n(seq)));
    done.await;
    let seq = bus.emit(beat());
    say(&trace, format!("emitted last {}", n(seq)));
    let log: Vec<Value> = bus
        .log()
        .iter()
        .map(|e| Value::String(event_text(e)))
        .collect();
    obj(vec![
        ("trace", taken(&trace)),
        ("head", bus.head_seq().into()),
        ("log", Value::Array(log)),
    ])
}

async fn sink(input: Value, logged: Rc<Cell<usize>>) -> Value {
    let trace: Trace = Trace::default();
    let gates: Gates = Rc::default();
    let flushes: Vec<String> = list(&input, "flushes")
        .iter()
        .map(|f| f.as_str().unwrap().to_string_lossy())
        .collect();
    let (seen, held, calls) = (trace.clone(), gates.clone(), Cell::new(0usize));
    let sink = create_bounded_sink(BoundedSinkOptions {
        id: "s".to_owned(),
        max_queue: present(&input, "maxQueue").map(to_number),
        flush: Box::new(move |batch| {
            let how = flushes[calls.get() % flushes.len()].clone();
            calls.set(calls.get() + 1);
            let parts: Vec<JsString> = batch.iter().map(|e| event_text(e)).collect();
            say(&seen, joined(&format!("flush {how} "), &parts));
            let task: Task<Result<(), Thrown>> = Task::pending();
            match how.as_str() {
                "throw" => return Err(Thrown("sync no".to_owned())),
                "now" => task.settle(Ok(())),
                "reject" => task.settle(Err(Thrown("later no".to_owned()))),
                "gate" => held.borrow_mut().push_back(task.clone()),
                _ => return Ok(Flushed::Done),
            }
            Ok(Flushed::Pending(task))
        }),
    });
    let release = |gates: &Gates| {
        let gate = gates.borrow_mut().pop_front();
        gate.inspect(|gate| gate.settle(Ok(())));
    };
    let done = ticking(&trace, 40);
    let mut seq = 0.0;
    for s in list(&input, "steps") {
        match text(s, "op").as_str() {
            "deliver" => {
                seq += 1.0;
                let event = Rc::new(AgentEvent {
                    base: sb_contracts::agent_core::events::agent_event::AgentEventBase {
                        run_id: "r".to_owned(),
                        seq,
                        ts: 0.0,
                        parent_run_id: None,
                    },
                    body: body_of(at(s, "body")),
                });
                sink.deliver(&event).unwrap();
                say(&trace, "delivered");
            }
            "tick" => yield_now().await,
            "release" => {
                release(&gates);
                say(&trace, "released");
            }
            _ => {
                let closing = sink.close().unwrap();
                let after = trace.clone();
                start(async move {
                    let _ = closing.await;
                    say(&after, "closed");
                });
                say(&trace, "closing");
            }
        }
    }
    for _ in 0..6 {
        release(&gates);
        set_immediate().await;
    }
    done.await;
    obj(vec![("trace", taken(&trace)), ("logs", log_lines(&logged))])
}

struct SleepClock {
    fake: FakeClock,
    trace: Trace,
}

impl Clock for SleepClock {
    fn now(&self) -> f64 {
        self.fake.now()
    }
    fn set_timer(&self, ms: f64, cb: Box<dyn FnOnce()>) -> TimerHandle {
        say(&self.trace, format!("set {}", n(ms)));
        let trace = self.trace.clone();
        self.fake.set_timer(
            ms,
            Box::new(move || {
                say(&trace, "fire");
                cb();
            }),
        )
    }
    fn clear_timer(&self, handle: TimerHandle) {
        say(&self.trace, "clear");
        self.fake.clear_timer(handle);
    }
}

struct Printer(Trace);

impl LiveSink for Printer {
    fn id(&self) -> &str {
        "s"
    }
    fn deliver(&self, event: &Rc<AgentEvent>) -> Result<(), Thrown> {
        say(&self.0, event_text(event));
        Ok(())
    }
}

async fn sleep(input: Value) -> Value {
    let trace: Trace = Trace::default();
    let fake = FakeClock::new(0.0);
    let clock: Rc<dyn Clock> = Rc::new(SleepClock {
        fake: fake.clone(),
        trace: trace.clone(),
    });
    let bus = create_agent_run_event_bus(AgentRunEventBusOptions {
        run_id: "r".to_owned(),
        parent_run_id: None,
        clock: clock.clone(),
        ring_capacity: None,
    });
    let _ = bus.add_sink(Rc::new(Printer(trace.clone())));
    let token = CancelToken::new();
    let when = text(&input, "token");
    if when == "before" {
        token.cancel(CancelReason::UserCancel);
    }
    let done = ticking(&trace, 12);
    let asleep = start(guarded_sleep(
        bus.clone(),
        clock,
        num(&input, "ms"),
        beat(),
        (when != "none").then(|| token.clone()),
    ));
    let after = trace.clone();
    start(async move {
        asleep.await;
        say(&after, "woke");
    });
    say(&trace, "called");
    fake.advance(num(&input, "at"));
    if when == "during" {
        token.cancel(CancelReason::TaskWinddown);
        say(&trace, "cancelled");
    } else {
        say(&trace, "advanced");
    }
    done.await;
    let check = assert_emitted_since(bus.as_ref(), num(&input, "prior"), "gate \u{e9}")
        .map_or_else(|e| e.to_string(), |()| "ok".to_owned());
    obj(vec![
        ("trace", taken(&trace)),
        ("pending", (fake.pending_timers() as f64).into()),
        ("check", check.into()),
    ])
}

// ─── learning ────────────────────────────────────────────────────────────────

#[derive(Default)]
struct Learned(RefCell<Vec<LearningEvent>>);

impl Emit<LearningEvent> for Learned {
    fn emit(&self, event: &LearningEvent) {
        self.0.borrow_mut().push(event.clone());
    }
}

fn payload(event: &LearningEvent) -> Value {
    let LearningEvent::ToolResult(r) = event else {
        panic!("not a tool result");
    };
    let mut fields = vec![
        ("sessionId", r.session_id.as_str().into()),
        ("toolName", r.tool_name.as_str().into()),
        ("input", Value::Object(r.input.clone())),
        ("output", Value::String(r.output.clone())),
        ("success", r.success.into()),
    ];
    if let Some(d) = &r.error_details {
        let mut details = vec![("category", Value::from(d.category.as_str()))];
        details.push(("message", Value::String(d.message.clone())));
        fields.push(("errorDetails", obj(details)));
    }
    // `Date.now` is pinned in the recording.
    assert!(r.timestamp > 0.0);
    fields.push(("timestamp", 1_800_000_000_000.0.into()));
    obj(vec![
        ("event", "tool:result".into()),
        ("payload", obj(fields)),
    ])
}

fn bridge(input: &Value) -> Value {
    let learned = Rc::new(Learned::default());
    let sink = create_learning_bridge_sink("session", learned.clone());
    let finished = EmittableEvent::ToolFinished {
        tool_name: "edit".to_owned(),
        tool_call_id: "c".to_owned(),
        success: flag(input, "success"),
        error_category: present(input, "category").map(|_| text(input, "category")),
        touched_files: None,
    };
    for body in [beat(), finished] {
        sink.deliver(&Rc::new(AgentEvent {
            base: Default::default(),
            body,
        }))
        .unwrap();
    }
    let emitted: Vec<Value> = learned.0.borrow().iter().map(payload).collect();
    Value::Array(emitted)
}

// ─── the control plane ───────────────────────────────────────────────────────

struct Parent {
    trace: Trace,
    remaining: f64,
}

impl RunClockView for Parent {
    fn now(&self) -> f64 {
        0.0
    }
    fn remaining_task_ms(&self) -> f64 {
        say(&self.trace, "parent?");
        self.remaining
    }
}

struct Io(Trace);

impl IOStrategy for Io {
    fn mode(&self) -> RunnerMode {
        RunnerMode::Background
    }
    fn on_event(&self, event: ProgressInput) -> Result<(), Thrown> {
        let ProgressInput::Event(event) = event else {
            panic!("not an event");
        };
        let mut line = JsString::from("io ");
        line.push(&event_text(&event));
        say(&self.0, line);
        Ok(())
    }
    fn deliver_final(&self, _text: &JsString, _state: &AgentState) -> Result<(), Thrown> {
        Ok(())
    }
    fn external_signal(&self) -> AbortSignal {
        sb_rt::AbortController::default().signal().clone()
    }
}

struct Feed(Trace);

impl Emit<LearningEvent> for Feed {
    fn emit(&self, event: &LearningEvent) {
        let LearningEvent::ToolResult(r) = event else {
            panic!("not a tool result");
        };
        say(
            &self.0,
            format!("tool:result {} {}", r.session_id, r.success),
        );
    }
}

async fn plane(input: Value) -> Value {
    let trace: Trace = Trace::default();
    let clock = FakeClock::new(10.0);
    let health = trace.clone();
    let plane = create_control_plane(ControlPlaneDeps {
        clock: Rc::new(clock.clone()),
        seed: seed_of(at(&input, "seed")),
        create_health_core: Box::new(move || {
            say(&health, "health");
            Rc::new(IterationHealthCoreAdapter::new(
                Rc::new(IterationHealthTracker::new()),
                "p",
            ))
        }),
        learning: flag(&input, "learning")
            .then(|| Rc::new(Feed(trace.clone())) as Rc<dyn Emit<LearningEvent>>),
        ring_capacity: present(&input, "capacity").map(to_number),
    });
    let parent_budget = create_budget(f64::INFINITY, 5.0, None);
    let run = plane.open_run(
        mode(&text(&input, "mode")),
        present(&input, "parent").map(|p| {
            Rc::new(Parent {
                trace: trace.clone(),
                remaining: to_number(p),
            }) as Rc<dyn RunClockView>
        }),
        present(&input, "child").map(|c| ChildBudget {
            slice: BudgetSlice {
                output_tokens: num(c, "outputTokens"),
                cost_usd: num(c, "costUsd"),
            },
            parent: parent_budget.clone(),
        }),
    );
    run.budget.debit(TokenUsage {
        input_tokens: 1.0,
        output_tokens: 4.0,
        cost_usd: Some(0.25),
    });
    let state = [
        n(run.clock.remaining_task_ms()),
        budget_text(&run.budget),
        budget_text(&parent_budget),
        clock.pending_timers().to_string(),
    ]
    .join(" | ");
    let parent_run = present(&input, "parentRun").map(|_| text(&input, "parentRun"));
    let bus = plane.open_bus("run", Rc::new(Io(trace.clone())), parent_run.as_deref());
    for body in list(&input, "bodies") {
        bus.emit(body_of(body));
    }
    bus.close().await;
    say(&trace, "closed");
    obj(vec![
        ("state", state.into()),
        ("trace", taken(&trace)),
        ("log", (bus.log().len() as f64).into()),
    ])
}

// ─── the engine's helpers ────────────────────────────────────────────────────

fn phase(name: &str) -> AgentPhase {
    [
        AgentPhase::Planning,
        AgentPhase::Executing,
        AgentPhase::Reflecting,
        AgentPhase::Replanning,
        AgentPhase::Complete,
        AgentPhase::Failed,
    ]
    .into_iter()
    .find(|p| p.as_str() == name)
    .unwrap()
}

fn split(input: &Value) -> Value {
    let calls: Vec<ToolCall> = list(input, "calls")
        .iter()
        .map(|c| ToolCall {
            id: text(c, "id").into(),
            name: text(c, "name").into(),
            input: Default::default(),
            provider_metadata: None,
        })
        .collect();
    let refused: Vec<String> = list(input, "refused")
        .iter()
        .map(|r| r.as_str().unwrap().to_string_lossy())
        .collect();
    let phase = phase(&text(input, "phase"));
    let asked = RefCell::new(Vec::<Value>::new());
    let refuses = |name: &str, _: AgentPhase| {
        asked.borrow_mut().push(name.into());
        refused.iter().any(|r| r == name)
    };
    let x = split_calls_by_phase(&calls, phase, &refuses);
    let all = all_calls_run(&calls);
    let names: Vec<String> = calls.iter().map(|c| c.name.to_string()).collect();
    let runnable: Vec<Value> = x
        .runnable
        .iter()
        .map(|t| format!("{}{}", t.id.as_str().unwrap().to_string_lossy(), t.name).into())
        .collect();
    let refusals: Vec<Value> = x
        .refusals
        .iter()
        .map(|v| {
            let mut line = JsString::from(format!(
                "{} {} {} ",
                v.tool_call_id.as_str().unwrap().to_string_lossy(),
                v.tool_call_id.as_str().unwrap().to_string_lossy(),
                v.is_error.unwrap()
            ));
            line.push(&v.content);
            Value::String(line)
        })
        .collect();
    let names = tool_names_runnable_in(&names, phase, &refuses);
    obj(vec![
        ("runnable", Value::Array(runnable)),
        ("refusals", Value::Array(refusals)),
        ("names", names.into()),
        ("asked", Value::Array(asked.borrow().clone())),
        (
            "all",
            ((all.runnable.len() + all.refusals.len()) as f64).into(),
        ),
    ])
}

fn owner(input: &Value) -> Value {
    let user = present(input, "userId").map(|_| text(input, "userId"));
    let owner = present(input, "owner").map(|o| InstinctOwner {
        user_id: present(o, "userId").map(|_| text(o, "userId")),
    });
    instinct_user_id_of(user.as_deref(), owner.as_ref())
        .unwrap_or("-")
        .into()
}

fn run_op(case: &Case, logged: &Rc<Cell<usize>>) -> Outcome {
    let input = &case.input;
    let owned = input.clone();
    Outcome::ok(match case.op.as_str() {
        "verdict" => verdict(input),
        "policy" => policy(input),
        "clock" => clock(input),
        "budget" => budget(input),
        "debit" => debit(input, logged),
        "health" => health(input),
        "classify" => classify(input),
        "binding" => binding(input),
        "registry" => registry(input),
        "blocked" => blocked(input),
        "tool-error" => tool_error(input),
        "guard" => run_case(guard(owned)),
        "bus" => run_case(bus(owned)),
        "sink" => run_case(sink(owned, logged.clone())),
        "sleep" => run_case(sleep(owned)),
        "bridge" => bridge(input),
        "plane" => run_case(plane(owned)),
        "notice" => build_phase_write_notice(phase(&text(input, "phase")))
            .unwrap_or_else(|| "-".to_owned())
            .into(),
        "split" => split(input),
        "scope" => {
            let run = present(input, "run").map(|_| text(input, "run"));
            instinct_scope_key("chat", run.as_deref()).into()
        }
        "owner" => owner(input),
        other => panic!("unknown op {other}"),
    })
}

#[test]
fn the_recorded_cases_replay_equal() {
    let logs = sb_replay::TempDir::new().unwrap();
    sb_log::create_logger("debug", &format!("{}/krn1.log", logs.path())).unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-kernel/W5-KRN1");
    for name in ["cases.json", "heldout.json"] {
        let path = fixtures.join(name);
        // Each file was recorded in a process of its own: a thread of its own starts the
        // cost model's warn-once set afresh.
        std::thread::spawn(move || {
            let logged = Rc::new(Cell::new(sb_log::get_log_ring_buffer().len()));
            assert_replay(&path, |case| run_op(case, &logged));
        })
        .join()
        .unwrap();
    }
}
