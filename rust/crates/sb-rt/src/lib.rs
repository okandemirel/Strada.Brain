//! The run-time kernel. One thread (the spine) owns all logic and state; this crate is what
//! makes async code on it resume in the order Node resumes it, and what carries cancellation,
//! events and shared state there.
//!
//! The porting rules that follow from the order:
//! - `await f()` of an async function is `start(f()).await`. Awaiting the future itself skips
//!   the tick Node takes, so another chain can no longer get in between.
//! - `await` of a promise is `.await` of a [`Task`]: one tick, settled or not.
//! - `void f()` and an unawaited call are [`start`] or [`detach`].
//! - `setImmediate` is [`set_immediate`]; `await Promise.resolve()` is [`yield_now`].

mod abort;
mod ambient;
mod cancel;
mod emitter;
mod exec;
mod owned;
mod race;
mod task;

pub use abort::{AbortReason, AbortSignal, Aborted, abortable};
pub use ambient::{Ambient, ambient_of, with_ambient, without_ambient};
pub use cancel::{
    CancelReason, CancelToken, Registration, ScopeLevel, TokenResource, VerdictCause,
};
pub use emitter::{Bus, BusListener, Emit, Event, Handled, ListenerError, NodeEmitter};
pub use exec::{
    Hooks, TimerHandle, detach, idle, run, run_with, set_immediate, set_timeout, sleep, start,
    yield_now,
};
pub use owned::Owned;
pub use race::{Won, race};
pub use task::Task;

/// What a callback threw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thrown(pub String);
