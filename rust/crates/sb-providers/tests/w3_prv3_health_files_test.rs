//! `health-persistence.test.ts`, `health-name-agreement.test.ts`, `seat-identity.test.ts` and
//! `every-record-persists.test.ts`.
#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;

use common::chain::{health, logged, world};
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry, ProviderHealthStatus,
};
use sb_providers::agents::providers::provider_identity::canonicalize_provider_name;
use sb_replay::TempDir;
use sb_rt::{date_now, sleep};

const QUOTA: &str =
    "API error 403: {\"error\":{\"message\":\"You have reached your usage limit\"}}";
const KIMI_QUOTA: &str = "Kimi (Moonshot) API error 403: {\"error\":{\"message\":\"You have reached your usage limit\"}}";
const ERROR: &str = "API error 403: quota exhausted for this billing cycle";

fn health_file() -> (TempDir, String) {
    let dir = TempDir::new().unwrap();
    let file = dir.join("provider-health.json");
    (dir, file)
}

fn loaded(file: &str) -> ProviderHealthRegistry {
    let registry = health();
    registry.load(file);
    registry
}

fn text(file: &str) -> String {
    std::fs::read_to_string(file).unwrap()
}

// ─── health-persistence ──────────────────────────────────────────────────────

#[test]
fn writes_a_quota_exhaustion_the_moment_it_happens_not_at_shutdown() {
    world(|| async {
        let (_dir, file) = health_file();
        loaded(&file).record_quota_exhausted("kimi", QUOTA);
        assert!(Path::new(&file).exists());
        assert!(text(&file).contains("kimi"));
    });
}

#[test]
fn hands_the_cooldown_to_the_next_process() {
    world(|| async {
        let (_dir, file) = health_file();
        loaded(&file).record_quota_exhausted("kimi", QUOTA);
        let second = loaded(&file);
        assert!(!second.is_available("kimi"));
        assert_eq!(second.get_status("kimi"), ProviderHealthStatus::Down);
    });
}

#[test]
fn writes_nothing_when_no_path_was_ever_given() {
    world(|| async {
        let registry = health();
        registry.record_quota_exhausted("kimi", QUOTA);
        assert!(!registry.is_available("kimi"));
    });
}

#[test]
fn leaves_a_healthy_provider_available_across_processes() {
    world(|| async {
        let (_dir, file) = health_file();
        loaded(&file).record_quota_exhausted("kimi", QUOTA);
        assert!(loaded(&file).is_available("opencode"));
    });
}

#[test]
fn hands_the_down_episode_escalation_to_the_next_process() {
    world(|| async {
        let (_dir, file) = health_file();
        let new = || {
            let registry = ProviderHealthRegistry::new(
                PartialHealthConfig {
                    degraded_threshold: Some(2.0),
                    down_threshold: Some(3.0),
                    degraded_cooldown_ms: Some(30_000.0),
                    down_cooldown_ms: Some(120_000.0),
                },
                Default::default(),
            );
            registry.load(&file);
            registry
        };
        let first = new();
        for _ in 0..3 {
            first.record_failure("Kimi (Moonshot)", "err");
        }
        sleep(120_001.0).await;
        first.record_failure("Kimi (Moonshot)", "err");
        assert_eq!(first.get_down_episodes("kimi"), 2.0);
        let entry = first.get_entry("kimi").unwrap();
        assert_eq!(entry.cooldown_until(), date_now() + 240_000.0);

        let second = new();
        assert_eq!(second.get_down_episodes("kimi"), 2.0);
        assert_eq!(
            second.get_entry("kimi").unwrap().consecutive_failures(),
            entry.consecutive_failures()
        );
        sleep(240_001.0).await;
        second.record_failure("kimi", "err");
        assert_eq!(
            second.get_entry("kimi").unwrap().cooldown_until(),
            date_now() + 480_000.0
        );
    });
}

// ─── health-name-agreement ───────────────────────────────────────────────────

#[test]
fn answers_the_canonical_name_the_assigner_actually_asks() {
    world(|| async {
        let registry = health();
        registry.record_quota_exhausted("Kimi (Moonshot)", KIMI_QUOTA);
        let asked = canonicalize_provider_name(Some("Kimi (Moonshot)"))
            .unwrap_or_else(|| "Kimi (Moonshot)".to_owned());
        assert_eq!(asked, "kimi");
        assert!(!registry.is_available(&asked));
    });
}

#[test]
fn agrees_whichever_spelling_either_side_happens_to_hold() {
    world(|| async {
        let registry = health();
        registry.record_quota_exhausted("kimi", KIMI_QUOTA);
        for spelling in ["kimi", "Kimi (Moonshot)", "kimi (moonshot)", "  KIMI  "] {
            assert!(!registry.is_available(spelling), "{spelling}");
        }
    });
}

#[test]
fn still_tracks_a_provider_it_has_never_heard_of() {
    world(|| async {
        let registry = health();
        registry.record_quota_exhausted("some-private-gateway", KIMI_QUOTA);
        assert!(!registry.is_available("some-private-gateway"));
        assert!(!registry.is_available("Some-Private-Gateway"));
        assert!(registry.is_available("another-gateway"));
    });
}

#[test]
fn reads_a_file_written_under_the_old_display_name_key() {
    world(|| async {
        let (_dir, file) = health_file();
        let quoted = KIMI_QUOTA.replace('"', "\\\"");
        std::fs::write(
            &file,
            format!(
                "{{\"entries\":[[\"kimi (moonshot)\",{{\"status\":\"down\",\"consecutiveFailures\":1,\"lastFailureAt\":1787337018432,\"lastError\":\"{quoted}\",\"cooldownUntil\":4102444800000}}]],\"thinkingDisabled\":[],\"thinkingCounters\":[]}}"
            ),
        )
        .unwrap();
        assert!(!loaded(&file).is_available("kimi"));
    });
}

// ─── seat-identity ───────────────────────────────────────────────────────────

const GO: &str = "https://opencode.ai/zen/go/v1|omen-alpha";
const ZEN: &str = "https://opencode.ai/zen/v1|laguna-s-2.1-free";
const GO_URL: &str = "https://opencode.ai/zen/go/v1";

fn reconcile(registry: &ProviderHealthRegistry, seat: &str, identity: &str) -> Vec<String> {
    registry.reconcile_seat_identities(&[(seat.to_owned(), identity.to_owned())])
}

fn identity(url: &str, model: &str, key: &str) -> String {
    ProviderHealthRegistry::seat_identity(Some(url), Some(model), Some(key))
}

#[test]
fn stamps_an_unstamped_entry_instead_of_clearing_it() {
    world(|| async {
        let registry = health();
        registry.record_quota_exhausted("seat-a", "17d wall");
        assert!(reconcile(&registry, "seat-a", GO).is_empty());
        assert!(!registry.is_available("seat-a"));
    });
}

#[test]
fn keeps_the_bench_when_the_seat_has_not_moved() {
    world(|| async {
        let registry = health();
        registry.record_quota_exhausted("seat-b", "17d wall");
        reconcile(&registry, "seat-b", GO);
        assert!(reconcile(&registry, "seat-b", GO).is_empty());
        assert!(!registry.is_available("seat-b"));
    });
}

#[test]
fn forgets_the_bench_when_the_seat_now_calls_somewhere_else() {
    world(|| async {
        let registry = health();
        registry.record_quota_exhausted("seat-c", "17d wall");
        reconcile(&registry, "seat-c", GO);
        assert_eq!(reconcile(&registry, "seat-c", ZEN), ["seat-c"]);
        assert!(registry.is_available("seat-c"));
    });
}

#[test]
fn the_stamp_survives_the_next_failure() {
    world(|| async {
        let registry = health();
        registry.record_quota_exhausted("seat-a", "17d wall");
        reconcile(&registry, "seat-a", GO);
        registry.record_failure("seat-a", "another failure");
        assert_eq!(reconcile(&registry, "seat-a", ZEN), ["seat-a"]);
    });
}

#[test]
fn the_identity_changes_with_the_key_and_never_carries_key_material() {
    world(|| async {
        let old = format!("{}-OLDKEY-0123456789", "sk");
        let new = format!("{}-NEWKEY-0123456789", "sk");
        let a = identity(GO_URL, "deepseek-flash", &old);
        let b = identity(GO_URL, "deepseek-flash", &new);
        assert_ne!(a, b);
        assert!(a.starts_with(&format!("{GO_URL}|deepseek-flash|")));
        assert!(!a.contains("OLDKEY"));
        assert_eq!(identity(GO_URL, "deepseek-flash", &old), a);
    });
}

#[test]
fn a_rotated_key_clears_the_bench_the_old_key_earned() {
    world(|| async {
        let registry = health();
        let old = identity(GO_URL, "deepseek-flash", "sk-old");
        reconcile(&registry, "seat-k", &old);
        registry
            .record_credential_rejected("seat-k", "401 Invalid API key", None)
            .unwrap();
        assert!(!registry.is_available("seat-k"));
        let rotated = identity(GO_URL, "deepseek-flash", "sk-new");
        assert_eq!(reconcile(&registry, "seat-k", &rotated), ["seat-k"]);
        assert!(registry.is_available("seat-k"));
    });
}

#[test]
fn a_chain_spelled_anthropic_reconciles_the_bench_claude_records_under_claude() {
    world(|| async {
        let fresh = health();
        let url = "https://api.anthropic.com";
        reconcile(&fresh, "anthropic", &identity(url, "m", "sk-old"));
        fresh
            .record_credential_rejected("claude", "401 invalid x-api-key", None)
            .unwrap();
        assert!(!fresh.is_available("claude"));
        let rotated = identity(url, "m", "sk-new");
        assert_eq!(reconcile(&fresh, "anthropic", &rotated), ["claude"]);
        assert!(fresh.is_available("claude"));
        assert!(fresh.is_available("anthropic"));
    });
}

#[test]
fn a_stamp_from_before_the_fingerprint_existed_is_upgraded_not_cleared_when_endpoint_and_model_still_match()
 {
    world(|| async {
        let registry = health();
        reconcile(&registry, "seat-u", &format!("{GO_URL}|deepseek-flash"));
        registry.record_quota_exhausted("seat-u", "quota");
        assert!(!registry.is_available("seat-u"));
        let with_key = identity(GO_URL, "deepseek-flash", "sk-any");
        assert!(reconcile(&registry, "seat-u", &with_key).is_empty());
        assert!(!registry.is_available("seat-u"));
        let rotated = identity(GO_URL, "deepseek-flash", "sk-other");
        assert_eq!(reconcile(&registry, "seat-u", &rotated), ["seat-u"]);
    });
}

#[test]
fn saves_atomically_no_partial_file_is_ever_at_the_path_and_a_corrupt_file_is_reported_not_swallowed()
 {
    world(|| async {
        let (dir, file) = health_file();
        let registry = loaded(&file);
        registry.record_quota_exhausted("seat-atomic", "quota");
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["provider-health.json"]);
        assert!(text(&file).contains("\"seat-atomic\""));
        std::fs::write(&file, "{\"entries\": [[\"x\", {").unwrap();
        registry.load(&file);
        assert!(!logged("warn", "Provider health file could not be read").is_empty());
    });
}

// ─── every-record-persists ───────────────────────────────────────────────────

fn reaches_the_file(record: fn(&ProviderHealthRegistry)) {
    world(move || async move {
        let (_dir, file) = health_file();
        record(&loaded(&file));
        assert!(Path::new(&file).exists());
        assert!(text(&file).contains("kimi"));
    });
}

#[test]
fn record_failure_reaches_the_file() {
    reaches_the_file(|r| r.record_failure("kimi", ERROR));
}

#[test]
fn record_overloaded_reaches_the_file() {
    reaches_the_file(|r| r.record_overloaded("kimi", "API error 529"));
}

#[test]
fn record_overloaded_short_reaches_the_file() {
    reaches_the_file(|r| r.record_overloaded_short("kimi", "API error 529"));
}

#[test]
fn record_quota_exhausted_reaches_the_file() {
    reaches_the_file(|r| r.record_quota_exhausted("kimi", ERROR));
}

#[test]
fn record_quota_exhausted_short_reaches_the_file() {
    reaches_the_file(|r| r.record_quota_exhausted_short("kimi", ERROR));
}

#[test]
fn record_quota_hard_stop_reaches_the_file() {
    reaches_the_file(|r| r.record_quota_hard_stop("kimi", 60_000.0, ERROR));
}

#[test]
fn hands_the_state_to_the_next_process_which_is_the_whole_point() {
    world(|| async {
        let (_dir, file) = health_file();
        let registry = loaded(&file);
        for _ in 0..5 {
            registry.record_failure("kimi", ERROR);
        }
        let before = registry.get_status("kimi");
        let next = loaded(&file);
        assert_ne!(before, ProviderHealthStatus::Healthy);
        assert_eq!(next.get_status("kimi"), before);
    });
}

#[test]
fn writes_nothing_when_no_path_was_given() {
    world(|| async {
        health().record_failure("kimi", ERROR);
    });
}
