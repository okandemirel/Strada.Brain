//! `provider-health.test.ts`. The clock is virtual: `later` moves it where the original mocks
//! `Date.now`.
#![allow(clippy::unwrap_used)]

mod common;

use common::chain::world;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthEntry, ProviderHealthRegistry, ProviderHealthStatus,
    SuccessKind,
};
use sb_rt::{date_now, sleep};

const BASE: f64 = 120_000.0;
const DEGRADED: f64 = 30_000.0;
const MINUTE: f64 = 60_000.0;
const HOUR: f64 = 60.0 * MINUTE;
const EIGHT_HOURS: f64 = 8.0 * HOUR;
const DAY: f64 = 24.0 * HOUR;

fn config(degraded: f64, down: f64) -> PartialHealthConfig {
    PartialHealthConfig {
        degraded_threshold: Some(degraded),
        down_threshold: Some(down),
        degraded_cooldown_ms: Some(DEGRADED),
        down_cooldown_ms: Some(BASE),
    }
}

fn registry(degraded: f64, down: f64) -> ProviderHealthRegistry {
    ProviderHealthRegistry::new(config(degraded, down), Default::default())
}

fn plain() -> ProviderHealthRegistry {
    ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default())
}

fn trigger_down(registry: &ProviderHealthRegistry, provider: &str, threshold: usize) {
    for _ in 0..threshold {
        registry.record_failure(provider, "error");
    }
}

fn entry(registry: &ProviderHealthRegistry, name: &str) -> ProviderHealthEntry {
    registry.get_entry(name).unwrap()
}

async fn later(ms: f64) {
    sleep(ms).await;
}

#[test]
fn cooldown_escalates_on_repeated_down_cycles() {
    world(|| async {
        let registry = self::registry(2.0, 3.0);
        let now = date_now();
        trigger_down(&registry, "testprov", 3);
        assert_eq!(entry(&registry, "testprov").status(), "down");
        assert_eq!(entry(&registry, "testprov").cooldown_until(), now + BASE);
        assert_eq!(registry.get_down_episodes("testprov"), 1.0);
        later(BASE + 1.0).await;
        registry.record_success("testprov", SuccessKind::Real);

        let second = self::registry(2.0, 3.0);
        let now = date_now();
        trigger_down(&second, "prov", 3);
        assert_eq!(entry(&second, "prov").cooldown_until(), now + BASE);
        assert_eq!(second.get_down_episodes("prov"), 1.0);
        later(BASE + 1.0).await;
        second.record_failure("prov", "error again");
        assert_eq!(entry(&second, "prov").status(), "down");
        assert_eq!(
            entry(&second, "prov").cooldown_until(),
            now + BASE + 1.0 + BASE * 2.0
        );
        assert_eq!(second.get_down_episodes("prov"), 2.0);
    });
}

#[test]
fn cooldown_caps_at_max_adaptive_cooldown_ms_10_minutes() {
    world(|| async {
        let max = 10.0 * MINUTE;
        let registry = self::registry(2.0, 3.0);
        trigger_down(&registry, "prov", 3);
        assert_eq!(entry(&registry, "prov").cooldown_until(), date_now() + BASE);
        later(BASE + 1.0).await;
        for (expected, wait) in [
            (BASE * 2.0, BASE * 2.0 + 1.0),
            (BASE * 4.0, BASE * 4.0 + 1.0),
            (max, max + 1.0),
            (max, 0.0),
        ] {
            registry.record_failure("prov", "err");
            assert_eq!(
                entry(&registry, "prov").cooldown_until(),
                date_now() + expected
            );
            if wait > 0.0 {
                later(wait).await;
            }
        }
    });
}

#[test]
fn success_resets_down_episode_counter() {
    world(|| async {
        let registry = self::registry(2.0, 3.0);
        trigger_down(&registry, "prov", 3);
        assert_eq!(registry.get_down_episodes("prov"), 1.0);
        later(BASE + 1.0).await;
        registry.record_failure("prov", "err");
        assert_eq!(registry.get_down_episodes("prov"), 2.0);
        registry.record_success("prov", SuccessKind::Real);
        assert_eq!(registry.get_down_episodes("prov"), 0.0);
        assert_eq!(registry.get_status("prov"), ProviderHealthStatus::Healthy);
        later(1000.0).await;
        trigger_down(&registry, "prov", 3);
        assert_eq!(entry(&registry, "prov").cooldown_until(), date_now() + BASE);
        assert_eq!(registry.get_down_episodes("prov"), 1.0);
    });
}

#[test]
fn degraded_cooldown_is_not_affected_by_episodes() {
    world(|| async {
        let registry = self::registry(2.0, 5.0);
        trigger_down(&registry, "prov", 5);
        assert_eq!(registry.get_down_episodes("prov"), 1.0);
        later(BASE + 1.0).await;
        registry.record_failure("prov", "err");
        assert_eq!(registry.get_down_episodes("prov"), 2.0);

        trigger_down(&registry, "other", 2);
        assert_eq!(entry(&registry, "other").status(), "degraded");
        assert_eq!(
            entry(&registry, "other").cooldown_until(),
            date_now() + DEGRADED
        );
        assert_eq!(registry.get_down_episodes("other"), 0.0);

        later(DEGRADED + 1.0).await;
        registry.record_success("other", SuccessKind::Real);
        trigger_down(&registry, "other", 2);
        assert_eq!(entry(&registry, "other").status(), "degraded");
        assert_eq!(
            entry(&registry, "other").cooldown_until(),
            date_now() + DEGRADED
        );
    });
}

#[test]
fn probe_success_downgrades_to_degraded_instead_of_fully_resetting() {
    world(|| async {
        let registry = self::registry(2.0, 3.0);
        trigger_down(&registry, "prov", 3);
        assert_eq!(entry(&registry, "prov").status(), "down");
        assert_eq!(registry.get_down_episodes("prov"), 1.0);
        registry.record_success("prov", SuccessKind::Probe);
        let entry = entry(&registry, "prov");
        assert_eq!(entry.status(), "degraded");
        assert_eq!(entry.consecutive_failures(), 2.0);
        assert_eq!(entry.cooldown_until(), 0.0);
        assert_eq!(registry.get_down_episodes("prov"), 1.0);
    });
}

#[test]
fn real_success_fully_resets_to_healthy() {
    world(|| async {
        let registry = self::registry(2.0, 3.0);
        trigger_down(&registry, "prov", 3);
        assert_eq!(registry.get_down_episodes("prov"), 1.0);
        registry.record_success("prov", SuccessKind::Real);
        let entry = entry(&registry, "prov");
        assert_eq!(entry.status(), "healthy");
        assert_eq!(entry.consecutive_failures(), 0.0);
        assert_eq!(registry.get_down_episodes("prov"), 0.0);
    });
}

/// The port has no default argument: a caller with no kind passes `Real`.
#[test]
fn default_record_success_kind_is_real() {
    world(|| async {
        let registry = self::registry(2.0, 3.0);
        trigger_down(&registry, "prov", 3);
        registry.record_success("prov", SuccessKind::Real);
        assert_eq!(entry(&registry, "prov").status(), "healthy");
        assert_eq!(registry.get_down_episodes("prov"), 0.0);
    });
}

#[test]
fn probe_after_real_failure_with_1_consecutive_failure_keeps_at_degraded() {
    world(|| async {
        let registry = self::registry(2.0, 5.0);
        registry.record_failure("prov", "err");
        assert_eq!(entry(&registry, "prov").consecutive_failures(), 1.0);
        registry.record_success("prov", SuccessKind::Probe);
        assert_eq!(entry(&registry, "prov").status(), "degraded");
        assert_eq!(entry(&registry, "prov").consecutive_failures(), 1.0);
    });
}

#[test]
fn sets_status_to_down_with_5_minute_base_cooldown() {
    world(|| async {
        let registry = plain();
        let now = date_now();
        registry.record_overloaded("minimax", "HTTP 529 overloaded");
        let entry = entry(&registry, "minimax");
        assert_eq!(entry.status(), "down");
        assert_eq!(entry.cooldown_until(), now + 5.0 * MINUTE);
        assert_eq!(entry.consecutive_failures(), 1.0);
        assert_eq!(registry.get_down_episodes("minimax"), 1.0);
    });
}

#[test]
fn escalates_cooldown_on_repeated_overloads() {
    world(|| async {
        let registry = plain();
        registry.record_overloaded("minimax", "529");
        assert_eq!(
            entry(&registry, "minimax").cooldown_until(),
            date_now() + 5.0 * MINUTE
        );
        later(5.0 * MINUTE + 1.0).await;
        registry.record_overloaded("minimax", "529");
        assert_eq!(
            entry(&registry, "minimax").cooldown_until(),
            date_now() + 10.0 * MINUTE
        );
        assert_eq!(registry.get_down_episodes("minimax"), 2.0);
    });
}

#[test]
fn caps_at_max_adaptive_cooldown_ms() {
    world(|| async {
        let registry = plain();
        let max = 10.0 * MINUTE;
        for _ in 0..10 {
            registry.record_overloaded("prov", "529");
            later(max + 1.0).await;
        }
        assert!(entry(&registry, "prov").cooldown_until() <= date_now() + max);
    });
}

#[test]
fn probe_does_not_fully_reset_overload_episode_escalation() {
    world(|| async {
        let registry = plain();
        registry.record_overloaded("prov", "529");
        assert_eq!(registry.get_down_episodes("prov"), 1.0);
        later(5.0 * MINUTE + 1.0).await;
        registry.record_success("prov", SuccessKind::Probe);
        assert_eq!(registry.get_down_episodes("prov"), 1.0);
        registry.record_overloaded("prov", "529");
        assert_eq!(registry.get_down_episodes("prov"), 2.0);
        assert_eq!(
            entry(&registry, "prov").cooldown_until(),
            date_now() + 10.0 * MINUTE
        );
    });
}

#[test]
fn sizes_the_cooldown_from_the_retry_after_within_the_cap() {
    world(|| async {
        let registry = plain();
        let now = date_now();
        registry.record_quota_hard_stop(
            "opencode",
            2.0 * HOUR,
            "usage quota exhausted (resets in ~2h)",
        );
        let entry = entry(&registry, "opencode");
        assert_eq!(entry.status(), "down");
        assert_eq!(entry.cooldown_until(), now + 2.0 * HOUR);
        assert!(!registry.is_available("opencode"));
    });
}

#[test]
fn caps_an_absurd_retry_after_at_the_max_quota_cooldown_default_7d() {
    world(|| async {
        let registry = plain();
        let now = date_now();
        registry.record_quota_hard_stop(
            "opencode",
            30.0 * DAY,
            "usage quota exhausted (resets in ~30d)",
        );
        assert_eq!(
            entry(&registry, "opencode").cooldown_until(),
            now + 7.0 * DAY
        );
        registry.record_quota_hard_stop("kimi", 3.0 * DAY, "usage quota exhausted (resets in ~3d)");
        assert_eq!(entry(&registry, "kimi").cooldown_until(), now + 3.0 * DAY);
    });
}

#[test]
fn falls_back_to_the_default_quota_cooldown_when_retry_after_is_nan() {
    world(|| async {
        let registry = plain();
        let now = date_now();
        registry.record_quota_hard_stop("opencode", f64::NAN, "usage quota exhausted");
        assert_eq!(
            entry(&registry, "opencode").cooldown_until(),
            now + EIGHT_HOURS
        );
    });
}

#[test]
fn does_not_shorten_an_already_longer_active_cooldown() {
    world(|| async {
        let registry = plain();
        registry.record_quota_hard_stop("opencode", 10.0 * HOUR, "first");
        let first = entry(&registry, "opencode").cooldown_until();
        later(1000.0).await;
        registry.record_quota_hard_stop("opencode", MINUTE, "second (1m)");
        assert_eq!(entry(&registry, "opencode").cooldown_until(), first);
    });
}

#[test]
fn a_403_quota_landing_on_an_active_30s_degraded_cooldown_gets_the_full_8h() {
    world(|| async {
        let registry = plain();
        let now = date_now();
        registry.record_failure("kimi", "HTTP 500");
        registry.record_failure("kimi", "HTTP 500");
        assert_eq!(entry(&registry, "kimi").status(), "degraded");
        assert_eq!(entry(&registry, "kimi").cooldown_until(), now + DEGRADED);
        registry.record_quota_exhausted("kimi", "HTTP 403: quota exceeded");
        assert_eq!(entry(&registry, "kimi").status(), "down");
        assert_eq!(entry(&registry, "kimi").cooldown_until(), now + EIGHT_HOURS);
    });
}

#[test]
fn the_single_provider_15m_variant_likewise_replaces_a_shorter_active_cooldown() {
    world(|| async {
        let registry = plain();
        let now = date_now();
        registry.record_failure("kimi", "HTTP 500");
        registry.record_failure("kimi", "HTTP 500");
        registry.record_quota_exhausted_short("kimi", "HTTP 403: quota exceeded");
        assert_eq!(
            entry(&registry, "kimi").cooldown_until(),
            now + 15.0 * MINUTE
        );
    });
}

#[test]
fn still_does_not_shorten_an_already_longer_active_cooldown() {
    world(|| async {
        let registry = plain();
        registry.record_quota_hard_stop("kimi", 3.0 * DAY, "resets in ~3d");
        let first = entry(&registry, "kimi").cooldown_until();
        later(1000.0).await;
        registry.record_quota_exhausted("kimi", "HTTP 403: quota exceeded");
        assert_eq!(entry(&registry, "kimi").cooldown_until(), first);
        registry.record_quota_exhausted_short("kimi", "HTTP 403: quota exceeded");
        assert_eq!(entry(&registry, "kimi").cooldown_until(), first);
    });
}

#[test]
fn keeps_the_8h_quota_bench_and_its_reason_through_a_later_generic_failure() {
    world(|| async {
        let registry = plain();
        registry.record_quota_exhausted("kimi", "HTTP 403: quota exceeded");
        let until = entry(&registry, "kimi").cooldown_until();
        later(1000.0).await;
        registry.record_failure("kimi", "terminated");
        let entry = entry(&registry, "kimi");
        assert_eq!(entry.status(), "down");
        assert_eq!(entry.cooldown_until(), until);
        assert!(entry.cooldown_until() - date_now() > EIGHT_HOURS - 2000.0);
        assert!(
            entry
                .last_error()
                .unwrap()
                .to_string_lossy()
                .contains("quota")
        );
        assert_eq!(entry.consecutive_failures(), 2.0);
    });
}

#[test]
fn keeps_the_quota_bench_through_an_overload_503_and_a_single_provider_overload() {
    world(|| async {
        let registry = plain();
        registry.record_quota_exhausted("kimi", "HTTP 403: quota exceeded");
        let until = entry(&registry, "kimi").cooldown_until();
        later(1000.0).await;
        registry.record_overloaded("kimi", "HTTP 503");
        assert_eq!(entry(&registry, "kimi").cooldown_until(), until);
        registry.record_overloaded_short("kimi", "HTTP 503");
        assert_eq!(entry(&registry, "kimi").cooldown_until(), until);
        assert!(!registry.is_available("kimi"));
    });
}

#[test]
fn keeps_a_multi_day_hard_stop_through_a_later_credential_rejection() {
    world(|| async {
        let registry = plain();
        registry.record_quota_hard_stop("kimi", 3.0 * DAY, "resets in ~3d");
        let until = entry(&registry, "kimi").cooldown_until();
        later(1000.0).await;
        registry
            .record_credential_rejected("kimi", "HTTP 401", None)
            .unwrap();
        assert_eq!(entry(&registry, "kimi").cooldown_until(), until);
    });
}

#[test]
fn a_real_success_still_clears_the_bench_and_an_expired_bench_no_longer_holds() {
    world(|| async {
        let registry = plain();
        registry.record_quota_exhausted("kimi", "HTTP 403: quota exceeded");
        later(EIGHT_HOURS + 1.0).await;
        registry.record_failure("kimi", "HTTP 500");
        assert!(entry(&registry, "kimi").cooldown_until() < date_now() + EIGHT_HOURS);
        registry.record_quota_exhausted("kimi", "HTTP 403: quota exceeded");
        registry.record_success("kimi", SuccessKind::Real);
        assert_eq!(entry(&registry, "kimi").status(), "healthy");
        assert!(registry.is_available("kimi"));
    });
}

#[test]
fn returns_false_when_no_providers_are_tracked() {
    world(|| async { assert!(!plain().are_all_unavailable()) });
}

#[test]
fn returns_false_when_at_least_one_provider_is_available() {
    world(|| async {
        let registry = self::registry(2.0, 3.0);
        trigger_down(&registry, "prov-a", 3);
        registry.record_failure("prov-b", "transient");
        registry.record_success("prov-b", SuccessKind::Real);
        assert!(!registry.are_all_unavailable());
    });
}

#[test]
fn returns_true_when_all_tracked_providers_are_in_cooldown() {
    world(|| async {
        let registry = self::registry(2.0, 3.0);
        trigger_down(&registry, "prov-a", 3);
        trigger_down(&registry, "prov-b", 3);
        assert!(registry.are_all_unavailable());
    });
}

#[test]
fn returns_false_when_cooldown_has_expired() {
    world(|| async {
        let registry = self::registry(2.0, 3.0);
        trigger_down(&registry, "prov", 3);
        assert!(registry.are_all_unavailable());
        later(120_001.0).await;
        assert!(!registry.are_all_unavailable());
    });
}

#[test]
fn returns_true_when_provider_is_degraded_with_active_cooldown() {
    world(|| async {
        let registry = self::registry(2.0, 5.0);
        trigger_down(&registry, "prov", 2);
        assert!(registry.are_all_unavailable());
    });
}

#[test]
fn returns_false_when_degraded_cooldown_has_expired() {
    world(|| async {
        let registry = self::registry(2.0, 5.0);
        trigger_down(&registry, "prov", 2);
        assert!(registry.are_all_unavailable());
        later(30_001.0).await;
        assert!(!registry.are_all_unavailable());
    });
}

#[test]
fn ignores_a_healthy_chain_alias_when_every_real_member_is_in_cooldown() {
    world(|| async {
        let registry = plain();
        let alias = "chain(OpenAI→OpenCode (Zen/Go))";
        registry.record_failure(alias, "stall");
        registry.record_success(alias, SuccessKind::Real);
        assert!(registry.is_available(alias));
        registry.record_quota_exhausted("openai", "HTTP 403 quota");
        registry.record_quota_exhausted("opencode", "HTTP 403 quota");
        assert!(registry.are_all_unavailable());
    });
}

#[test]
fn returns_false_when_the_only_entries_are_chain_aliases_nothing_was_measured() {
    world(|| async {
        let registry = plain();
        for _ in 0..5 {
            registry.record_failure("chain(openai→opencode)", "stall");
        }
        assert!(!registry.is_available("chain(openai→opencode)"));
        assert!(!registry.are_all_unavailable());
    });
}

fn suggest(registry: &ProviderHealthRegistry) -> Option<f64> {
    registry.suggest_recovery_wait_ms(date_now(), None)
}

#[test]
fn returns_null_when_no_providers_are_tracked() {
    world(|| async { assert_eq!(suggest(&plain()), None) });
}

#[test]
fn returns_null_when_at_least_one_provider_is_available_use_it_no_wait() {
    world(|| async {
        let registry = self::registry(2.0, 3.0);
        trigger_down(&registry, "prov-a", 3);
        registry.record_failure("prov-b", "transient");
        registry.record_success("prov-b", SuccessKind::Real);
        assert_eq!(suggest(&registry), None);
    });
}

#[test]
fn returns_the_bounded_wait_when_all_cooled_and_soonest_recovery_is_imminent() {
    world(|| async {
        let registry = self::registry(2.0, 5.0);
        trigger_down(&registry, "prov", 2);
        assert_eq!(suggest(&registry), Some(30_000.0));
    });
}

#[test]
fn returns_null_when_the_soonest_recovery_is_beyond_the_wait_window() {
    world(|| async {
        let registry = self::registry(2.0, 5.0);
        trigger_down(&registry, "prov", 5);
        assert_eq!(suggest(&registry), None);
    });
}

#[test]
fn returns_the_smaller_remaining_cooldown_across_multiple_cooled_providers() {
    world(|| async {
        let registry = self::registry(2.0, 5.0);
        trigger_down(&registry, "prov-a", 2);
        later(10_000.0).await;
        trigger_down(&registry, "prov-b", 2);
        assert_eq!(suggest(&registry), Some(20_000.0));
    });
}

#[test]
fn honours_provider_health_recovery_wait_ms_to_widen_the_window() {
    world(|| async {
        let env = [(
            "PROVIDER_HEALTH_RECOVERY_WAIT_MS".to_owned(),
            "200000".to_owned(),
        )];
        let registry = ProviderHealthRegistry::new(config(2.0, 5.0), env.into_iter().collect());
        trigger_down(&registry, "prov", 5);
        assert!(suggest(&registry).unwrap() > 60_000.0);
    });
}

/// The original lengthens the cooldown by writing into the entry it was handed; an entry here
/// is a copy, so a 10-minute hard stop earns the same state.
#[test]
fn scopes_the_decision_to_the_given_provider_set_ignores_out_of_scope_providers() {
    world(|| async {
        let registry = self::registry(2.0, 5.0);
        let now = date_now();
        trigger_down(&registry, "chain-prov", 5);
        registry.record_quota_hard_stop("chain-prov", 10.0 * MINUTE, "error");
        assert_eq!(
            entry(&registry, "chain-prov").cooldown_until(),
            now + 10.0 * MINUTE
        );
        trigger_down(&registry, "other-prov", 2);
        assert!(registry.suggest_recovery_wait_ms(now, None).is_some());
        let scope = ["chain-prov".to_owned()];
        assert_eq!(registry.suggest_recovery_wait_ms(now, Some(&scope)), None);
    });
}

#[test]
fn returns_null_when_a_scoped_provider_is_untracked_fresh_available_no_wait() {
    world(|| async {
        let registry = self::registry(2.0, 5.0);
        trigger_down(&registry, "cooled", 5);
        let scope = ["cooled".to_owned(), "fresh".to_owned()];
        assert_eq!(
            registry.suggest_recovery_wait_ms(date_now(), Some(&scope)),
            None
        );
    });
}

#[test]
fn returns_true_for_providers_with_expired_cooldown_and_failures() {
    world(|| async {
        let registry = self::registry(2.0, 5.0);
        trigger_down(&registry, "test-provider", 5);
        let entry = entry(&registry, "test-provider");
        assert_eq!(entry.status(), "down");
        assert_eq!(entry.consecutive_failures(), 5.0);
        assert!(!registry.is_recovering("test-provider"));
        later(entry.cooldown_until() + 1.0 - date_now()).await;
        assert!(registry.is_recovering("test-provider"));
    });
}

#[test]
fn returns_false_for_healthy_providers() {
    world(|| async {
        let registry = plain();
        assert!(!registry.is_recovering("unknown-provider"));
        registry.record_failure("good-provider", "transient");
        registry.record_success("good-provider", SuccessKind::Real);
        assert!(!registry.is_recovering("good-provider"));
    });
}

#[test]
fn returns_false_for_providers_still_in_cooldown() {
    world(|| async {
        let registry = self::registry(2.0, 5.0);
        trigger_down(&registry, "cooling-provider", 5);
        let entry = entry(&registry, "cooling-provider");
        assert_eq!(entry.status(), "down");
        assert!(entry.cooldown_until() > date_now());
        assert!(!registry.is_recovering("cooling-provider"));
    });
}

#[test]
fn disable_thinking_is_thinking_disabled_enable_thinking_lifecycle() {
    world(|| async {
        let registry = plain();
        assert!(!registry.is_thinking_disabled("MiniMax"));
        registry.disable_thinking("MiniMax");
        assert!(registry.is_thinking_disabled("MiniMax"));
        assert!(registry.is_thinking_disabled("minimax"));
        registry.enable_thinking("MiniMax");
        assert!(!registry.is_thinking_disabled("MiniMax"));
    });
}

#[test]
fn requires_3_consecutive_successes_to_re_enable() {
    world(|| async {
        let registry = plain();
        registry.disable_thinking("test");
        assert!(!registry.record_thinking_success("test"));
        assert!(!registry.record_thinking_success("test"));
        assert!(registry.record_thinking_success("test"));
    });
}

#[test]
fn resets_success_counter_on_failure() {
    world(|| async {
        let registry = plain();
        registry.disable_thinking("test");
        registry.record_thinking_success("test");
        registry.record_thinking_success("test");
        registry.reset_thinking_success_counter("test");
        assert!(!registry.record_thinking_success("test"));
        assert!(!registry.record_thinking_success("test"));
        assert!(registry.record_thinking_success("test"));
    });
}

#[test]
fn clear_provider_state_removes_all_state_including_thinking() {
    world(|| async {
        let registry = plain();
        registry.disable_thinking("test");
        registry.record_failure("test", "some error");
        registry.clear_provider_state("test");
        assert!(!registry.is_thinking_disabled("test"));
        assert!(registry.is_available("test"));
    });
}

#[test]
fn counts_the_failures_recorded_since_a_moment_after_the_provider_recovers() {
    world(|| async {
        let health = plain();
        let start = date_now();
        health.record_failure("opencode", "sent no response within 300000ms");
        health.record_failure("opencode2", "sent no response within 300000ms");
        assert_eq!(ProviderHealthRegistry::failures_since(start), 2);
        health.record_success("opencode", SuccessKind::Real);
        assert_eq!(
            health
                .get_entry("opencode")
                .map_or(0.0, |e| e.consecutive_failures()),
            0.0
        );
        assert_eq!(ProviderHealthRegistry::failures_since(start), 2);
        assert_eq!(
            ProviderHealthRegistry::failures_since(date_now() + 1000.0),
            0
        );
    });
}

#[test]
fn counts_every_failure_class_not_only_the_generic_one_audit_providers_5() {
    world(|| async {
        let health = ProviderHealthRegistry::new(
            PartialHealthConfig {
                down_threshold: Some(2.0),
                ..PartialHealthConfig::default()
            },
            Default::default(),
        );
        let start = date_now();
        let since = || ProviderHealthRegistry::failures_since(start);
        health.record_overloaded("p1", "503 overloaded");
        assert_eq!(since(), 1, "overloaded");
        health.record_overloaded_short("p2", "429 rate limited");
        assert_eq!(since(), 2, "overloaded short");
        health
            .record_credential_rejected("p3", "401", None)
            .unwrap();
        assert_eq!(since(), 3, "credential");
        health.record_quota_exhausted("p4", "403 quota");
        assert_eq!(since(), 4, "quota");
        health.record_free_tier_exhausted("p5", "FreeUsageLimitError");
        assert_eq!(since(), 5, "free tier");
        health.record_quota_exhausted_short("p6", "403 quota");
        assert_eq!(since(), 6, "quota short");
        health.record_quota_hard_stop("p7", HOUR, "429 resets in 1h");
        assert_eq!(since(), 7, "hard stop");

        health.record_failure("p8", "timeout");
        health.record_failure("p8", "timeout");
        assert_eq!(since(), 9);
        health.record_success("p1", SuccessKind::Probe);
        health.record_success("p2", SuccessKind::Real);
        assert_eq!(since(), 9);
    });
}
