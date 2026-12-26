//! The intent acknowledgement and the heartbeat around work that emits nothing.

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::agent_core::events::agent_event::EmittableEvent;
use sb_js::JsString;
use sb_kernel::agent_core::events::event_bus::AgentRunEventBus;
use sb_rt::agent_core::control::clock::{Clock, TimerHandle};
use sb_rt::{Task, yield_now};
use sb_turn::agents::orchestrator_loop_shared::first_clause;

/// How often a run heartbeats while a tool batch or a model call is pending.
pub(super) const TOOL_HEARTBEAT_MS: f64 = 30_000.0;

/// The acknowledgement: the first clause of the prompt. The caller's await is the one await
/// left of it.
pub(super) async fn intent_ack(bus: &dyn AgentRunEventBus, prompt: &JsString) {
    bus.emit(EmittableEvent::IntentAck {
        summary: first_clause(prompt),
    });
    yield_now().await;
}

struct KeepAlive {
    clock: Rc<dyn Clock>,
    handle: Cell<Option<TimerHandle>>,
    done: Cell<bool>,
    beat: Rc<dyn Fn()>,
}

fn arm(alive: &Rc<KeepAlive>) {
    let next = alive.clone();
    let handle = alive.clock.set_timer(
        TOOL_HEARTBEAT_MS,
        Box::new(move || {
            if next.done.get() {
                return;
            }
            (next.beat)();
            arm(&next);
        }),
    );
    alive.handle.set(Some(handle));
}

/// A running tool or a pending call is not silence: while `pending` is, the run beats on the
/// clock.
pub(super) async fn keep_alive_while<T: Clone + 'static>(
    clock: Rc<dyn Clock>,
    pending: Task<T>,
    beat: Rc<dyn Fn()>,
) -> T {
    let alive = Rc::new(KeepAlive {
        clock,
        handle: Cell::new(None),
        done: Cell::new(false),
        beat,
    });
    arm(&alive);
    let result = pending.await;
    alive.done.set(true);
    if let Some(handle) = alive.handle.get() {
        alive.clock.clear_timer(handle);
    }
    result
}
