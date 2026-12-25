//! `src/security/rate-limiter.test.ts`. The clock is virtual and only moves forward, so the
//! calendar of the original is kept in 2099. The budget ledger of a later port stands behind
//! `SpendLedgerReader` as a list of timed costs.
#![cfg(unix)]

mod policy_common;

use std::cell::RefCell;
use std::collections::HashMap;

use policy_common::{advance, at_time, until, utc};
use sb_js::json::Value;
use sb_security::security::rate_limiter::{
    RateLimitConfig, RateLimitOptions, RateLimitOverrideSource, RateLimitPatch,
    RateLimitSettingField, RateLimiter, SpendLedgerReader, apply_stored_rate_limit_overrides,
};
use sb_values::common::cost_model::{CacheableTokenUsage, estimate_cost_with_cache};

/// Runs `body` at noon UTC on the first of March.
fn march(body: impl Future<Output = ()> + 'static) {
    at_time(utc(2099, 3, 1, 12), body);
}

fn limiter(options: RateLimitOptions) -> RateLimiter {
    RateLimiter::new(options, None).expect("a limiter")
}

fn per_minute(n: f64) -> RateLimitOptions {
    RateLimitOptions {
        messages_per_minute: Some(n),
        ..Default::default()
    }
}

fn per_hour(n: f64) -> RateLimitOptions {
    RateLimitOptions {
        messages_per_hour: Some(n),
        ..Default::default()
    }
}

fn tokens_per_day(n: f64) -> RateLimitOptions {
    RateLimitOptions {
        tokens_per_day: Some(n),
        ..Default::default()
    }
}

fn daily_budget(usd: f64) -> RateLimitOptions {
    RateLimitOptions {
        daily_budget_usd: Some(usd),
        ..Default::default()
    }
}

fn monthly_budget(usd: f64) -> RateLimitOptions {
    RateLimitOptions {
        monthly_budget_usd: Some(usd),
        ..Default::default()
    }
}

fn allowed(limiter: &RateLimiter, user: &str) -> bool {
    limiter.check_message_rate(user).expect("an answer").allowed
}

fn usage(input: f64, output: f64, model: Option<&str>) -> CacheableTokenUsage {
    CacheableTokenUsage {
        input_tokens: input,
        output_tokens: output,
        cache_creation_input_tokens: None,
        cache_read_input_tokens: None,
        model: model.map(str::to_owned),
    }
}

fn record(limiter: &RateLimiter, input: f64, output: f64, provider: &str, model: Option<&str>) {
    limiter
        .record_token_usage(usage(input, output, model), provider)
        .expect("recorded");
}

/// `expect(actual).toBeCloseTo(expected, digits)`.
fn close_to(actual: f64, expected: f64, digits: i32) {
    let bound = 10f64.powi(-digits) / 2.0;
    assert!(
        (actual - expected).abs() < bound,
        "{actual} is not close to {expected}"
    );
}

fn reason_contains(limiter: &RateLimiter, part: &str) {
    let result = limiter.check_message_rate("user1").expect("an answer");
    assert!(!result.allowed);
    let reason = result.reason.unwrap_or_default();
    assert!(reason.contains(part), "{reason}");
}

#[test]
fn allows_messages_within_the_per_minute_limit() {
    march(async {
        let limiter = limiter(per_minute(3.0));
        assert!(allowed(&limiter, "user1"));
        assert!(allowed(&limiter, "user1"));
        assert!(allowed(&limiter, "user1"));
        assert!(!allowed(&limiter, "user1"));
    });
}

#[test]
fn resets_the_per_minute_limit_after_60_seconds() {
    march(async {
        let limiter = limiter(per_minute(2.0));
        assert!(allowed(&limiter, "user1"));
        assert!(allowed(&limiter, "user1"));
        assert!(!allowed(&limiter, "user1"));
        advance(61_000.0).await;
        assert!(allowed(&limiter, "user1"));
    });
}

#[test]
fn provides_retry_after_for_the_minute_limit() {
    march(async {
        let limiter = limiter(per_minute(1.0));
        allowed(&limiter, "user1");
        let result = limiter.check_message_rate("user1").expect("an answer");
        assert!(!result.allowed);
        let retry = result.retry_after_ms.expect("a delay");
        assert!(retry > 0.0);
        assert!(retry <= 60_000.0);
    });
}

#[test]
fn allows_messages_within_the_per_hour_limit() {
    march(async {
        let limiter = limiter(per_hour(2.0));
        assert!(allowed(&limiter, "user1"));
        assert!(allowed(&limiter, "user1"));
        assert!(!allowed(&limiter, "user1"));
    });
}

#[test]
fn provides_retry_after_for_the_hour_limit() {
    march(async {
        let limiter = limiter(per_hour(1.0));
        allowed(&limiter, "user1");
        let result = limiter.check_message_rate("user1").expect("an answer");
        assert!(!result.allowed);
        assert!(result.retry_after_ms.expect("a delay") > 0.0);
    });
}

#[test]
fn tracks_users_independently() {
    march(async {
        let limiter = limiter(per_minute(1.0));
        assert!(allowed(&limiter, "user1"));
        assert!(allowed(&limiter, "user2"));
        assert!(!allowed(&limiter, "user1"));
        assert!(!allowed(&limiter, "user2"));
    });
}

#[test]
fn allows_unlimited_when_the_limit_is_zero() {
    march(async {
        let limiter = limiter(per_minute(0.0));
        for _ in 0..100 {
            assert!(allowed(&limiter, "user1"));
        }
    });
}

#[test]
fn blocks_when_the_daily_token_quota_is_exceeded() {
    march(async {
        let limiter = limiter(tokens_per_day(1000.0));
        record(&limiter, 600.0, 500.0, "claude", None);
        reason_contains(&limiter, "Daily token quota exceeded");
    });
}

#[test]
fn prices_the_cached_share_of_the_prompt() {
    march(async {
        let plain = limiter(tokens_per_day(10_000_000.0));
        record(&plain, 1_000_000.0, 0.0, "claude", Some("claude-sonnet-5"));
        let cached = limiter(tokens_per_day(10_000_000.0));
        let mut read = usage(1_000_000.0, 0.0, Some("claude-sonnet-5"));
        read.cache_read_input_tokens = Some(1_000_000.0);
        cached.record_token_usage(read, "claude").expect("recorded");
        assert!(plain.get_snapshot().cost_today > 0.0);
        close_to(
            cached.get_snapshot().cost_today,
            plain.get_snapshot().cost_today * 0.1,
            6,
        );
    });
}

#[test]
fn allows_under_the_daily_token_quota() {
    march(async {
        let limiter = limiter(tokens_per_day(10000.0));
        record(&limiter, 100.0, 200.0, "claude", None);
        assert!(allowed(&limiter, "user1"));
    });
}

#[test]
fn resets_the_daily_quota_at_midnight_utc() {
    march(async {
        let limiter = limiter(tokens_per_day(1000.0));
        record(&limiter, 600.0, 500.0, "claude", None);
        assert!(!allowed(&limiter, "user1"));
        advance(24.0 * 60.0 * 60.0 * 1000.0).await;
        assert!(allowed(&limiter, "user1"));
    });
}

#[test]
fn blocks_when_the_daily_budget_is_exceeded() {
    march(async {
        let limiter = limiter(daily_budget(0.01));
        record(&limiter, 10000.0, 1000.0, "claude", None);
        reason_contains(&limiter, "Daily budget exceeded");
    });
}

#[test]
fn blocks_when_the_monthly_budget_is_exceeded() {
    march(async {
        let limiter = limiter(monthly_budget(0.01));
        record(&limiter, 10000.0, 1000.0, "claude", None);
        reason_contains(&limiter, "Monthly budget exceeded");
    });
}

#[test]
fn resets_the_monthly_budget_at_month_start() {
    march(async {
        let limiter = limiter(monthly_budget(0.01));
        record(&limiter, 10000.0, 1000.0, "claude", None);
        assert!(!allowed(&limiter, "user1"));
        advance(32.0 * 24.0 * 60.0 * 60.0 * 1000.0).await;
        assert!(allowed(&limiter, "user1"));
    });
}

#[test]
fn ollama_has_zero_cost() {
    march(async {
        let limiter = limiter(daily_budget(0.001));
        record(&limiter, 1_000_000.0, 1_000_000.0, "ollama", None);
        assert!(allowed(&limiter, "user1"));
    });
}

#[test]
fn returns_an_accurate_quota_snapshot() {
    march(async {
        let limiter = limiter(per_minute(10.0));
        allowed(&limiter, "user1");
        allowed(&limiter, "user2");
        record(&limiter, 100.0, 200.0, "claude", None);
        let snap = limiter.get_snapshot();
        assert_eq!(snap.tokens_today, 300.0);
        assert!(snap.cost_today > 0.0);
        assert_eq!(snap.messages_today, 2.0);
        assert_eq!(snap.active_users, 2.0);
    });
}

#[test]
fn reflects_cost_this_month() {
    march(async {
        let limiter = limiter(RateLimitOptions::default());
        record(&limiter, 1000.0, 500.0, "openai", None);
        assert!(limiter.get_snapshot().cost_this_month > 0.0);
    });
}

#[test]
fn evicts_a_drained_user_bucket_on_a_rejected_check() {
    march(async {
        let limiter = limiter(RateLimitOptions {
            messages_per_hour: Some(10.0),
            tokens_per_day: Some(1000.0),
            ..Default::default()
        });
        assert!(allowed(&limiter, "user1"));
        assert_eq!(limiter.get_snapshot().active_users, 1.0);
        record(&limiter, 600.0, 500.0, "claude", None);
        advance(3_600_001.0).await;
        assert!(!allowed(&limiter, "user1"));
        assert_eq!(limiter.get_snapshot().active_users, 0.0);
    });
}

#[test]
fn keeps_the_running_daily_token_aggregate() {
    march(async {
        let limiter = limiter(RateLimitOptions::default());
        for _ in 0..50 {
            record(&limiter, 100.0, 200.0, "claude", None);
        }
        assert_eq!(limiter.get_snapshot().tokens_today, f64::from(50 * 300));
    });
}

/// `estimateCost`: with no cached tokens the cache-aware estimate is the same sum.
fn estimate_cost(input: f64, output: f64, provider: &str) -> f64 {
    let usage = CacheableTokenUsage {
        input_tokens: input,
        output_tokens: output,
        cache_creation_input_tokens: None,
        cache_read_input_tokens: None,
        model: None,
    };
    estimate_cost_with_cache(&usage, provider)
}

#[test]
fn calculates_claude_cost() {
    close_to(estimate_cost(1_000_000.0, 1_000_000.0, "claude"), 18.0, 1);
}

#[test]
fn calculates_openai_cost() {
    close_to(estimate_cost(1_000_000.0, 1_000_000.0, "openai"), 12.5, 1);
}

#[test]
fn uses_the_default_cost_for_an_unknown_provider() {
    close_to(
        estimate_cost(1_000_000.0, 1_000_000.0, "unknown_provider"),
        12.0,
        1,
    );
}

#[test]
fn returns_zero_for_ollama() {
    assert_eq!(estimate_cost(1_000_000.0, 1_000_000.0, "ollama"), 0.0);
}

#[test]
fn handles_zero_tokens() {
    assert_eq!(estimate_cost(0.0, 0.0, "claude"), 0.0);
}

#[test]
fn prices_a_free_model_at_zero() {
    march(async {
        let limiter = limiter(RateLimitOptions::default());
        record(
            &limiter,
            1_000_000.0,
            1_000_000.0,
            "opencode",
            Some("grok-code-free"),
        );
        let snap = limiter.get_snapshot();
        assert_eq!(snap.cost_today, 0.0);
        assert_eq!(snap.cost_this_month, 0.0);
        assert_eq!(snap.tokens_today, 2_000_000.0);
    });
}

#[test]
fn prices_a_paid_model_at_the_table_rate() {
    march(async {
        let limiter = limiter(RateLimitOptions::default());
        record(
            &limiter,
            1_000_000.0,
            1_000_000.0,
            "opencode",
            Some("qwen3.6-plus"),
        );
        close_to(limiter.get_snapshot().cost_today, 3.6, 5);
    });
}

#[test]
fn does_not_spend_the_daily_budget_on_a_free_model() {
    march(async {
        let limiter = limiter(daily_budget(0.001));
        record(
            &limiter,
            1_000_000.0,
            1_000_000.0,
            "openrouter",
            Some("z-ai/glm-4.7:free"),
        );
        assert!(allowed(&limiter, "user1"));
    });
}

#[test]
fn keeps_the_provider_table_rate_without_a_model() {
    march(async {
        let limiter = limiter(RateLimitOptions::default());
        record(&limiter, 1_000_000.0, 0.0, "claude", None);
        close_to(limiter.get_snapshot().cost_today, 3.0, 5);
    });
}

fn update(limiter: &RateLimiter, field: RateLimitSettingField, value: f64) -> Result<(), String> {
    limiter
        .update_config(&[(field, Value::Number(value))])
        .map_err(|e| e.to_string())
}

#[test]
fn update_config_takes_effect_right_away() {
    march(async {
        let limiter = limiter(per_minute(0.0));
        update(&limiter, RateLimitSettingField::MessagesPerMinute, 2.0).expect("valid");
        assert!(allowed(&limiter, "u"));
        assert!(allowed(&limiter, "u"));
        assert!(!allowed(&limiter, "u"));
    });
}

#[test]
fn update_config_touches_only_the_given_fields() {
    march(async {
        let limiter = limiter(RateLimitOptions {
            messages_per_minute: Some(4.0),
            messages_per_hour: Some(40.0),
            tokens_per_day: Some(400.0),
            daily_budget_usd: Some(5.0),
            monthly_budget_usd: None,
        });
        update(&limiter, RateLimitSettingField::MessagesPerHour, 7.0).expect("valid");
        assert_eq!(
            limiter.get_config(),
            RateLimitConfig {
                messages_per_minute: 4.0,
                messages_per_hour: 7.0,
                tokens_per_day: 400.0,
                daily_budget_usd: 5.0,
                monthly_budget_usd: 0.0,
            }
        );
    });
}

#[test]
fn update_config_refuses_an_invalid_number() {
    march(async {
        let limiter = limiter(per_minute(4.0));
        let error =
            update(&limiter, RateLimitSettingField::MessagesPerMinute, -1.0).expect_err("refused");
        assert!(error.contains("messagesPerMinute"), "{error}");
        let error =
            update(&limiter, RateLimitSettingField::TokensPerDay, f64::NAN).expect_err("refused");
        assert!(error.contains("tokensPerDay"), "{error}");
        assert_eq!(limiter.get_config().messages_per_minute, 4.0);
    });
}

struct Stored(HashMap<&'static str, &'static str>);

impl RateLimitOverrideSource for Stored {
    fn get_settings_override(&self, key: &str) -> Result<Option<String>, String> {
        Ok(self.0.get(key).map(|v| (*v).to_owned()))
    }
}

fn apply(limiter: &RateLimiter, entries: &[(&'static str, &'static str)]) -> RateLimitPatch {
    let stored = Stored(entries.iter().copied().collect());
    apply_stored_rate_limit_overrides(limiter, &stored, None).expect("applied")
}

#[test]
fn a_stored_override_is_in_force_on_a_fresh_limiter() {
    march(async {
        let limiter = limiter(per_minute(60.0));
        let applied = apply(&limiter, &[("rate_limit_messages_per_minute", "2")]);
        assert_eq!(
            applied,
            vec![(RateLimitSettingField::MessagesPerMinute, 2.0)]
        );
        assert!(allowed(&limiter, "u"));
        assert!(allowed(&limiter, "u"));
        assert!(!allowed(&limiter, "u"));
    });
}

fn three_and_ninety_nine() -> RateLimiter {
    limiter(RateLimitOptions {
        messages_per_minute: Some(3.0),
        tokens_per_day: Some(99.0),
        ..Default::default()
    })
}

#[test]
fn no_stored_override_leaves_the_configured_limits() {
    march(async {
        let limiter = three_and_ninety_nine();
        assert!(apply(&limiter, &[]).is_empty());
        assert_eq!(limiter.get_config().messages_per_minute, 3.0);
        assert_eq!(limiter.get_config().tokens_per_day, 99.0);
    });
}

#[test]
fn a_corrupt_stored_value_is_ignored() {
    march(async {
        let limiter = three_and_ninety_nine();
        let applied = apply(
            &limiter,
            &[
                ("rate_limit_messages_per_minute", "not-a-number"),
                ("rate_limit_tokens_per_day", "500"),
            ],
        );
        assert_eq!(applied, vec![(RateLimitSettingField::TokensPerDay, 500.0)]);
        assert_eq!(limiter.get_config().messages_per_minute, 3.0);
        assert_eq!(limiter.get_config().tokens_per_day, 500.0);
    });
}

/// The durable ledger: each cost with the moment it was recorded.
#[derive(Default)]
struct Ledger(RefCell<Vec<(f64, f64)>>);

impl Ledger {
    fn record_cost(&self, usd: f64) {
        self.0.borrow_mut().push((sb_rt::date_now(), usd));
    }
}

impl SpendLedgerReader for Ledger {
    fn recorded_spend_since(&self, window_start: f64) -> Result<f64, String> {
        Ok(self
            .0
            .borrow()
            .iter()
            .filter(|(at, _)| *at >= window_start)
            .map(|(_, usd)| usd)
            .sum())
    }
}

#[test]
fn a_restart_keeps_the_daily_cap_blocking() {
    at_time(utc(2099, 3, 10, 12), async {
        let ledger = Ledger::default();
        ledger.record_cost(1.5);
        let limiter = RateLimiter::new(daily_budget(1.0), Some(&ledger)).expect("a limiter");
        let result = limiter.check_message_rate("u").expect("an answer");
        assert!(!result.allowed);
        assert!(
            result
                .reason
                .unwrap_or_default()
                .contains("Daily budget exceeded")
        );
    });
}

#[test]
fn earlier_spend_this_month_keeps_only_the_monthly_cap_blocking() {
    // The clock only moves forward, so the costs are recorded in calendar order.
    at_time(utc(2099, 2, 27, 9), async {
        let ledger = Ledger::default();
        ledger.record_cost(500.0); // last month: not counted
        until(utc(2099, 3, 2, 9)).await;
        ledger.record_cost(30.0);
        until(utc(2099, 3, 10, 12)).await;
        let options = RateLimitOptions {
            daily_budget_usd: Some(10.0),
            monthly_budget_usd: Some(25.0),
            ..Default::default()
        };
        let limiter = RateLimiter::new(options, Some(&ledger)).expect("a limiter");
        let snapshot = limiter.get_snapshot();
        let result = limiter.check_message_rate("u").expect("an answer");
        assert_eq!(snapshot.cost_today, 0.0);
        close_to(snapshot.cost_this_month, 30.0, 6);
        assert!(
            result
                .reason
                .unwrap_or_default()
                .contains("Monthly budget exceeded")
        );
    });
}

struct Reads(Result<f64, &'static str>);

impl SpendLedgerReader for Reads {
    fn recorded_spend_since(&self, _: f64) -> Result<f64, String> {
        self.0.map_err(str::to_owned)
    }
}

#[test]
fn seeding_never_lowers_what_was_counted() {
    at_time(utc(2099, 3, 10, 12), async {
        let limiter = limiter(daily_budget(100.0));
        record(
            &limiter,
            1_000_000.0,
            0.0,
            "claude",
            Some("claude-sonnet-4-6"),
        );
        let counted = limiter.get_snapshot().cost_today;
        assert!(counted > 0.0);
        limiter
            .seed_spend(&Reads(Ok(counted / 2.0)))
            .expect("seeded");
        assert_eq!(limiter.get_snapshot().cost_today, counted);
    });
}

#[test]
fn an_unreadable_ledger_leaves_the_counters_alone() {
    at_time(utc(2099, 3, 10, 12), async {
        let limiter = limiter(daily_budget(1.0));
        limiter
            .seed_spend(&Reads(Err("database is locked")))
            .expect("no failure");
        assert_eq!(limiter.get_snapshot().cost_today, 0.0);
        assert!(allowed(&limiter, "u"));
    });
}
