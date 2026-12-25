//! `agent-core/events/event-bus.test.ts`.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::agent_core::events::agent_event::{
    AgentEvent, AgentEventBase, EmittableEvent, HeartbeatSource, ModelDeltaChannel,
    is_visible_content,
};
use sb_contracts::agents::agent_state::AgentPhase;
use sb_contracts::core::event_bus::LearningEvent;
use sb_js::JsString;
use sb_kernel::agent_core::control::*;
use sb_kernel::agent_core::events::bounded_sink::*;
use sb_kernel::agent_core::events::event_bus::*;
use sb_kernel::agent_core::events::heartbeat_guard::*;
use sb_kernel::agent_core::events::learning_bridge::create_learning_bridge_sink;
use sb_rt::{Emit, Task, Thrown, set_immediate, start, yield_now};

fn run(body: impl Future<Output = ()> + 'static) {
    let done = Rc::new(Cell::new(false));
    let finished = done.clone();
    sb_rt::run(async move {
        body.await;
        finished.set(true);
    })
    .unwrap();
    assert!(done.get(), "the case never finished");
}

fn bus_at(
    start: f64,
    run_id: &str,
    parent_run_id: Option<&str>,
    ring_capacity: Option<f64>,
) -> (FakeClock, Rc<dyn AgentRunEventBus>) {
    let clock = FakeClock::new(start);
    let bus = create_agent_run_event_bus(AgentRunEventBusOptions {
        run_id: run_id.to_owned(),
        parent_run_id: parent_run_id.map(str::to_owned),
        clock: Rc::new(clock.clone()),
        ring_capacity,
    });
    (clock, bus)
}

fn plain_bus() -> (FakeClock, Rc<dyn AgentRunEventBus>) {
    bus_at(0.0, "r", None, None)
}

fn heartbeat() -> EmittableEvent {
    EmittableEvent::Heartbeat {
        source: HeartbeatSource::LoopYield,
    }
}

fn run_started(prompt: &str, mode: &str) -> EmittableEvent {
    EmittableEvent::RunStarted {
        prompt: prompt.into(),
        mode: mode.to_owned(),
    }
}

fn epoch(epoch: f64) -> EmittableEvent {
    EmittableEvent::EpochRolled { epoch }
}

fn delta(channel: ModelDeltaChannel, text: &str) -> EmittableEvent {
    EmittableEvent::ModelDelta {
        channel,
        text: text.into(),
    }
}

fn event(seq: f64, body: EmittableEvent) -> Rc<AgentEvent> {
    Rc::new(AgentEvent {
        base: AgentEventBase {
            run_id: "r".to_owned(),
            seq,
            ts: 0.0,
            parent_run_id: None,
        },
        body,
    })
}

fn seqs(events: &[Rc<AgentEvent>]) -> Vec<f64> {
    events.iter().map(|e| e.base.seq).collect()
}

type Seen = Rc<RefCell<Vec<Rc<AgentEvent>>>>;

struct Sink {
    id: &'static str,
    seen: Seen,
    throws: bool,
    closed: Rc<Cell<u32>>,
}

impl Sink {
    fn new(id: &'static str) -> Self {
        Self {
            id,
            seen: Seen::default(),
            throws: false,
            closed: Rc::default(),
        }
    }
}

impl LiveSink for Sink {
    fn id(&self) -> &str {
        self.id
    }
    fn deliver(&self, e: &Rc<AgentEvent>) -> Result<(), Thrown> {
        if self.throws {
            return Err(Thrown("sink boom".to_owned()));
        }
        self.seen.borrow_mut().push(e.clone());
        Ok(())
    }
    fn close(&self) -> Option<Task<Result<(), Thrown>>> {
        self.closed.set(self.closed.get() + 1);
        None
    }
}

// ── seq + envelope ──────────────────────────────────────────────────────────

#[test]
fn stamps_gap_free_seq_run_id_ts_and_parent_run_id_on_emit() {
    let (clock, bus) = bus_at(1000.0, "run-1", Some("parent-1"), None);
    let s1 = bus.emit(run_started("hi", "interactive"));
    clock.advance(5.0);
    let s2 = bus.emit(heartbeat());
    assert_eq!((s1, s2), (1.0, 2.0));
    assert_eq!(bus.head_seq(), 2.0);
    let log = bus.log();
    assert_eq!(log.len(), 2);
    assert_eq!(log[0].base.run_id, "run-1");
    assert_eq!(log[0].base.parent_run_id.as_deref(), Some("parent-1"));
    assert_eq!((log[0].base.seq, log[0].base.ts), (1.0, 1000.0));
    assert_eq!((log[1].base.seq, log[1].base.ts), (2.0, 1005.0));
    assert_eq!(log[1].body.event_type(), "heartbeat");
}

/// An `EmittableEvent` has no envelope fields, so a caller cannot supply them at all.
#[test]
fn the_bus_owns_the_envelope() {
    let (_, bus) = bus_at(42.0, "run-x", None, None);
    bus.emit(heartbeat());
    let log = bus.log();
    assert_eq!(
        (log[0].base.seq, log[0].base.ts, log[0].base.run_id.as_str()),
        (1.0, 42.0, "run-x")
    );
}

#[test]
fn drops_emits_after_close() {
    run(async {
        let (_, bus) = plain_bus();
        bus.emit(heartbeat());
        bus.close().await;
        assert_eq!(bus.emit(heartbeat()), 1.0);
        assert_eq!(bus.log().len(), 1);
    });
}

#[test]
fn fans_out_to_live_sinks_and_a_throwing_sink_never_breaks_emit() {
    let (_, bus) = plain_bus();
    let good = Sink::new("good");
    let seen = good.seen.clone();
    let _ = bus.add_sink(Rc::new(Sink {
        throws: true,
        ..Sink::new("throws")
    }));
    let _ = bus.add_sink(Rc::new(good));
    bus.emit(EmittableEvent::StepStarted {
        step: 0.0,
        phase: AgentPhase::Planning,
    });
    assert_eq!(seen.borrow().len(), 1);
    assert_eq!(seen.borrow()[0].body.event_type(), "step.started");
}

#[test]
fn unsubscribe_stops_delivery_to_that_sink() {
    let (_, bus) = plain_bus();
    let sink = Sink::new("s");
    let seen = sink.seen.clone();
    let off = bus.add_sink(Rc::new(sink));
    bus.emit(heartbeat());
    off();
    bus.emit(heartbeat());
    assert_eq!(seen.borrow().len(), 1);
}

// ── ring buffer bound ───────────────────────────────────────────────────────

#[test]
fn evicts_the_oldest_beyond_capacity_while_seq_keeps_climbing() {
    let (_, bus) = bus_at(0.0, "r", None, Some(3.0));
    for i in 0..10 {
        bus.emit(epoch(f64::from(i)));
    }
    assert_eq!(bus.head_seq(), 10.0);
    assert_eq!(seqs(&bus.log()), [8.0, 9.0, 10.0]);
}

#[test]
fn since_returns_only_events_after_the_cursor_and_flags_truncation() {
    let (_, bus) = bus_at(0.0, "r", None, Some(3.0));
    for i in 0..6 {
        bus.emit(epoch(f64::from(i)));
    }
    let fresh = bus.since(5.0);
    assert_eq!(seqs(&fresh.events), [6.0]);
    assert!(!fresh.truncated);
    let stale = bus.since(1.0);
    assert!(stale.truncated);
    assert_eq!(seqs(&stale.events), [4.0, 5.0, 6.0]);
    assert!(bus.since(6.0).events.is_empty());
}

// ── heartbeat invariant ─────────────────────────────────────────────────────

fn model_keepalive() -> EmittableEvent {
    EmittableEvent::Heartbeat {
        source: HeartbeatSource::ModelKeepalive,
    }
}

#[test]
fn guarded_sleep_emits_the_heartbeat_before_the_timer_fires() {
    run(async {
        let (clock, bus) = plain_bus();
        let prior = bus.head_seq();
        let asleep = start(guarded_sleep(
            bus.clone(),
            Rc::new(clock.clone()),
            5000.0,
            heartbeat(),
            None,
        ));
        assert_eq!(bus.head_seq(), prior + 1.0);
        let log = bus.log();
        assert!(matches!(
            log[log.len() - 1].body,
            EmittableEvent::Heartbeat {
                source: HeartbeatSource::LoopYield
            }
        ));
        clock.advance(5000.0);
        asleep.await;
    });
}

#[test]
fn guarded_sleep_of_0_ms_still_emits_the_heartbeat() {
    run(async {
        let (clock, bus) = plain_bus();
        guarded_sleep(bus.clone(), Rc::new(clock), 0.0, model_keepalive(), None).await;
        assert_eq!(bus.log().len(), 1);
        assert_eq!(bus.log()[0].body.event_type(), "heartbeat");
    });
}

#[test]
fn guarded_sleep_with_a_cancel_token_wakes_on_abort_and_leaves_no_timer() {
    run(async {
        let (clock, bus) = plain_bus();
        let shared: Rc<dyn Clock> = Rc::new(clock.clone());
        let token = CancelToken::new();
        let woke = Rc::new(Cell::new(false));
        let asleep = start(guarded_sleep(
            bus.clone(),
            shared.clone(),
            60_000.0,
            heartbeat(),
            Some(token.clone()),
        ));
        let flag = woke.clone();
        let p = start(async move {
            asleep.await;
            flag.set(true);
        });
        clock.advance(1000.0);
        yield_now().await;
        assert!(!woke.get());
        token.cancel(CancelReason::UserCancel);
        p.await;
        assert_eq!(clock.now(), 1000.0);
        assert_eq!(clock.pending_timers(), 0);
        guarded_sleep(bus, shared, 60_000.0, heartbeat(), Some(token)).await;
        assert_eq!(clock.pending_timers(), 0);
    });
}

#[test]
fn assert_emitted_since_throws_when_the_head_did_not_advance() {
    let (_, bus) = plain_bus();
    let head = bus.head_seq();
    let error = assert_emitted_since(bus.as_ref(), head, "test-wait").map_err(|e| e.to_string());
    assert_eq!(
        error,
        Err("Heartbeat invariant violated: no event emitted before wait-point at test-wait".into())
    );
}

#[test]
fn assert_emitted_since_passes_once_an_event_was_emitted() {
    let (_, bus) = plain_bus();
    let head = bus.head_seq();
    bus.emit(heartbeat());
    assert!(assert_emitted_since(bus.as_ref(), head, "test-wait").is_ok());
}

// ── bounded sink ────────────────────────────────────────────────────────────

type Batches = Rc<RefCell<Vec<Vec<Rc<AgentEvent>>>>>;

/// A sink whose first flush is held open until the returned gate is settled.
fn held_sink(max_queue: Option<f64>) -> (Rc<dyn LiveSink>, Batches, Task<Result<(), Thrown>>) {
    let flushed = Batches::default();
    let gate: Task<Result<(), Thrown>> = Task::pending();
    let (seen, held, first) = (flushed.clone(), gate.clone(), Cell::new(true));
    let sink = create_bounded_sink(BoundedSinkOptions {
        id: "slow".to_owned(),
        max_queue,
        flush: Box::new(move |batch| {
            seen.borrow_mut().push(batch.to_vec());
            Ok(if first.replace(false) {
                Flushed::Pending(held.clone())
            } else {
                Flushed::Done
            })
        }),
    });
    (sink, flushed, gate)
}

async fn drain(gate: Task<Result<(), Thrown>>) {
    gate.settle(Ok(()));
    set_immediate().await;
    set_immediate().await;
}

fn texts(batch: &[Rc<AgentEvent>]) -> Vec<String> {
    batch
        .iter()
        .map(|e| match &e.body {
            EmittableEvent::ModelDelta { channel, text } => {
                format!("{}:{}", channel.as_str(), text.to_string_lossy())
            }
            _ => String::new(),
        })
        .collect()
}

#[test]
fn coalesces_model_delta_per_channel_while_a_slow_flush_is_in_flight() {
    run(async {
        let (sink, flushed, gate) = held_sink(None);
        for (seq, text) in [(1.0, "a"), (2.0, "b"), (3.0, "c")] {
            sink.deliver(&event(seq, delta(ModelDeltaChannel::Answer, text)))
                .unwrap();
        }
        drain(gate).await;
        assert_eq!(texts(&flushed.borrow()[0]), ["answer:a"]);
        assert_eq!(texts(&flushed.borrow()[1]), ["answer:bc"]);
    });
}

#[test]
fn does_not_coalesce_deltas_across_different_channels() {
    run(async {
        let (sink, flushed, gate) = held_sink(None);
        for (channel, text) in [
            (ModelDeltaChannel::Answer, "x"),
            (ModelDeltaChannel::Answer, "y"),
            (ModelDeltaChannel::Reasoning, "z"),
            (ModelDeltaChannel::Answer, "w"),
        ] {
            sink.deliver(&event(1.0, delta(channel, text))).unwrap();
        }
        drain(gate).await;
        let drained: Vec<_> = flushed.borrow().iter().skip(1).flatten().cloned().collect();
        assert_eq!(texts(&drained), ["answer:y", "reasoning:z", "answer:w"]);
    });
}

#[test]
fn drops_non_delta_events_past_the_hard_ceiling_never_deltas() {
    run(async {
        let (sink, flushed, gate) = held_sink(Some(2.0));
        for _ in 0..4 {
            sink.deliver(&event(1.0, heartbeat())).unwrap();
        }
        sink.deliver(&event(1.0, delta(ModelDeltaChannel::Answer, "keep")))
            .unwrap();
        drain(gate).await;
        let all: Vec<_> = flushed.borrow().iter().flatten().cloned().collect();
        let deltas = all
            .iter()
            .filter(|e| e.body.event_type() == "model.delta")
            .count();
        assert_eq!(deltas, 1);
        assert_eq!(all.len(), 4);
    });
}

fn counting_sink(id: &str, flush: Flush) -> Rc<dyn LiveSink> {
    create_bounded_sink(BoundedSinkOptions {
        id: id.to_owned(),
        max_queue: None,
        flush,
    })
}

#[test]
fn close_flushes_any_remaining_queued_batch() {
    run(async {
        let held = counting_sink("s", Box::new(|_| Ok(Flushed::Pending(Task::pending()))));
        held.deliver(&event(1.0, heartbeat())).unwrap();
        held.deliver(&event(1.0, heartbeat())).unwrap();
        let count = Rc::new(Cell::new(0));
        let counted = count.clone();
        let sink2 = counting_sink(
            "s2",
            Box::new(move |batch| {
                counted.set(counted.get() + batch.len());
                Ok(Flushed::Done)
            }),
        );
        sink2.deliver(&event(1.0, heartbeat())).unwrap();
        let _ = sink2.close().unwrap().await;
        assert!(count.get() >= 1);
    });
}

/// A rejection nobody handles has no counterpart here: a flush answers with a value.
#[test]
fn a_throwing_flush_drops_its_batch_and_later_batches_still_flow() {
    run(async {
        let (flushed, calls) = (Rc::new(Cell::new(0)), Cell::new(0));
        let counted = flushed.clone();
        let sink = counting_sink(
            "throwing",
            Box::new(move |batch| {
                calls.set(calls.get() + 1);
                if calls.get() <= 40 {
                    return Err(Thrown("SQLITE_BUSY: database is locked".to_owned()));
                }
                counted.set(counted.get() + batch.len());
                Ok(Flushed::Done)
            }),
        );
        for i in 1..=50 {
            sink.deliver(&event(f64::from(i), heartbeat())).unwrap();
            yield_now().await;
        }
        set_immediate().await;
        assert!(flushed.get() > 0);

        let held = Cell::new(false);
        let sink2 = counting_sink(
            "throwing-on-close",
            Box::new(move |_| {
                if held.replace(true) {
                    return Err(Thrown("disk full".to_owned()));
                }
                Ok(Flushed::Pending(Task::pending()))
            }),
        );
        sink2.deliver(&event(1.0, heartbeat())).unwrap();
        sink2.deliver(&event(2.0, heartbeat())).unwrap();
        assert!(sink2.close().unwrap().await.is_ok());
    });
}

#[test]
fn bus_close_awaits_sink_close() {
    run(async {
        let (_, bus) = plain_bus();
        let sink = Sink::new("s");
        let closed = sink.closed.clone();
        let _ = bus.add_sink(Rc::new(sink));
        bus.close().await;
        assert_eq!(closed.get(), 1);
    });
}

// ── learning bridge ─────────────────────────────────────────────────────────

#[derive(Default)]
struct Learned(RefCell<Vec<LearningEvent>>);

impl Emit<LearningEvent> for Learned {
    fn emit(&self, event: &LearningEvent) {
        self.0.borrow_mut().push(event.clone());
    }
}

#[test]
fn maps_only_tool_finished_to_tool_result() {
    let learning = Rc::new(Learned::default());
    let sink = create_learning_bridge_sink("session-9", learning.clone());
    for body in [
        run_started("p", "background"),
        heartbeat(),
        EmittableEvent::ToolFinished {
            tool_name: "edit_file".to_owned(),
            tool_call_id: "tc-1".to_owned(),
            success: false,
            error_category: Some("fs".to_owned()),
            touched_files: None,
        },
    ] {
        sink.deliver(&event(1.0, body)).unwrap();
    }
    let emitted = learning.0.borrow();
    assert_eq!(emitted.len(), 1);
    let LearningEvent::ToolResult(result) = &emitted[0] else {
        panic!("not tool:result");
    };
    assert_eq!(result.session_id, "session-9");
    assert_eq!(result.tool_name, "edit_file");
    assert!(!result.success);
    let details = result.error_details.as_ref().unwrap();
    assert_eq!(details.category.as_str(), "unknown");
    assert_eq!(details.message, JsString::from("unknown error"));
}

// ── isVisibleContent ────────────────────────────────────────────────────────

#[test]
fn is_visible_content_only_for_model_delta_on_the_answer_channel() {
    let visible = |body| is_visible_content(&event(1.0, body));
    assert!(visible(delta(ModelDeltaChannel::Answer, "hi")));
    assert!(!visible(delta(ModelDeltaChannel::Reasoning, "hm")));
    assert!(!visible(delta(ModelDeltaChannel::ToolArgs, "{}")));
    assert!(!visible(model_keepalive()));
}
