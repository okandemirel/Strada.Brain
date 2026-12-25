//! `tests/unit/live-verify-weights.test.ts`: the one case that drives the runner. The others test
//! `scripts/ci/live-verify-weights.mjs` itself, which is not part of this unit.

#![allow(clippy::unwrap_used)]

mod local_common;

use local_common::{World, exists, put, text, weight_files};
use sb_js::json;
use sb_unity::assets_local::local_model_runner::{
    AdoptionOutcome, adopt_downloaded_weights, hf_weights_dir, model_weights_present,
};
use sb_unity::assets_local::model_catalog::LOCAL_MODEL_CATALOG;

#[test]
fn re_pins_the_cached_commit_from_disk() {
    let world = World::new();
    local_common::environment(world.root(), &world.home.0, &[("HF_HUB_OFFLINE", "1")]);
    // The catalog model that costs least to fetch: disk size first, then RAM, then order.
    let spec = LOCAL_MODEL_CATALOG
        .iter()
        .min_by(|a, b| {
            a.disk_gb
                .total_cmp(&b.disk_gb)
                .then(a.min_ram_gb.total_cmp(&b.min_ram_gb))
        })
        .unwrap();
    let sha = "0123456789abcdef0123456789abcdef01234567";
    let repo = hf_weights_dir(&spec.weights_ref);
    for name in weight_files(spec) {
        put(&format!("{repo}/snapshots/{sha}/{name}"), b"weights\n");
    }
    put(&format!("{repo}/refs/main"), sha.as_bytes());
    assert!(!exists(&world.lock_path()));

    let outcome = adopt_downloaded_weights(&LOCAL_MODEL_CATALOG)
        .into_iter()
        .find(|a| a.model_id == spec.id)
        .unwrap();
    assert_eq!(outcome.outcome, AdoptionOutcome::Adopted);
    assert_eq!(outcome.revision.as_deref(), Some(sha));
    assert!(model_weights_present(spec));

    let lock = json::parse(&text(&world.lock_path())).unwrap();
    assert!(matches!(lock.get("version"), Some(json::Value::Number(n)) if *n == 1.0));
    let pin = lock.get("models").and_then(|m| m.get(&spec.id)).unwrap();
    let field = |name: &str| {
        pin.get(name)
            .and_then(|v| v.as_str())
            .map(|s| s.to_string_lossy())
    };
    assert_eq!(field("revision").as_deref(), Some(sha));
    assert_eq!(field("origin").as_deref(), Some("disk"));
    assert_eq!(
        field("weightsRef").as_deref(),
        Some(spec.weights_ref.as_str())
    );
}
