//! `learning/runtime-artifact-ownership.test.ts`: a private rule reaches its owner and nobody
//! else, through the artifact too.

#![allow(clippy::unwrap_used)]

#[allow(dead_code)]
mod lrn2_b;

use lrn2_b::artifacts::*;
use lrn2_b::{NOW, records};
use sb_js::json;
use sb_learning::learning::storage::learning_storage::{ArtifactSweep, ScopeQuery};

fn alices(id: &str) -> sb_contracts::learning::types::Instinct {
    rule(id, Some("user"), Some("alice"))
}

fn has(ids: &[String], id: &str) -> bool {
    ids.iter().any(|held| held == id)
}

#[test]
fn proof_alices_promoted_private_rule_is_not_handed_to_bob_or_to_an_unidentified_caller() {
    run(|w| {
        let artifact = w.promote(&alices("instinct_alice_private"));
        // Instinct retrieval already excludes it: the control.
        let mut query = ScopeQuery::new(
            PROJECT.to_owned(),
            sb_contracts::learning::types::ScopeFilterMode::All,
        );
        query.user_id = Some("bob".to_owned());
        let bobs = w.store.storage.get_instincts_for_scope(&query).unwrap();
        assert!(
            !bobs
                .iter()
                .any(|i| i.id.as_str() == "instinct_alice_private")
        );
        assert!(!has(&w.guidance_ids(Some("bob")), &artifact.id));
        assert!(!has(&w.guidance_ids(None), &artifact.id));
    });
}

#[test]
fn guard_the_owner_still_gets_her_own_guidance_as_usable_execution_guidance() {
    run(|w| {
        let artifact = w.promote(&alices("instinct_alice_guard"));
        let mine = w.matches(Some("alice"));
        assert!(mine.active.iter().any(|m| m.artifact.id == artifact.id));
        assert!(mine.active[0].usable_for_execution_guidance);
    });
}

#[test]
fn guard_shared_project_learning_stays_reachable_for_everybody_identified_or_not() {
    run(|w| {
        let shared = rule("instinct_project_rule", Some("project"), None);
        let artifact = w.promote(&shared);
        w.reaches_everybody(&artifact.id);
    });
}

#[test]
fn a_legacy_artifact_row_whose_ownership_cannot_be_established_is_quarantined_not_broadcast() {
    run(|w| {
        let text = format!(
            r#"{{"id":"artifact_legacy","kind":"workflow","state":"active",
            "name":"Legacy Pooling Flow",
            "description":"Use compile errors to drive the pooling fix loop.",
            "guidance":"Read compiler output, inspect failing pooling files, rerun the build.",
            "taskTypes":["debugging"],"taskPatterns":["pooling","compile","build"],
            "projectWorldFingerprint":"{}",
            "requiredToolNames":[],"requiredCapabilities":["tool-calling"],
            "sourceInstinctIds":["instinct_long_gone"],"sourceTrajectoryIds":[],
            "stats":{{"shadowSampleCount":5,"exposureCount":5,"exposedCleanCount":5,
            "activeUseCount":5,"cleanCount":5,"retryCount":0,"failureCount":0,"blockerCount":0,
            "harmfulCount":0,"recentEvaluations":[],"regressionFingerprints":{{}}}},
            "promotedAt":{NOW},"createdAt":{NOW},"updatedAt":{NOW}}}"#,
            scope()
        );
        let legacy = records::artifact(&json::parse(&text).unwrap());
        w.store.storage.upsert_runtime_artifact(&legacy).unwrap();
        w.clear_ownership("artifact_legacy");

        let swept = w
            .store
            .storage
            .quarantine_unowned_runtime_artifacts()
            .unwrap();
        assert_eq!(swept.quarantined, 1.0);
        w.reaches_nobody("artifact_legacy");
        // Quarantined, not deleted.
        assert!(w.stored("artifact_legacy").is_some());
    });
}

#[test]
fn a_legacy_artifact_whose_single_private_source_is_still_on_disk_is_adopted_not_quarantined() {
    run(|w| {
        let artifact = w.promote(&alices("instinct_alice_recoverable"));
        w.clear_ownership(&artifact.id);
        let swept: ArtifactSweep = w
            .store
            .storage
            .quarantine_unowned_runtime_artifacts()
            .unwrap();
        assert_eq!(swept.owner_recovered, 1.0);
        assert_eq!(swept.quarantined, 0.0);
        assert!(has(&w.guidance_ids(Some("alice")), &artifact.id));
        assert!(!has(&w.guidance_ids(Some("bob")), &artifact.id));
    });
}

#[test]
fn ownership_survives_promotion_the_artifact_is_still_alices_after_it_goes_active() {
    run(|w| {
        let artifact = w.promote(&alices("instinct_alice_promotion"));
        assert_eq!(
            artifact.owner_scope.as_ref().map(|s| s.as_str()),
            Some("user")
        );
        assert_eq!(artifact.owner_user_id.as_deref(), Some("alice"));
    });
}

/// A clean run of the artifact recorded under `identity`.
fn used_by(w: &World, artifact_id: &str, instinct_id: &str, identity: &str) {
    let mut input = clean_run(artifact_id, instinct_id);
    input.identity_key = Some(identity.to_owned());
    w.manager.record_evaluation(&input).unwrap();
}

#[test]
fn the_per_identity_activity_list_does_not_show_one_persons_private_artifact_to_another() {
    run(|w| {
        let artifact = w.shadow(&alices("instinct_alice_activity"));
        for identity in ["chat-shared", "alice"] {
            used_by(w, &artifact.id, "instinct_alice_activity", identity);
        }
        assert!(!has(&w.activity("chat-shared"), &artifact.id));
        assert!(has(&w.activity("alice"), &artifact.id));
    });
}

#[test]
fn an_artifact_of_unknown_ownership_is_listed_for_nobody_and_shown_to_nobody() {
    run(|w| {
        let ownerless = rule("instinct_ownerless_private", Some("user"), None);
        let artifact = w.shadow(&ownerless);
        assert_eq!(
            artifact.owner_scope.as_ref().map(|s| s.as_str()),
            Some("unknown")
        );
        used_by(w, &artifact.id, "instinct_ownerless_private", "alice");
        assert!(!has(&w.activity("alice"), &artifact.id));
        w.reaches_nobody(&artifact.id);
    });
}

#[test]
fn guard_a_public_artifact_is_listed_for_a_chat_scoped_identity_key_too() {
    run(|w| {
        let shared = rule("instinct_public_activity", Some("project"), None);
        let artifact = w.shadow(&shared);
        used_by(w, &artifact.id, "instinct_public_activity", "chat-shared");
        assert!(has(&w.activity("chat-shared"), &artifact.id));
    });
}
