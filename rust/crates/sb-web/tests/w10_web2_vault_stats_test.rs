//! `tests/vault/server-vault-routes.stats.test.ts`. The file-read counters are per thread and
//! each test has its own, so they start at zero as after the original's reset.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;
mod w10_web2_vault_support;

use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_web::dashboard::server_vault_routes::build_vault_retrieval_stats_snapshot;
use serde_json::{Value, json};
use w10_web2_vault_support::*;

/// 2026-04-14T00:00:00.000Z
const NOW: f64 = 1_776_124_800_000.0;

fn snapshot(hits: f64, misses: f64, stale: f64) -> Value {
    let value = build_vault_retrieval_stats_snapshot(hits, misses, stale, NOW);
    serde_json::from_str(&sb_js::json::stringify(&value).unwrap()).unwrap()
}

#[test]
fn returns_zeros_and_0_percent_hit_rate_when_no_reads_have_happened() {
    assert_eq!(
        snapshot(0.0, 0.0, 0.0),
        json!({
            "fileRead": {"hits": 0, "misses": 0, "stale": 0, "hitRatePct": 0},
            "timestamp": "2026-04-14T00:00:00.000Z",
        })
    );
}

#[test]
fn computes_hit_rate_pct_75_for_3_hits_and_1_miss() {
    assert_eq!(snapshot(3.0, 1.0, 0.0)["fileRead"]["hitRatePct"], 75);
}

#[test]
fn computes_hit_rate_pct_100_when_there_are_only_hits() {
    let snap = snapshot(5.0, 0.0, 2.0);
    assert_eq!(snap["fileRead"]["hitRatePct"], 100);
    assert_eq!(snap["fileRead"]["stale"], 2);
}

#[test]
fn computes_hit_rate_pct_0_when_there_are_only_misses() {
    assert_eq!(snapshot(0.0, 4.0, 0.0)["fileRead"]["hitRatePct"], 0);
}

#[test]
fn rounds_hit_rate_pct_to_2_decimal_places() {
    assert_eq!(snapshot(1.0, 2.0, 0.0)["fileRead"]["hitRatePct"], 33.33);
}

#[test]
fn produces_a_valid_iso_8601_timestamp() {
    let snap = snapshot(0.0, 0.0, 0.0);
    let timestamp = snap["timestamp"].as_str().unwrap();
    let shape: String = timestamp
        .chars()
        .map(|c| if c.is_ascii_digit() { '0' } else { c })
        .collect();
    assert_eq!(shape, "0000-00-00T00:00:00.000Z");
}

#[test]
fn matches_the_url_and_returns_200_with_snapshot_json() {
    sb_rt::run(async {
        let routes = Routes::new(with_registry(&VaultRegistry::new()));
        let answer = routes.get("/api/vaults/stats").await;
        assert!(answer.handled);
        assert_eq!(answer.status, 200);
        let body = answer.json();
        assert_eq!(
            body["fileRead"],
            json!({"hits": 0, "misses": 0, "stale": 0, "hitRatePct": 0})
        );
        assert!(body["timestamp"].is_string());
    })
    .unwrap();
}

#[test]
fn returns_503_when_vault_subsystem_is_disabled() {
    sb_rt::run(async {
        let answer = Routes::new(context()).get("/api/vaults/stats").await;
        assert!(answer.handled);
        assert_eq!(answer.status, 503);
    })
    .unwrap();
}
