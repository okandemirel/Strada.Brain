//! `agent-core/events/event-bus.ts`: one typed stream of a run, many sinks. `emit` stamps a
//! gap-free sequence number, appends to a bounded ring and then fans out. The ring is what a
//! reader in the same process rehydrates from; nothing is durable.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use sb_contracts::agent_core::events::agent_event::{
    AgentEvent, AgentEventBase, EmittableEvent, Seq,
};
use sb_rt::agent_core::control::clock::Clock;
use sb_rt::{Task, Thrown, all, start};

use crate::math::js_max;

/// A live sink: it neither blocks nor fails the run.
pub trait LiveSink {
    fn id(&self) -> &str;
    /// Called for every event, stamped. What it throws is dropped.
    fn deliver(&self, event: &Rc<AgentEvent>) -> Result<(), Thrown>;
    /// Drains and releases; `None` when the sink has no `close` or it returns nothing.
    fn close(&self) -> Option<Task<Result<(), Thrown>>> {
        None
    }
}

#[derive(Clone, Debug)]
pub struct RingBufferSnapshot {
    pub events: Vec<Rc<AgentEvent>>,
    /// The seq after which `events` begins.
    pub from_seq_exclusive: Seq,
    /// Older events were evicted: the cursor is before the retained window.
    pub truncated: bool,
}

pub trait AgentRunEventBus {
    fn run_id(&self) -> &str;
    /// Stamps, appends and fans out; returns the seq. Never blocks.
    fn emit(&self, event: EmittableEvent) -> Seq;
    /// Registers a sink, in the place of one of the same id; returns the unsubscribe.
    fn add_sink(&self, sink: Rc<dyn LiveSink>) -> Box<dyn Fn()>;
    /// Everything after `cursor_seq` that is still in the ring.
    fn since(&self, cursor_seq: Seq) -> RingBufferSnapshot;
    /// The retained log.
    fn log(&self) -> Vec<Rc<AgentEvent>>;
    /// The highest seq assigned (0 before the first emit).
    fn head_seq(&self) -> Seq;
    /// Drains and closes all sinks; a second call does nothing.
    fn close(&self) -> Task<()>;
}

pub struct AgentRunEventBusOptions {
    pub run_id: String,
    pub parent_run_id: Option<String>,
    pub clock: Rc<dyn Clock>,
    /// Events the ring holds; 2048 if not said.
    pub ring_capacity: Option<f64>,
}

const DEFAULT_RING_CAPACITY: f64 = 2048.0;

/// The sinks as a `Map` by id: a sink set again keeps its place, and an iteration sees what is
/// added and removed while it runs.
#[derive(Default)]
struct Sinks {
    slots: Vec<(u64, String, Rc<dyn LiveSink>)>,
    added: u64,
}

impl Sinks {
    fn set(&mut self, sink: Rc<dyn LiveSink>) -> Option<Rc<dyn LiveSink>> {
        let id = sink.id().to_owned();
        match self.slots.iter_mut().find(|(_, have, _)| *have == id) {
            Some(slot) => Some(std::mem::replace(&mut slot.2, sink)),
            None => {
                self.added += 1;
                self.slots.push((self.added, id, sink));
                None
            }
        }
    }

    fn after(&self, place: u64) -> Option<(u64, Rc<dyn LiveSink>)> {
        self.slots
            .iter()
            .find(|(at, _, _)| *at > place)
            .map(|(at, _, sink)| (*at, sink.clone()))
    }
}

struct Bus {
    run_id: String,
    parent_run_id: Option<String>,
    clock: Rc<dyn Clock>,
    capacity: f64,
    ring: RefCell<VecDeque<Rc<AgentEvent>>>,
    head_seq: Cell<Seq>,
    /// The seq before the first retained event.
    base_seq: Cell<Seq>,
    sinks: Rc<RefCell<Sinks>>,
    closed: Cell<bool>,
}

impl AgentRunEventBus for Bus {
    fn run_id(&self) -> &str {
        &self.run_id
    }

    fn emit(&self, body: EmittableEvent) -> Seq {
        if self.closed.get() {
            return self.head_seq.get();
        }
        let seq = self.head_seq.get() + 1.0;
        self.head_seq.set(seq);
        let stamped = Rc::new(AgentEvent {
            base: AgentEventBase {
                run_id: self.run_id.clone(),
                parent_run_id: self.parent_run_id.clone(),
                seq,
                ts: self.clock.now(),
            },
            body,
        });
        {
            let mut ring = self.ring.borrow_mut();
            ring.push_back(stamped.clone());
            if ring.len() as f64 > self.capacity {
                ring.pop_front();
                self.base_seq.set(self.base_seq.get() + 1.0);
            }
        }
        let mut place = 0;
        loop {
            // Bound first: a sink may add or remove sinks, and emit.
            let next = self.sinks.borrow().after(place);
            let Some((at, sink)) = next else { break };
            place = at;
            // A sink's failure is never the loop's problem.
            let _ = sink.deliver(&stamped);
        }
        seq
    }

    fn add_sink(&self, sink: Rc<dyn LiveSink>) -> Box<dyn Fn()> {
        let id = sink.id().to_owned();
        let replaced = self.sinks.borrow_mut().set(sink);
        drop(replaced);
        let sinks = Rc::downgrade(&self.sinks);
        Box::new(move || {
            if let Some(sinks) = sinks.upgrade() {
                sinks.borrow_mut().slots.retain(|(_, have, _)| *have != id);
            }
        })
    }

    fn since(&self, cursor_seq: Seq) -> RingBufferSnapshot {
        let truncated = cursor_seq < self.base_seq.get();
        let ring = self.ring.borrow();
        let start = ring
            .iter()
            .position(|event| event.base.seq > cursor_seq)
            .unwrap_or(ring.len());
        let events = ring.iter().skip(start).cloned().collect();
        RingBufferSnapshot {
            events,
            from_seq_exclusive: cursor_seq,
            truncated,
        }
    }

    fn log(&self) -> Vec<Rc<AgentEvent>> {
        self.ring.borrow().iter().cloned().collect()
    }

    fn head_seq(&self) -> Seq {
        self.head_seq.get()
    }

    fn close(&self) -> Task<()> {
        if self.closed.replace(true) {
            return start(async {});
        }
        let all_sinks: Vec<Rc<dyn LiveSink>> = self
            .sinks
            .borrow()
            .slots
            .iter()
            .map(|(_, _, sink)| sink.clone())
            .collect();
        // `Promise.allSettled`: a sink with nothing to wait for is a settled promise.
        let closing = all_sinks
            .iter()
            .map(|sink| {
                sink.close().unwrap_or_else(|| {
                    let done = Task::pending();
                    done.settle(Ok(()));
                    done
                })
            })
            .collect();
        let settled = all(closing);
        let sinks = self.sinks.clone();
        start(async move {
            settled.await;
            let cleared = std::mem::take(&mut sinks.borrow_mut().slots);
            drop(cleared);
        })
    }
}

pub fn create_agent_run_event_bus(options: AgentRunEventBusOptions) -> Rc<dyn AgentRunEventBus> {
    Rc::new(Bus {
        run_id: options.run_id,
        parent_run_id: options.parent_run_id,
        clock: options.clock,
        capacity: js_max(1.0, options.ring_capacity.unwrap_or(DEFAULT_RING_CAPACITY)),
        ring: RefCell::default(),
        head_seq: Cell::new(0.0),
        base_seq: Cell::new(0.0),
        sinks: Rc::default(),
        closed: Cell::new(false),
    })
}
