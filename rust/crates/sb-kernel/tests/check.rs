//! Replays the cases recorded from the TypeScript original by
//! `rust/fixtures/sb-kernel/W5-KRN1/check.ts`: callbacks that call back in, budgets that follow
//! awaits, closes and revives that settle later, and text and numbers at the edges.
#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::Path;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::events::agent_event::{
    AgentEvent, AgentEventBase, EmittableEvent, HeartbeatSource, ModelDeltaChannel,
};
use sb_contracts::agents::agent_state::StepResult;
use sb_js::JsString;
use sb_js::json::Value;
use sb_js::number::number_to_string;
use sb_kernel::agent_core::control::budget_scope::*;
use sb_kernel::agent_core::control::*;
use sb_kernel::agent_core::engine::instinct_scope::instinct_scope_key;
use sb_kernel::agent_core::events::bounded_sink::*;
use sb_kernel::agent_core::events::event_bus::*;
use sb_kernel::agent_core::events::heartbeat_guard::guarded_sleep;
use sb_kernel::agents::failure_classifier::classify_failure;
use sb_kernel::agents::iteration_health_tracker::*;
use sb_replay::{Outcome, assert_replay, to_number};
use sb_rt::{Task, Thrown, all, set_immediate, start, yield_now};

type Trace = Rc<RefCell<Vec<Value>>>;
type Done = Result<(), Thrown>;

fn say(trace: &Trace, line: impl Into<Value>) {
    trace.borrow_mut().push(line.into());
}

fn taken(trace: &Trace) -> Value {
    Value::Array(trace.borrow().clone())
}

fn n(value: f64) -> String {
    number_to_string(value)
}

fn at<'a>(v: &'a Value, key: &str) -> &'a Value {
    v.get(key).unwrap()
}

fn num(v: &Value, key: &str) -> f64 {
    to_number(at(v, key))
}

fn js(v: &Value, key: &str) -> JsString {
    at(v, key).as_str().unwrap().clone()
}

fn text(v: &Value, key: &str) -> String {
    js(v, key).to_string_lossy()
}

fn list(v: &Value, key: &str) -> Vec<Value> {
    at(v, key).as_array().unwrap().to_vec()
}

fn lines(lines: Vec<String>) -> Value {
    Value::Array(lines.into_iter().map(Value::from).collect())
}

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

async fn ticks(count: f64) {
    for _ in 0..count as u32 {
        yield_now().await;
    }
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

fn reason_text(token: &CancelToken) -> String {
    token.reason().map_or("-".to_owned(), |r| r.describe())
}

// ─── the run clock ───────────────────────────────────────────────────────────

struct Reentrant {
    trace: Trace,
    fake: FakeClock,
    run: Rc<dyn RunClock>,
    calls: RefCell<Vec<Rc<dyn CallScope>>>,
}

impl Reentrant {
    fn enter(self: &Rc<Self>, act: &str, first: f64, stall: f64, hard: f64) {
        if self.calls.borrow().len() >= 10 {
            return;
        }
        let scope = self.run.enter_call(CallLimits {
            first_response_ms: first,
            stall_ms: stall,
            hard_ms: hard,
        });
        self.calls.borrow_mut().push(scope.clone());
        let number = self.calls.borrow().len();
        say(&self.trace, format!("entered {number}"));
        let (me, act) = (self.clone(), act.to_owned());
        let _ = scope.token().on_abort(move |r| {
            let now = n(me.fake.now());
            say(&me.trace, format!("{number} {} {now}", r.describe()));
            me.act(&act, number);
            say(&me.trace, format!("{number} heard"));
            Ok(())
        });
    }

    fn act(self: &Rc<Self>, what: &str, number: usize) {
        let call = number
            .checked_sub(1)
            .and_then(|i| self.calls.borrow().get(i).cloned());
        match (what, call) {
            ("leave", Some(call)) => call.leave(),
            ("touch", Some(call)) => call.touch(),
            ("first", Some(call)) => call.first_token_seen(),
            ("enter", _) => self.enter("leave", 100.0, 50.0, 400.0),
            ("dispose", _) => self.run.dispose(),
            ("cancel", _) => self.run.task_token().cancel(CancelReason::UserCancel),
            ("leave-enter", call) => {
                if let Some(call) = call {
                    call.leave();
                }
                self.enter("none", 200.0, 50.0, 400.0);
            }
            _ => {}
        }
    }
}

fn clock(input: &Value) -> Value {
    let fake = FakeClock::new(50.0);
    let policy = RunBudgetPolicy {
        mode: RunMode::Delegate,
        task_hard_ms: num(input, "hard"),
        task_inactivity_ms: num(input, "inactivity"),
        call_first_response_ms: 1.0,
        call_stall_ms: 1.0,
        call_hard_ms: 1.0,
        output_token_cap: 1.0,
        cost_cap_usd: 1.0,
    };
    let board = Rc::new(Reentrant {
        trace: Trace::default(),
        fake: fake.clone(),
        run: open_run_clock(Rc::new(fake.clone()), &policy),
        calls: RefCell::default(),
    });
    let (me, on_task) = (board.clone(), text(input, "onTask"));
    let _ = board.run.task_token().on_abort(move |r| {
        say(&me.trace, format!("task {}", r.describe()));
        let last = me.calls.borrow().len();
        me.act(&on_task, last);
        Ok(())
    });
    for s in list(input, "steps") {
        let op = text(&s, "op");
        match op.as_str() {
            "enter" => board.enter(
                &text(&s, "act"),
                num(&s, "first"),
                num(&s, "stall"),
                num(&s, "hard"),
            ),
            "advance" => fake.advance(num(&s, "ms")),
            op => {
                let last = board.calls.borrow().len();
                board.act(op, last);
            }
        }
        let run = &board.run;
        let reasons: Vec<String> = board
            .calls
            .borrow()
            .iter()
            .map(|c| reason_text(&c.token()))
            .collect();
        say(
            &board.trace,
            format!(
                "= {op} {} {} {} {} {} {}",
                n(run.view().remaining_task_ms()),
                n(run.accumulated_silent_ms()),
                run.silence_ceiling_exceeded(),
                run.hard_task_expired(),
                fake.pending_timers(),
                reasons.join(";")
            ),
        );
    }
    taken(&board.trace)
}

// ─── the bounded sink ────────────────────────────────────────────────────────

fn cap() -> String {
    run_budget().map_or("-".to_owned(), |b| n(b.output_token_cap()))
}

struct Board {
    trace: Trace,
    gates: RefCell<VecDeque<Task<Done>>>,
    flushes: Vec<Value>,
    calls: Cell<usize>,
    inner: Cell<u32>,
    seq: Cell<f64>,
    sink: RefCell<Option<Rc<dyn LiveSink>>>,
}

impl Board {
    fn deliver(&self, kind: &str, text: JsString) {
        let body = match kind {
            "beat" => heartbeat(),
            "answer" => EmittableEvent::ModelDelta {
                channel: ModelDeltaChannel::Answer,
                text,
            },
            _ => EmittableEvent::ModelDelta {
                channel: ModelDeltaChannel::Reasoning,
                text,
            },
        };
        self.seq.set(self.seq.get() + 1.0);
        let base = AgentEventBase {
            run_id: "r".to_owned(),
            seq: self.seq.get(),
            ts: 0.0,
            parent_run_id: None,
        };
        let sink = self.sink.borrow().clone().unwrap();
        sink.deliver(&Rc::new(AgentEvent { base, body })).unwrap();
    }

    fn close(&self) {
        let sink = self.sink.borrow().clone().unwrap();
        let (closing, trace) = (sink.close().unwrap(), self.trace.clone());
        start(async move {
            let _ = closing.await;
            say(&trace, "closed");
        });
    }

    fn release(&self) {
        let gate = self.gates.borrow_mut().pop_front();
        if let Some(gate) = gate {
            gate.settle(Ok(()));
        }
    }

    fn flush(&self, batch: &[Rc<AgentEvent>]) -> Result<Flushed, Thrown> {
        let how = self.flushes[self.calls.get() % 5].as_str().unwrap();
        let how = how.to_string_lossy();
        self.calls.set(self.calls.get() + 1);
        let mut line = JsString::from(format!("flush {how} in {}: ", cap()));
        for (i, event) in batch.iter().enumerate() {
            let comma = if i == 0 { "" } else { "," };
            line.push(&JsString::from(format!("{comma}{}", n(event.base.seq))));
            if let EmittableEvent::ModelDelta { text, .. } = &event.body {
                line.push(text);
            }
        }
        say(&self.trace, line);
        if how == "throw" {
            return Err(Thrown("no".to_owned()));
        }
        if how.starts_with("deliver") {
            self.inner.set(self.inner.get() + 1);
            if self.inner.get() <= 6 {
                self.deliver("answer", "i".into());
                self.deliver("beat", JsString::new());
                self.deliver("beat", JsString::new());
            }
        }
        if how.starts_with("close") {
            self.close();
        }
        say(&self.trace, "flushed");
        if how.ends_with("gate") {
            let gate: Task<Done> = Task::pending();
            self.gates.borrow_mut().push_back(gate.clone());
            return Ok(Flushed::Pending(gate));
        }
        Ok(Flushed::Done)
    }
}

async fn sink(input: Value) -> Value {
    let board = Rc::new(Board {
        trace: Trace::default(),
        gates: RefCell::default(),
        flushes: list(&input, "flushes"),
        calls: Cell::new(0),
        inner: Cell::new(0),
        seq: Cell::new(0.0),
        sink: RefCell::default(),
    });
    let flushing = board.clone();
    let made = create_bounded_sink(BoundedSinkOptions {
        id: "s".to_owned(),
        max_queue: Some(num(&input, "maxQueue")),
        flush: Box::new(move |batch| flushing.flush(batch)),
    });
    board.sink.replace(Some(made));
    let done = ticking(&board.trace, 30);
    for s in list(&input, "steps") {
        match text(&s, "op").as_str() {
            "deliver" => {
                let deliver = || board.deliver(&text(&s, "kind"), js(&s, "text"));
                match at(&s, "budget") {
                    Value::Null => deliver(),
                    cap => with_run_budget(Some(create_budget(to_number(cap), 1.0, None)), deliver),
                }
                say(&board.trace, "delivered");
            }
            "tick" => yield_now().await,
            "release" => board.release(),
            _ => board.close(),
        }
    }
    for _ in 0..8 {
        board.release();
        set_immediate().await;
    }
    done.await;
    taken(&board.trace)
}

// ─── closing a bus ───────────────────────────────────────────────────────────

fn heartbeat() -> EmittableEvent {
    EmittableEvent::Heartbeat {
        source: HeartbeatSource::LoopYield,
    }
}

struct Closing {
    id: String,
    index: String,
    how: String,
    ticks: f64,
    trace: Trace,
    bus: Rc<dyn AgentRunEventBus>,
}

impl LiveSink for Closing {
    fn id(&self) -> &str {
        &self.id
    }
    fn deliver(&self, event: &Rc<AgentEvent>) -> Done {
        if self.id != "late" {
            let line = format!("{} got {}", self.index, n(event.base.seq));
            say(&self.trace, line);
        }
        Ok(())
    }
    fn close(&self) -> Option<Task<Done>> {
        if self.id == "late" {
            say(&self.trace, "late closing");
            return None;
        }
        if self.how == "none" {
            return None;
        }
        let seq = n(self.bus.emit(heartbeat()));
        say(&self.trace, format!("{} closing {seq}", self.index));
        if self.how == "void" {
            return None;
        }
        let (trace, index, how, count) = (
            self.trace.clone(),
            self.index.clone(),
            self.how.clone(),
            self.ticks,
        );
        Some(start(async move {
            if how != "now" {
                start(ticks(count)).await;
            }
            say(&trace, format!("{index} done"));
            if how == "reject" {
                return Err(Thrown("no".to_owned()));
            }
            Ok(())
        }))
    }
}

async fn close(input: Value) -> Value {
    let trace = Trace::default();
    let bus = create_agent_run_event_bus(AgentRunEventBusOptions {
        run_id: "r".to_owned(),
        parent_run_id: None,
        clock: Rc::new(FakeClock::new(0.0)),
        ring_capacity: None,
    });
    let closing = |id: String, index: usize, how: String, ticks: f64| {
        Rc::new(Closing {
            id,
            index: index.to_string(),
            how,
            ticks,
            trace: trace.clone(),
            bus: bus.clone(),
        })
    };
    let offs: Vec<Box<dyn Fn()>> = list(&input, "sinks")
        .iter()
        .enumerate()
        .map(|(i, s)| bus.add_sink(closing(format!("s{i}"), i, text(s, "how"), num(s, "ticks"))))
        .collect();
    bus.emit(heartbeat());
    let done = ticking(&trace, 14);
    let shut = |line: &'static str| {
        let (closed, trace) = (bus.close(), trace.clone());
        start(async move {
            closed.await;
            say(&trace, line);
        });
    };
    shut("closed");
    say(&trace, "called");
    start(ticks(num(&input, "at"))).await;
    match text(&input, "during").as_str() {
        "emit" => {
            let seq = n(bus.emit(heartbeat()));
            say(&trace, format!("emitted {seq}"));
        }
        "add" => {
            let _ = bus.add_sink(closing("late".to_owned(), 0, String::new(), 0.0));
        }
        "off" => {
            if let Some(off) = offs.first() {
                off();
            }
        }
        _ => shut("closed again"),
    }
    done.await;
    taken(&trace)
}

// ─── two guarded calls on one capability ─────────────────────────────────────

#[derive(Clone)]
enum Threw {
    Error(AppError),
    Text(JsString),
}

impl ToolThrown for Threw {
    fn error_text(&self) -> JsString {
        match self {
            Self::Error(error) => error.error_text(),
            Self::Text(text) => text.error_text(),
        }
    }
}

struct Adapter {
    trace: Trace,
    number: usize,
    answer: String,
    ticks: f64,
}

impl CapabilityAdapter for Adapter {
    fn capability_id(&self) -> &str {
        "cap"
    }
    fn revive(&self) -> Task<Result<bool, AppError>> {
        let (trace, number) = (self.trace.clone(), self.number);
        let (answer, count) = (self.answer.clone(), self.ticks);
        start(async move {
            say(&trace, format!("{number} revive"));
            start(ticks(count)).await;
            if answer == "reject" {
                return Err(AppError::new("no"));
            }
            Ok(answer == "true")
        })
    }
}

fn state(reg: &CapabilityRegistry) -> String {
    let s = reg.get_state("cap").unwrap();
    format!(
        "{} {} {} {}",
        s.status.as_str(),
        n(s.consecutive_failures),
        n(s.cooldown_until),
        n(s.down_episodes)
    )
}

fn begin(trace: &Trace, reg: &Rc<CapabilityRegistry>, s: Value, number: usize) {
    let (guarded, held, call) = (trace.clone(), reg.clone(), s);
    let result = start(async move {
        let adapter = Adapter {
            trace: guarded.clone(),
            number,
            answer: text(&call, "adapter"),
            ticks: num(&call, "revive"),
        };
        let beat = || say(&guarded, format!("{number} beat {}", state(&held)));
        let (how, count, message) = (
            text(&call, "run"),
            num(&call, "ticks"),
            js(&call, "message"),
        );
        let (ran, seen) = (guarded.clone(), held.clone());
        guard_execute(GuardExecuteParams {
            registry: &held,
            capability_id: "cap",
            adapter: (adapter.answer != "none").then_some(&adapter as &dyn CapabilityAdapter),
            emit_heartbeat: Some(&beat),
            run: Box::new(move || {
                start(async move {
                    say(&ran, format!("{number} run {}", state(&seen)));
                    start(ticks(count)).await;
                    match how.as_str() {
                        "error" => Err(Threw::Error(AppError {
                            name: "TypeError".to_owned(),
                            ..AppError::new(message.to_string_lossy())
                        })),
                        "string" => Err(Threw::Text(message)),
                        _ => Ok(number),
                    }
                })
            }),
            cancel_reason: None,
        })
        .await
    });
    let (trace, reg) = (trace.clone(), reg.clone());
    start(async move {
        let mut line = JsString::from(format!("{number} "));
        match result.await {
            Ok(GuardExecuteResult::Ok(value)) => {
                assert_eq!(value, number);
                line.push(&"ok".into());
            }
            Ok(GuardExecuteResult::Blocked(blocked)) => {
                line.push(&"blocked ".into());
                line.push(&blocked.reason);
            }
            Err(threw) => {
                line.push(&"threw ".into());
                line.push(&match threw {
                    Threw::Error(error) => error.message.into(),
                    Threw::Text(text) => text,
                });
            }
        }
        line.push(&format!(" {}", state(&reg)).into());
        say(&trace, line);
    });
}

async fn guard(input: Value) -> Value {
    let trace = Trace::default();
    let clock = FakeClock::new(0.0);
    let reg = Rc::new(CapabilityRegistry::new(
        Rc::new(clock.clone()),
        DEFAULT_CAPABILITY_CONFIG,
    ));
    for _ in 0..num(&input, "failures") as u32 {
        reg.record_failure("cap", &"seed".into());
    }
    clock.advance(num(&input, "cool"));
    let done = ticking(&trace, 24);
    let mut calls = list(&input, "calls").into_iter();
    begin(&trace, &reg, calls.next().unwrap(), 1);
    start(ticks(num(&input, "gap"))).await;
    begin(&trace, &reg, calls.next().unwrap(), 2);
    done.await;
    sb_replay::object([
        ("trace", taken(&trace)),
        (
            "error",
            Value::String(reg.get_state("cap").unwrap().last_error),
        ),
    ])
}

fn transport(input: &Value) -> Value {
    let message = js(input, "message");
    let error = AppError::new(message.to_string_lossy());
    lines(vec![
        classify_tool_error(&message, None).as_str().to_owned(),
        classify_tool_error(&error, None).as_str().to_owned(),
    ])
}

// ─── the run's budget along a chain of awaits ────────────────────────────────

async fn chain(trace: Trace, name: &'static str) -> String {
    let say = move |what: &str| say(&trace, format!("{name}{what} {}", cap()));
    say("0");
    yield_now().await;
    say("1");
    let detached = say.clone();
    start(async move {
        start(ticks(4.0)).await;
        detached(" detached");
        set_immediate().await;
        detached(" detached later");
    });
    let hidden = say.clone();
    start(with_run_budget_async(None, async move {
        hidden(" null");
        yield_now().await;
        hidden(" null later");
    }))
    .await;
    say("2");
    if let Some(budget) = run_budget() {
        budget.debit(TokenUsage {
            input_tokens: 1.0,
            output_tokens: 1.0,
            cost_usd: Some(0.25),
        });
    }
    set_immediate().await;
    say("3");
    name.to_owned()
}

struct Beats(Trace);

impl LiveSink for Beats {
    fn id(&self) -> &str {
        "s"
    }
    fn deliver(&self, _event: &Rc<AgentEvent>) -> Done {
        say(&self.0, format!("beat {}", cap()));
        Ok(())
    }
}

async fn chains() -> Value {
    let trace = Trace::default();
    let (a, b) = (create_budget(1.0, 1.0, None), create_budget(2.0, 1.0, None));
    let both = vec![
        start(with_run_budget_async(
            Some(a.clone()),
            chain(trace.clone(), "a"),
        )),
        start(with_run_budget_async(
            Some(b.clone()),
            chain(trace.clone(), "b"),
        )),
    ];
    say(&trace, format!("outside {}", cap()));
    for name in all(both).await {
        say(&trace, name);
    }
    say(&trace, format!("after {}", cap()));
    let clock: Rc<dyn Clock> = Rc::new(FakeClock::new(0.0));
    let token = CancelToken::new();
    let bus = create_agent_run_event_bus(AgentRunEventBusOptions {
        run_id: "r".to_owned(),
        parent_run_id: None,
        clock: clock.clone(),
        ring_capacity: None,
    });
    let _ = bus.add_sink(Rc::new(Beats(trace.clone())));
    let (woke, cancel) = (trace.clone(), token.clone());
    let asleep = start(with_run_budget_async(Some(a.clone()), async move {
        start(guarded_sleep(bus, clock, 10.0, heartbeat(), Some(cancel))).await;
        say(&woke, format!("woke {}", cap()));
    }));
    with_run_budget(Some(b.clone()), || token.cancel(CancelReason::UserCancel));
    asleep.await;
    say(
        &trace,
        format!(
            "{} {} {}",
            n(a.remaining_cost_usd()),
            n(b.remaining_cost_usd()),
            n(a.spent_output_tokens())
        ),
    );
    taken(&trace)
}

// ─── text and numbers ────────────────────────────────────────────────────────

fn summary(input: &Value) -> Value {
    let tracker = IterationHealthTracker::new();
    let mut last = "-".to_owned();
    for s in text(input, "steps").chars() {
        if s == 'S' {
            tracker.record_success();
            continue;
        }
        let action = tracker.record_failure("p");
        last = match &action {
            FailureAction::Abort { reason } => reason.clone(),
            FailureAction::Retry { backoff_ms } | FailureAction::AskUser { backoff_ms } => {
                format!("{} {}", action.kind(), n(*backoff_ms))
            }
        };
    }
    lines(vec![
        last,
        tracker.build_health_summary().unwrap_or("-".to_owned()),
    ])
}

fn numbers(input: &Value) -> Value {
    let resolved = resolve_run_budget_policy(
        RunMode::Interactive,
        &PolicySeed {
            stream_initial_timeout_ms: num(input, "streamInitialTimeoutMs"),
            stream_stall_timeout_ms: num(input, "streamStallTimeoutMs"),
            provider_first_response_ms: num(input, "providerFirstResponseMs"),
            task_inactivity_ms: num(input, "taskInactivityMs"),
            min_inactivity_over_stream_ratio: num(input, "minInactivityOverStreamRatio"),
            output_token_cap: num(input, "outputTokenCap"),
            cost_cap_usd: num(input, "costCapUsd"),
            task_hard_ms: None,
        },
    );
    let p = resolved.policy;
    let mut out = resolved.warnings;
    for x in [
        p.task_hard_ms,
        p.task_inactivity_ms,
        p.call_first_response_ms,
        p.call_stall_ms,
        p.call_hard_ms,
        p.output_token_cap,
    ] {
        out.push(if x == 0.0 && x.is_sign_negative() {
            "-0".to_owned()
        } else {
            n(x)
        });
    }
    lines(out)
}

fn failure(input: &Value) -> Value {
    let step = StepResult {
        tool_name: "t".to_owned(),
        success: false,
        summary: js(input, "summary"),
        timestamp: 0.0,
        error_category: None,
        input_signature: None,
        target_path: None,
        command: None,
    };
    classify_failure(&step).r#type.as_str().into()
}

#[test]
fn the_checked_cases_replay_equal() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-kernel/W5-KRN1/check.json");
    assert_replay(&path, |case| {
        let input = &case.input;
        Outcome::ok(match case.op.as_str() {
            "clock" => clock(input),
            "sink" => run_case(sink(input.clone())),
            "close" => run_case(close(input.clone())),
            "guard" => run_case(guard(input.clone())),
            "transport" => transport(input),
            "chains" => run_case(chains()),
            "summary" => summary(input),
            "numbers" => numbers(input),
            "failure" => failure(input),
            "trim" => instinct_scope_key("chat", Some(&text(input, "run"))).into(),
            op => panic!("unknown op {op}"),
        })
    });
}
