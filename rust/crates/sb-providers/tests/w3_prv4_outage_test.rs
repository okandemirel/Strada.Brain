//! `agents/providers/provider-outage.test.ts`, `provider-outage-describe.test.ts` and
//! `provider-outage-down.test.ts`. Where the original rewrites an entry's `cooldownUntil`, the
//! virtual clock is moved to the instant that makes it lapsed by the same amount.
#![allow(clippy::unwrap_used, clippy::float_cmp)]

mod common;
#[path = "common/w3_prv4_manager.rs"]
mod manager;

use common::chain::*;
use manager::{Setup, key, keyed, names};
use sb_providers::agents::providers::provider_health::{ProviderHealthRegistry, SuccessKind};
use sb_providers::agents::providers::provider_outage::*;
use sb_providers::agents::providers::provider_registry::{ProviderConfig, create_provider};
use sb_rt::{date_now, sleep};

fn live(chain: &[&str]) {
    set_live_chain_member_names(&names(chain));
}

fn cooldown_until(registry: &ProviderHealthRegistry, name: &str) -> f64 {
    registry.get_entry(name).unwrap().cooldown_until()
}

async fn sleep_until(at: f64) {
    sleep(at - date_now()).await;
}

fn waiting(registry: &ProviderHealthRegistry) -> f64 {
    all_providers_cooling_down_ms(registry)
}

// ── provider-outage-describe.test.ts ───────────────────────────────────────

/// `/d-quota [a-z]+ for [\d.]+h/`.
fn states_hours(text: &str, name: &str) -> bool {
    text.split(&format!("{name} ")).skip(1).any(|rest| {
        let Some((status, rest)) = rest.split_once(" for ") else {
            return false;
        };
        let after = rest.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
        !status.is_empty()
            && status.chars().all(|c| c.is_ascii_lowercase())
            && after != rest
            && after.starts_with('h')
    })
}

#[test]
fn names_each_member_and_how_long_it_is_out() {
    world(|| async {
        let registry = health();
        registry.record_quota_exhausted("d-quota", "Monthly usage limit reached");
        registry.record_overloaded("d-short", "429");
        live(&["d-quota", "d-short"]);

        let text = describe_provider_outage(&registry, None);
        assert!(text.contains("every configured provider is unavailable"));
        assert!(text.contains("d-quota"));
        assert!(text.contains("d-short"));
        assert!(states_hours(&text, "d-quota"), "{text}");
    });
}

#[test]
fn ignores_providers_that_are_not_live_chain_members() {
    world(|| async {
        let registry = health();
        registry.record_quota_exhausted("d-quota", "quota");
        registry.record_quota_exhausted("d-ok", "quota");
        live(&["d-quota"]);
        let text = describe_provider_outage(&registry, None);
        assert!(text.contains("d-quota"));
        assert!(!text.contains("d-ok"));
    });
}

#[test]
fn says_it_trimmed_the_list_instead_of_capping_it_silently() {
    world(|| async {
        let registry = health();
        let all = ["d-x1", "d-x2", "d-x3", "d-x4", "d-x5"];
        for name in all {
            registry.record_quota_exhausted(name, "quota");
        }
        live(&all);
        assert!(describe_provider_outage(&registry, None).contains("+1 more"));
    });
}

#[test]
fn returns_empty_when_no_chain_member_is_declared_so_a_caller_can_fall_back() {
    world(|| async {
        let registry = health();
        // The registry holds an entry, so that the declaration is what leaves it out.
        registry.record_quota_exhausted("d-quota", "quota");
        live(&[]);
        live(&["d-nothing-here"]);
        assert_eq!(describe_provider_outage(&registry, None), "");
    });
}

// ── provider-outage-down.test.ts ───────────────────────────────────────────

const DOWN: [&str; 2] = ["od-a", "od-b"];

/// Every member marked down, its cooldown lapsed a second ago.
async fn downed(registry: &ProviderHealthRegistry, error: &str) {
    for name in DOWN {
        for _ in 0..6 {
            registry.record_failure(name, error);
        }
    }
    let last = DOWN
        .iter()
        .map(|name| cooldown_until(registry, name))
        .fold(0.0, f64::max);
    sleep_until(last + 1000.0).await;
}

#[test]
fn still_reports_an_outage_when_every_chain_member_is_down() {
    world(|| async {
        let registry = health();
        downed(&registry, "429 FreeUsageLimitError").await;
        live(&DOWN);

        assert!(waiting(&registry) > 0.0);
    });
}

#[test]
fn reports_capacity_as_soon_as_one_member_recovers() {
    world(|| async {
        let registry = health();
        downed(&registry, "429").await;
        registry.record_success(DOWN[0], SuccessKind::Real);
        live(&DOWN);

        assert_eq!(waiting(&registry), 0.0);
    });
}

// ── provider-outage.test.ts ────────────────────────────────────────────────

#[test]
fn a_declared_chain_member_with_no_health_entry_is_available_capacity() {
    world(|| async {
        let registry = health();
        registry.record_overloaded("p-cool", "quota");
        live(&["p-cool", "p-fresh"]);
        assert_eq!(waiting(&registry), 0.0);
    });
}

#[test]
fn matches_a_chain_declared_as_anthropic_to_the_health_claude_records_under_claude_prv_18() {
    world(|| async {
        let registry = health();
        registry.record_quota_exhausted("claude", "HTTP 403: quota exceeded");
        registry.record_quota_exhausted("p-other", "HTTP 403: quota exceeded");
        live(&["anthropic", "p-other"]);
        assert!(waiting(&registry) > 60.0 * 60.0 * 1000.0);
        live(&["Anthropic Claude", "p-other"]);
        assert!(waiting(&registry) > 60.0 * 60.0 * 1000.0);
    });
}

#[test]
fn still_reports_the_wait_when_every_declared_member_is_cooling() {
    world(|| async {
        let registry = health();
        registry.record_overloaded("p-cool", "quota");
        registry.record_overloaded("p-other", "quota");
        live(&["p-cool", "p-other"]);
        assert!(waiting(&registry) > 0.0);
    });
}

#[test]
fn a_member_whose_cooldown_lapsed_reads_as_down_only_for_a_short_grace_then_as_capacity_to_probe() {
    world(|| async {
        let registry = health();
        registry.record_overloaded("p-cool", "quota");
        // Benched a minute later, so that only `p-cool` has lapsed when it is read.
        sleep(60_000.0).await;
        registry.record_overloaded("p-other", "quota");
        live(&["p-cool", "p-other"]);
        let lapses = cooldown_until(&registry, "p-cool");

        sleep_until(lapses + 5_000.0).await;
        assert!(cooldown_until(&registry, "p-other") > date_now());
        let wait = waiting(&registry);
        assert!(wait > 0.0);
        assert!(wait <= LAPSED_DOWN_GRACE_MS, "{wait}");

        sleep_until(lapses + 5.0 * 60_000.0).await;
        assert_eq!(waiting(&registry), 0.0);
    });
}

#[test]
fn an_available_member_short_circuits_to_0() {
    world(|| async {
        let registry = health();
        registry.record_overloaded("p-cool", "quota");
        registry.record_success("p-other", SuccessKind::Real);
        live(&["p-cool", "p-other"]);
        assert_eq!(waiting(&registry), 0.0);
    });
}

#[test]
fn createprovider_labels_each_registry_name_separately_opencode_vs_opencode2() {
    world(|| async {
        let setup = Setup::new();
        let name = |seat: &str, tail: &str| {
            create_provider(
                &ProviderConfig {
                    name: seat.to_owned(),
                    credential: keyed(&key(tail)),
                    ..ProviderConfig::default()
                },
                &setup.deps(),
            )
            .unwrap()
            .name()
        };
        let a = name("opencode", "a");
        let b = name("opencode2", "b");
        let c = name("opencode3", "c");
        assert_ne!(a, b);
        assert_ne!(b, c);
    });
}

#[test]
fn is_infinity_with_no_failure_on_record_and_the_age_of_the_newest_chain_member_failure_otherwise_a_probe_success_does_not_erase_it()
 {
    world(|| async {
        let registry = health();
        live(&["p-cool", "p-other"]);
        let since = |now| ms_since_newest_provider_failure(&registry, now);
        assert_eq!(since(None), f64::INFINITY);
        registry.record_failure("p-cool", "provider-stall");
        let t = date_now();
        assert!(since(Some(t + 90_000.0)) >= 90_000.0);
        assert!(since(Some(t + 90_000.0)) < 95_000.0);
        registry.record_success("p-cool", SuccessKind::Probe);
        assert!(since(Some(t + 90_000.0)) < 95_000.0);
        // A real success since the failure means the provider answered.
        registry.record_success("p-cool", SuccessKind::Real);
        assert_eq!(since(Some(t + 90_000.0)), f64::INFINITY);
        // A failure outside the live chain is not this chain's outage.
        registry.record_failure("p-fresh", "boom");
        live(&["p-other"]);
        assert_eq!(since(None), f64::INFINITY);
    });
}
