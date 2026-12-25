//! `agent-core/events/bounded-sink.ts`: a sink with back-pressure that never blocks `emit`.
//! Model deltas merge while a flush is running; other events are dropped only at the ceiling.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::agent_core::events::agent_event::{AgentEvent, EmittableEvent};
use sb_js::json::Value;
use sb_log::{Meta, get_logger_safe};
use sb_rt::{Task, Thrown, start, yield_now};

use super::event_bus::LiveSink;
use crate::math::js_max;

/// What a flush that did not throw returned.
pub enum Flushed {
    /// Nothing: a synchronous function.
    Done,
    /// A promise.
    Pending(Task<Result<(), Thrown>>),
}

/// Flushes a batch. `Err` is a throw out of the call itself.
pub type Flush = Box<dyn Fn(&[Rc<AgentEvent>]) -> Result<Flushed, Thrown>>;

pub struct BoundedSinkOptions {
    pub id: String,
    pub flush: Flush,
    /// Queued events at which events other than deltas are dropped; 512 if not said.
    pub max_queue: Option<f64>,
}

const DEFAULT_MAX_QUEUE: f64 = 512.0;

struct Sink {
    id: String,
    flush: Flush,
    max_queue: f64,
    queue: RefCell<Vec<Rc<AgentEvent>>>,
    flushing: Cell<bool>,
    closed: Cell<bool>,
    failure_logged: Cell<bool>,
}

impl Sink {
    /// A failed flush drops its batch and is logged once; later batches still flow.
    async fn safe_flush(self: Rc<Self>, batch: Vec<Rc<AgentEvent>>) {
        let failed = match (self.flush)(&batch) {
            Err(thrown) => Err(thrown),
            Ok(Flushed::Done) => {
                yield_now().await;
                Ok(())
            }
            Ok(Flushed::Pending(task)) => task.await,
        };
        let Err(thrown) = failed else { return };
        if self.failure_logged.replace(true) {
            return;
        }
        let mut meta = Meta::new();
        meta.insert("sink", Value::String(self.id.as_str().into()));
        meta.insert("events", Value::Number(batch.len() as f64));
        meta.insert("error", Value::String(thrown.0.into()));
        let _ = get_logger_safe().warn(
            "[agent-core] event sink flush failed; dropping the batch",
            Some(meta),
        );
    }

    fn coalesce(&self, event: &Rc<AgentEvent>) {
        let mut queue = self.queue.borrow_mut();
        let is_delta = matches!(event.body, EmittableEvent::ModelDelta { .. });
        if let EmittableEvent::ModelDelta { channel, text } = &event.body {
            // Into the last queued delta, if it is of this channel.
            for queued in queue.iter_mut().rev() {
                let EmittableEvent::ModelDelta {
                    channel: queued_channel,
                    ..
                } = &queued.body
                else {
                    continue;
                };
                if queued_channel == channel {
                    let mut merged = AgentEvent::clone(queued);
                    if let EmittableEvent::ModelDelta {
                        text: merged_text, ..
                    } = &mut merged.body
                    {
                        merged_text.push(text);
                    }
                    *queued = Rc::new(merged);
                    return;
                }
                break;
            }
        }
        if queue.len() as f64 >= self.max_queue && !is_delta {
            return;
        }
        queue.push(event.clone());
    }

    fn take(&self) -> Vec<Rc<AgentEvent>> {
        std::mem::take(&mut *self.queue.borrow_mut())
    }

    fn waiting(&self) -> bool {
        !self.queue.borrow().is_empty()
    }

    /// `void pump()`.
    fn pump(self: &Rc<Self>) {
        if self.flushing.replace(true) {
            return;
        }
        let sink = self.clone();
        start(async move {
            while sink.waiting() && !sink.closed.get() {
                let batch = sink.take();
                start(sink.clone().safe_flush(batch)).await;
            }
            // The loop ends only when there is nothing left to pump.
            sink.flushing.set(false);
        });
    }
}

struct Bounded(Rc<Sink>);

impl LiveSink for Bounded {
    fn id(&self) -> &str {
        &self.0.id
    }

    fn deliver(&self, event: &Rc<AgentEvent>) -> Result<(), Thrown> {
        if !self.0.closed.get() {
            self.0.coalesce(event);
            self.0.pump();
        }
        Ok(())
    }

    fn close(&self) -> Option<Task<Result<(), Thrown>>> {
        let sink = self.0.clone();
        Some(start(async move {
            sink.closed.set(true);
            if sink.waiting() {
                let batch = sink.take();
                start(sink.clone().safe_flush(batch)).await;
            }
            Ok(())
        }))
    }
}

pub fn create_bounded_sink(options: BoundedSinkOptions) -> Rc<dyn LiveSink> {
    Rc::new(Bounded(Rc::new(Sink {
        id: options.id,
        flush: options.flush,
        max_queue: js_max(1.0, options.max_queue.unwrap_or(DEFAULT_MAX_QUEUE)),
        queue: RefCell::default(),
        flushing: Cell::new(false),
        closed: Cell::new(false),
        failure_logged: Cell::new(false),
    })))
}
