//! The run-time kernel. One thread (the spine) owns all logic and state; this crate is what
//! makes async code on it resume in the order Node resumes it, and what carries cancellation,
//! events and shared state there.
//!
//! The porting rules that follow from the order:
//! - `await f()` of an async function is `start(f()).await`. Awaiting the future itself skips
//!   the tick Node takes, so another chain can no longer get in between.
//! - `await` of a promise is `.await` of a [`Task`]: one tick, settled or not.
//! - `void f()` and an unawaited call are [`start`] or [`detach`].
//! - `Promise.race` is [`race`], which is a [`Task`] from the call on.
//! - `setImmediate` is [`set_immediate`]; `process.nextTick` is [`next_tick`];
//!   `await Promise.resolve()` is [`yield_now`].

mod abort;
mod all;
mod ambient;
mod cancel;
mod emitter;
mod exec;
mod owned;
mod queue;
mod race;
mod task;
mod timers;
mod wait;

pub use abort::{AbortController, AbortReason, AbortSignal, Aborted, abortable};
pub use all::{all, try_all};
pub use ambient::{Ambient, ambient_of, ambient_scope, with_ambient, without_ambient};
pub use cancel::{
    CancelReason, CancelToken, Registration, ScopeLevel, TokenResource, VerdictCause,
};
pub use emitter::{Bus, BusListener, Emit, Event, Handled, ListenerError, NodeEmitter};
pub use exec::{
    Hooks, date_now, detach, idle, pass_virtual_time, process_uptime, run, run_with, start,
    uncaught, use_virtual_time,
};
#[cfg(any(test, feature = "test-hooks"))]
pub use exec::{pending_timer_count, shift_wall_clock};
#[cfg(feature = "test-hooks")]
pub use exec::move_clock;
pub use owned::Owned;
pub use race::{Won, race};
pub use task::Task;
#[cfg(windows)]
pub use timers::fine_sleep;
pub use timers::{Sleep, TimerHandle, set_interval, set_timeout, sleep};
pub use wait::{next_tick, set_immediate, yield_now};

pub mod agent_core;
pub mod agents;
pub mod channels;
pub mod common;
pub mod core;
pub mod learning;
pub mod memory;
pub mod vault;

/// What a callback threw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thrown(pub String);
