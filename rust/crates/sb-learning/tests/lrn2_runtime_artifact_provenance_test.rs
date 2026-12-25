//! `learning/runtime-artifact-provenance.test.ts`: an artifact nobody can be attributed to is
//! not public learning.

#![allow(clippy::unwrap_used)]

#[allow(dead_code)]
mod lrn2_b;

use lrn2_b::artifacts::*;
use sb_js::json::Value;
use sb_learning::learning::storage::learning_storage::{ArtifactFilter, ArtifactSweep};

fn sweep(w: &World) -> ArtifactSweep {
    w.store
        .storage
        .quarantine_unowned_runtime_artifacts()
        .unwrap()
}

/// What is stored, read past every typed accessor: `owner_scope` and `owner_user_id`.
fn ownership(w: &World, id: &str) -> (Option<String>, Option<String>) {
    let rows = w.store.probe(
        "SELECT owner_scope, owner_user_id FROM runtime_artifacts WHERE id = ?",
        vec![Value::from(id)],
    );
    let text = |key: &str| match rows[0].get(key) {
        Some(Value::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    };
    (text("owner_scope"), text("owner_user_id"))
}

/// A promoted artifact whose provenance is then made unusable.
fn legacy_artifact_with(w: &World, raw_sources: &str) -> String {
    let shared = rule("instinct_broken_sources", Some("project"), None);
    let artifact = w.promote(&shared);
    w.store.probe(
        "UPDATE runtime_artifacts SET source_instinct_ids = ?, owner_scope = 'unknown', owner_user_id = NULL WHERE id = ?",
        vec![Value::from(raw_sources), Value::from(artifact.id.as_str())],
    );
    artifact.id.as_str().to_owned()
}

fn quarantined(raw_sources: &'static str) {
    run(move |w| {
        let id = legacy_artifact_with(w, raw_sources);
        let swept = sweep(w);
        assert_eq!(
            swept,
            ArtifactSweep {
                owner_recovered: 0.0,
                made_public: 0.0,
                quarantined: 1.0
            }
        );
        assert_eq!(ownership(w, &id).0.as_deref(), Some("unknown"));
        w.reaches_nobody(&id);
    });
}

#[test]
fn proof_a_legacy_row_with_no_recorded_source_is_quarantined_not_published() {
    quarantined("[]");
}

#[test]
fn proof_a_legacy_row_whose_source_list_is_unreadable_json_is_quarantined_not_published() {
    quarantined("{oops");
}

#[test]
fn proof_a_legacy_row_whose_source_list_is_not_a_list_is_quarantined_not_published() {
    quarantined(r#""instinct_a""#);
}

#[test]
fn guard_shared_learning_is_still_published_a_legacy_row_with_a_live_project_source_reaches_everybody()
 {
    run(|w| {
        let shared = rule("instinct_shared_legacy", Some("project"), None);
        let artifact = w.promote(&shared);
        w.clear_ownership(&artifact.id);
        let swept = sweep(w);
        assert_eq!(swept.made_public, 1.0);
        assert_eq!(swept.quarantined, 0.0);
        assert_eq!(ownership(w, &artifact.id).0.as_deref(), Some("public"));
        w.reaches_everybody(&artifact.id);
    });
}

#[test]
fn guard_a_legacy_row_with_one_live_private_source_is_still_adopted_by_its_owner_not_quarantined() {
    run(|w| {
        let alices = rule("instinct_alice_legacy", Some("user"), Some("alice"));
        let artifact = w.promote(&alices);
        w.clear_ownership(&artifact.id);
        assert_eq!(
            sweep(w),
            ArtifactSweep {
                owner_recovered: 1.0,
                made_public: 0.0,
                quarantined: 0.0
            }
        );
        assert_eq!(
            ownership(w, &artifact.id),
            (Some("user".to_owned()), Some("alice".to_owned()))
        );
        let id = artifact.id.as_str().to_owned();
        assert!(w.guidance_ids(Some("alice")).contains(&id));
        assert!(!w.guidance_ids(Some("bob")).contains(&id));
    });
}

#[test]
fn a_quarantined_row_stays_auditable_a_corrupt_source_list_does_not_make_it_unreadable() {
    run(|w| {
        let id = legacy_artifact_with(w, "{oops");
        sweep(w);
        let all = w
            .store
            .storage
            .get_runtime_artifacts(&ArtifactFilter::default())
            .unwrap();
        assert!(all.iter().any(|a| a.id.as_str() == id));
        assert!(w.stored(&id).unwrap().source_instinct_ids.is_empty());
    });
}
