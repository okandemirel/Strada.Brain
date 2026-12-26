//! `channels/slack`: the adapter (`app.ts`), its Block Kit layouts, slash commands, formatters
//! and rate limiters, over a thin client that stands where `@slack/bolt` does.

pub mod app;
pub mod blocks;
pub mod bolt;
pub mod commands;
pub mod formatters;
pub mod rate_limiter;

use std::future::{Future, poll_fn};
use std::pin::pin;
use std::task::Poll;

use sb_rt::yield_now;

/// `return await promise` or a body that ends with `await`, seen from the `async` function's
/// caller: one tick more.
pub(crate) async fn awaited<T>(promise: impl Future<Output = T>) -> T {
    let value = promise.await;
    yield_now().await;
    value
}

/// `return promise` from an `async` function: a promise that has already settled is adopted two
/// ticks later, one that is pending settles the function's one tick after itself.
pub(crate) async fn returned<T>(promise: impl std::future::IntoFuture<Output = T>) -> T {
    let mut promise = pin!(promise.into_future());
    let settled = poll_fn(|cx| {
        Poll::Ready(match promise.as_mut().poll(cx) {
            Poll::Ready(value) => Some(value),
            Poll::Pending => None,
        })
    })
    .await;
    match settled {
        Some(value) => {
            yield_now().await;
            yield_now().await;
            value
        }
        None => awaited(promise).await,
    }
}
