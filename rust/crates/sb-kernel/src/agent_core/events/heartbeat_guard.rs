//! `agent-core/events/heartbeat-guard.ts`: the run cannot sleep without first emitting an event.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::agent_core::events::agent_event::{EmittableEvent, Seq};
use sb_rt::agent_core::control::clock::Clock;
use sb_rt::{CancelToken, Registration, Task};

use super::event_bus::AgentRunEventBus;

#[derive(Debug, thiserror::Error)]
pub enum HeartbeatError {
    #[error("Heartbeat invariant violated: no event emitted before wait-point at {0}")]
    Violated(String),
}

/// `new Promise` around a timer of the clock, which an abort of `cancel` ends at once.
fn sleep(clock: &Rc<dyn Clock>, ms: f64, cancel: Option<&CancelToken>) -> Task<()> {
    let done: Task<()> = Task::pending();
    if cancel.is_some_and(CancelToken::aborted) {
        done.settle(());
        return done;
    }
    let unsubscribe: Rc<RefCell<Option<Registration>>> = Rc::default();
    let (woken, registered) = (done.clone(), unsubscribe.clone());
    let handle = clock.set_timer(
        ms,
        Box::new(move || {
            if let Some(registration) = registered.borrow_mut().take() {
                registration.dispose();
            }
            woken.settle(());
        }),
    );
    if let Some(cancel) = cancel {
        let (woken, clock) = (done.clone(), clock.clone());
        // The listener throws nothing.
        let registration = cancel.on_abort(move |_| {
            clock.clear_timer(handle);
            woken.settle(());
            Ok(())
        });
        unsubscribe.replace(registration.ok());
    }
    done
}

/// The only wait of a run: `beat` is emitted before the timer is armed.
pub async fn guarded_sleep(
    bus: Rc<dyn AgentRunEventBus>,
    clock: Rc<dyn Clock>,
    ms: f64,
    beat: EmittableEvent,
    cancel: Option<CancelToken>,
) {
    bus.emit(beat);
    if ms <= 0.0 {
        return;
    }
    sleep(&clock, ms, cancel.as_ref()).await;
}

/// Fails if the bus did not move past `prior_head` across a wait.
pub fn assert_emitted_since(
    bus: &dyn AgentRunEventBus,
    prior_head: Seq,
    at: &str,
) -> Result<(), HeartbeatError> {
    if bus.head_seq() <= prior_head {
        return Err(HeartbeatError::Violated(at.to_owned()));
    }
    Ok(())
}
