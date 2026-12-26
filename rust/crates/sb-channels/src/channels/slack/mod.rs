//! `channels/slack`: the adapter (`app.ts`), its Block Kit layouts, slash commands, formatters
//! and rate limiters, over a thin client that stands where `@slack/bolt` does.

pub mod app;
pub mod blocks;
pub mod bolt;
pub mod commands;
pub mod formatters;
pub mod rate_limiter;

use sb_rt::{Task, yield_now};

/// `return promise` from an `async` function: a promise that has already settled is adopted two
/// ticks later, one that is pending settles the function's one tick after itself.
pub(crate) async fn returned<T: Clone + 'static>(promise: Task<T>) -> T {
    let settled = promise.is_settled();
    let value = promise.await;
    if settled {
        yield_now().await;
    }
    value
}
