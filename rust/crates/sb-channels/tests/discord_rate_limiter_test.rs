//! `channels/discord/rate-limiter.test.ts`, the cases of what is ported.

#![allow(clippy::unwrap_used)]

mod common;
mod discord_common;

use discord_common::*;
use sb_channels::channels::discord::rate_limiter::{DiscordRateLimiter, RateLimitConfig};
use sb_rt::{date_now, start};

fn limiter() -> DiscordRateLimiter {
    DiscordRateLimiter::new(RateLimitConfig {
        requests_per_second: 10.0,
        min_delay_ms: 10.0,
        burst_size: 3.0,
        cooldown_ms: 100.0,
    })
}

/// How long `count` calls of `acquire` take.
async fn acquire(limiter: &DiscordRateLimiter, count: u32) -> f64 {
    let began = date_now();
    for _ in 0..count {
        limiter.acquire().await;
    }
    date_now() - began
}

#[test]
fn should_allow_immediate_acquire_within_burst_limit() {
    run_test(async {
        let limit = limiter();
        assert!(acquire(&limit, 3).await < 50.0);
    });
}

#[test]
fn should_delay_when_burst_is_exhausted() {
    run_test(async {
        let limit = limiter();
        acquire(&limit, 3).await;
        assert!(acquire(&limit, 1).await >= 5.0);
    });
}

#[test]
fn should_report_rate_limit_errors_and_cooldown() {
    run_test(async {
        let limit = limiter();
        limit.report_rate_limit_error(Some(200.0)).unwrap();
        let warned = logged("Discord rate limit hit");
        assert!(
            warned
                .iter()
                .any(|m| m.contains(r#""consecutiveErrors":1"#)),
            "{warned:?}"
        );
        // The tokens are drained: the next request waits out the cooldown.
        let permit = start(limit.acquire());
        turns().await;
        assert!(!permit.is_settled());
        assert!(acquire(&limit, 1).await >= 100.0);
        assert!(permit.is_settled());
        limit.dispose();
    });
}

/// The limiter of the original's per-channel cases, which the channel's limiter stands under.
fn high() -> DiscordRateLimiter {
    DiscordRateLimiter::new(RateLimitConfig {
        requests_per_second: 100.0,
        burst_size: 100.0,
        ..RateLimitConfig::default()
    })
}

#[test]
fn should_allow_requests_within_channel_limit() {
    run_test(async {
        let limit = high();
        assert!(acquire(&limit, 5).await < 100.0);
    });
}

#[test]
fn should_track_different_channels_separately() {
    run_test(async {
        let limit = high();
        acquire(&limit, 5).await;
        assert!(acquire(&limit, 1).await < 50.0);
    });
}
