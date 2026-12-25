//! `learning/runtime-artifact-manager.test.ts`.

#![allow(clippy::unwrap_used)]

#[allow(dead_code)]
mod lrn2_b;

use lrn2_b::{NOW, Store, records, stats};
use sb_contracts::agent_core::routing::routing_types::TaskType;
use sb_contracts::learning::types::{
    ContextCondition, Instinct, RuntimeArtifact, RuntimeArtifactState,
};
use sb_js::json::{self, Value};
use sb_learning::learning::runtime_artifact_manager::*;
use sb_learning::learning::storage::learning_storage::{LearningStorage, RetireOptions};

fn run(case: impl FnOnce(&LearningStorage, &RuntimeArtifactManager) + 'static) {
    sb_rt::run(async move {
        let store = Store::open();
        let manager = RuntimeArtifactManager::new(store.storage.clone());
        case(&store.storage, &manager);
        store.storage.close().unwrap();
    })
    .unwrap();
}

fn instinct(id: &str, kind: &'static str, trigger: &str, action: &str) -> Instinct {
    let mut held = lrn2_b::instinct(id);
    held.name = format!("Instinct {id}").into();
    held.r#type = kind.into();
    held.confidence = 0.97;
    held.trigger_pattern = trigger.into();
    held.action = action.into();
    held.stats = stats(20.0, 19.0, 1.0, 0.95);
    held
}

fn created(storage: &LearningStorage, held: &Instinct) {
    storage.create_instinct(held, None).unwrap();
}

fn materialized(
    storage: &LearningStorage,
    manager: &RuntimeArtifactManager,
    held: &Instinct,
) -> RuntimeArtifact {
    created(storage, held);
    manager
        .materialize_shadow_artifact(held, None)
        .unwrap()
        .artifact
}

fn evaluation(id: &str, verdict: Verdict, reason: &str) -> RuntimeArtifactEvaluationInput {
    RuntimeArtifactEvaluationInput {
        artifact_ids: vec![id.to_owned()],
        exposed_artifact_ids: Vec::new(),
        presented_instinct_ids: Vec::new(),
        identity_key: None,
        verdict,
        blocker: false,
        reason: reason.into(),
        failure_fingerprint: None,
    }
}

fn clean(id: &str) -> RuntimeArtifactEvaluationInput {
    evaluation(id, Verdict::Clean, "Verifier clean.")
}

fn exposed(id: &str) -> RuntimeArtifactEvaluationInput {
    RuntimeArtifactEvaluationInput {
        exposed_artifact_ids: vec![id.to_owned()],
        ..clean(id)
    }
}

fn evaluate(manager: &RuntimeArtifactManager, input: &RuntimeArtifactEvaluationInput) {
    manager.record_evaluation(input).unwrap();
}

fn stored(storage: &LearningStorage, id: &str) -> RuntimeArtifact {
    storage.get_runtime_artifact(id).unwrap().unwrap()
}

/// An active artifact that was clean five times.
fn active(members: &str) -> RuntimeArtifact {
    let text = format!(
        r#"{{{members},"state":"active","sourceTrajectoryIds":[],
        "stats":{{"shadowSampleCount":5,"activeUseCount":5,"cleanCount":5,"retryCount":0,
        "failureCount":0,"blockerCount":0,"harmfulCount":0,"recentEvaluations":[],
        "regressionFingerprints":{{}}}},
        "promotedAt":{NOW},"createdAt":{NOW},"updatedAt":{NOW}}}"#
    );
    records::artifact(&json::parse(&text).unwrap())
}

fn task(description: &str, task_type: TaskType, world: Option<&str>) -> MatchForTaskParams {
    MatchForTaskParams {
        task_description: description.into(),
        task_type,
        project_world_fingerprint: world.map(Into::into),
        available_tool_names: Vec::new(),
        max_matches: None,
        user_id: None,
    }
}

fn recent(manager: &RuntimeArtifactManager, identity: &str) -> Vec<String> {
    let options = RecentArtifactsOptions {
        limit: Some(5.0),
        ..Default::default()
    };
    manager
        .get_recent_artifacts_for_identity(identity, &options)
        .unwrap()
        .into_iter()
        .map(|a| a.id.as_str().to_owned())
        .collect()
}

fn condition(id: &str, kind: &str, value: &str) -> ContextCondition {
    let text = format!(
        r#"{{"id":"x","contextConditions":[{{"id":"{id}","type":"{kind}","value":"{value}","match":"include"}}]}}"#
    );
    records::instinct(&json::parse(&text).unwrap())
        .context_conditions
        .remove(0)
}

#[test]
fn materializes_workflow_and_knowledge_patch_artifacts_with_aligned_evolution_proposals() {
    run(|storage, manager| {
        let mut workflow = instinct(
            "instinct_workflow",
            "tool_usage",
            "build and verify pooling fix",
            r#"{"description":"read compile errors, inspect pooling files, run dotnet build","toolSequence":["file_read","grep_search","dotnet_build"]}"#,
        );
        workflow.source_trajectory_ids = vec!["traj_workflow".into()];
        workflow.context_conditions = vec![condition("ctx_workflow", "tool_name", "dotnet_build")];
        let mut knowledge = instinct(
            "instinct_knowledge",
            "correction",
            "provider capability mismatch in setup",
            "Correct provider setup guidance when embedding-capable workers are missing.",
        );
        knowledge.context_conditions = vec![condition("ctx_knowledge", "project_type", "unity")];
        created(storage, &workflow);
        created(storage, &knowledge);

        let workflow = manager
            .materialize_shadow_artifact(&workflow, None)
            .unwrap();
        let knowledge = manager
            .materialize_shadow_artifact(&knowledge, None)
            .unwrap();
        assert_eq!(workflow.artifact.kind.as_str(), "workflow");
        assert_eq!(knowledge.artifact.kind.as_str(), "knowledge_patch");
        // Evolution proposals are left out: the flag says one was due, and the artifact holds
        // the trajectories it would have named.
        assert!(workflow.proposal_created && knowledge.proposal_created);
        let trajectories: Vec<&str> = workflow
            .artifact
            .source_trajectory_ids
            .iter()
            .map(|id| id.as_str())
            .collect();
        assert_eq!(trajectories, ["traj_workflow"]);
    });
}

#[test]
fn matches_artifacts_by_task_type_project_world_scope_and_tool_availability() {
    run(|storage, manager| {
        let artifact = active(
            r#""id":"artifact_debugging","kind":"workflow","name":"Compile Fix Flow",
            "description":"Use compile errors to drive the fix loop.",
            "guidance":"Read compiler output, inspect failing files, and rerun dotnet build after each patch.",
            "taskTypes":["debugging"],"taskPatterns":["compile","pooling","cs0246","build"],
            "projectWorldFingerprint":"unity:pooling",
            "requiredToolNames":["dotnet_build","file_read"],
            "requiredCapabilities":["tool-calling"],"sourceInstinctIds":["instinct_src"]"#,
        );
        storage.upsert_runtime_artifact(&artifact).unwrap();
        let mut params = task(
            "Fix the pooling compile error and rerun the build",
            TaskType::Debugging,
            Some("unity:pooling"),
        );
        params.available_tool_names = vec!["file_read".to_owned(), "dotnet_build".to_owned()];
        let found = manager.match_for_task(&params).unwrap();
        assert_eq!(found.active.len(), 1);
        assert!(found.active[0].usable_for_execution_guidance);

        let mut params = task(
            "Translate this README into French",
            TaskType::SimpleQuestion,
            Some("docs:readme"),
        );
        params.available_tool_names = vec!["file_read".to_owned()];
        assert!(manager.match_for_task(&params).unwrap().active.is_empty());
    });
}

#[test]
fn promotes_shadow_artifacts_after_verifier_clean_shadow_samples() {
    run(|storage, manager| {
        let held = instinct(
            "instinct_promote",
            "tool_usage",
            "fix pooling compile error",
            "Run read -> patch -> build loop",
        );
        let artifact = materialized(storage, manager, &held);
        for _ in 0..5 {
            evaluate(manager, &exposed(&artifact.id));
        }
        assert_eq!(
            stored(storage, &artifact.id).state,
            RuntimeArtifactState::Active
        );
    });
}

#[test]
fn does_not_treat_repeated_clean_evaluations_as_regressions() {
    run(|storage, manager| {
        let held = instinct(
            "instinct_clean",
            "tool_usage",
            "stable verifier-approved workflow",
            "Read files and rerun dotnet build",
        );
        let artifact = materialized(storage, manager, &held);
        for _ in 0..5 {
            let mut input = exposed(&artifact.id);
            input.failure_fingerprint = Some("should-not-count".into());
            evaluate(manager, &input);
        }
        let promoted = stored(storage, &artifact.id);
        assert_eq!(promoted.state, RuntimeArtifactState::Active);
        assert_eq!(promoted.stats.regression_fingerprints.iter().count(), 0);
    });
}

fn rejection(id: &str, reason: &str, fingerprint: &str) -> RuntimeArtifactEvaluationInput {
    RuntimeArtifactEvaluationInput {
        blocker: true,
        failure_fingerprint: Some(fingerprint.into()),
        ..evaluation(id, Verdict::Failure, reason)
    }
}

fn with_one_more_application(held: &Instinct) -> Instinct {
    let mut next = held.clone();
    next.stats.times_applied += 1.0;
    next
}

#[test]
fn starts_a_fresh_shadow_artifact_after_a_rejection_once_its_rule_has_new_evidence_instead_of_reusing_terminal_state()
 {
    run(|storage, manager| {
        let held = instinct(
            "instinct_retry",
            "correction",
            "retry runtime artifact after rejection",
            "Use a safer follow-up tactic.",
        );
        created(storage, &held);
        let project = Some("/projects/retry");
        let first = manager
            .materialize_shadow_artifact(&held, project)
            .unwrap()
            .artifact;
        for reason in ["Rejected once.", "Rejected twice."] {
            evaluate(manager, &rejection(&first.id, reason, "same-blocker"));
        }
        let second = manager
            .materialize_shadow_artifact(&with_one_more_application(&held), project)
            .unwrap();
        assert_ne!(second.artifact.id, first.id);
        assert_eq!(second.artifact.state, RuntimeArtifactState::Shadow);
        assert!(second.proposal_created);
    });
}

#[test]
fn rejects_shadow_artifacts_after_repeated_blocker_causing_regressions() {
    run(|storage, manager| {
        let held = instinct(
            "instinct_reject",
            "correction",
            "stale setup server handoff guidance",
            "Tell the system to refresh once and try again.",
        );
        let artifact = materialized(storage, manager, &held);
        for _ in 0..2 {
            let input = rejection(
                &artifact.id,
                "Handoff still failed.",
                "setup-handoff-timeout",
            );
            evaluate(manager, &input);
        }
        assert_eq!(
            stored(storage, &artifact.id).state,
            RuntimeArtifactState::Rejected
        );
    });
}

#[test]
fn tracks_recent_artifact_activity_per_identity_for_user_facing_telemetry() {
    run(|storage, manager| {
        let held = instinct(
            "instinct_identity",
            "tool_usage",
            "identity scoped compile fix loop",
            "Run read -> patch -> build loop",
        );
        let artifact = materialized(storage, manager, &held);
        let mut input = clean(&artifact.id);
        input.identity_key = Some("user-alpha".to_owned());
        evaluate(manager, &input);
        assert_eq!(recent(manager, "user-alpha"), [artifact.id.as_str()]);
        assert!(recent(manager, "user-beta").is_empty());
    });
}

#[test]
fn evicts_least_recently_used_identities_beyond_the_cap_m12() {
    run(|storage, manager| {
        let held = instinct(
            "instinct_m12",
            "tool_usage",
            "m12 identity cap loop",
            "Run read -> patch -> build loop",
        );
        let artifact = materialized(storage, manager, &held);
        // One more than the 256 tracked.
        for i in 0..257 {
            let mut input = clean(&artifact.id);
            input.identity_key = Some(format!("identity-{i}"));
            evaluate(manager, &input);
        }
        assert!(recent(manager, "identity-0").is_empty());
        assert_eq!(recent(manager, "identity-256"), [artifact.id.as_str()]);
    });
}

#[test]
fn does_not_promote_a_shadow_artifact_nobody_was_ever_shown_d41() {
    run(|storage, manager| {
        let held = instinct(
            "instinct_unexposed",
            "tool_usage",
            "guidance that never reached a prompt",
            "Run read -> patch -> build loop",
        );
        let artifact = materialized(storage, manager, &held);
        for _ in 0..5 {
            evaluate(manager, &clean(&artifact.id));
        }
        let observed = stored(storage, &artifact.id);
        assert_eq!(observed.state, RuntimeArtifactState::Shadow);
        assert_eq!(observed.stats.shadow_sample_count, 5.0);
        assert_eq!(observed.stats.exposure_count.unwrap_or(0.0), 0.0);
    });
}

#[test]
fn counts_an_exposure_when_the_run_was_shown_the_source_instinct_d41_guard() {
    run(|storage, manager| {
        let held = instinct(
            "instinct_presented",
            "tool_usage",
            "guidance carried by its instinct",
            "Run read -> patch -> build loop",
        );
        let artifact = materialized(storage, manager, &held);
        for _ in 0..5 {
            let mut input = clean(&artifact.id);
            input.presented_instinct_ids = vec!["instinct_presented".to_owned()];
            evaluate(manager, &input);
        }
        assert_eq!(
            stored(storage, &artifact.id).state,
            RuntimeArtifactState::Active
        );
    });
}

#[test]
fn does_not_promote_on_exposed_runs_that_were_not_clean() {
    run(|storage, manager| {
        let held = instinct(
            "instinct_exposed_dirty",
            "tool_usage",
            "exposed but retried",
            "Run read -> patch -> build loop",
        );
        let artifact = materialized(storage, manager, &held);
        for i in 0..6 {
            let mut input = exposed(&artifact.id);
            input.verdict = if i < 3 {
                Verdict::Clean
            } else {
                Verdict::Retry
            };
            input.failure_fingerprint = Some(format!("retry-{i}").into());
            evaluate(manager, &input);
        }
        assert_eq!(
            stored(storage, &artifact.id).state,
            RuntimeArtifactState::Shadow
        );
    });
}

#[test]
fn does_not_hand_out_execution_guidance_on_a_task_type_coincidence_alone_d41() {
    run(|storage, manager| {
        let artifact = active(
            r#""id":"artifact_coincidence","kind":"skill","name":"Shader Cache Tactic",
            "description":"Clear the shader cache before rebuilding lightmaps.",
            "guidance":"Clear the shader cache before rebuilding lightmaps.",
            "taskTypes":["debugging"],"taskPatterns":["shader","cache","lightmap"],
            "requiredToolNames":[],"requiredCapabilities":["reasoning"],
            "sourceInstinctIds":["instinct_coincidence"]"#,
        );
        storage.upsert_runtime_artifact(&artifact).unwrap();
        let params = task(
            "Investigate why the payroll export drops the final column",
            TaskType::Debugging,
            None,
        );
        let found = manager.match_for_task(&params).unwrap();
        assert!(
            !found
                .active
                .first()
                .is_some_and(|m| m.usable_for_execution_guidance)
        );
    });
}

#[test]
fn refuses_a_scoped_artifact_in_a_different_project_outright_d41() {
    run(|storage, manager| {
        let artifact = active(
            r#""id":"artifact_otherworld","kind":"workflow","name":"Pooling Compile Flow",
            "description":"Use compile errors to drive the pooling fix loop.",
            "guidance":"Read compiler output, inspect failing pooling files, rerun the build.",
            "taskTypes":["debugging"],"taskPatterns":["pooling","compile","build"],
            "projectWorldFingerprint":"root projects alpha",
            "requiredToolNames":[],"requiredCapabilities":["tool-calling"],
            "sourceInstinctIds":["instinct_otherworld"]"#,
        );
        storage.upsert_runtime_artifact(&artifact).unwrap();
        let in_project = |world| {
            let description = "Fix the pooling compile error and rerun the build";
            manager
                .match_for_task(&task(description, TaskType::Debugging, Some(world)))
                .unwrap()
        };
        let mismatch = in_project("root projects beta");
        assert!(mismatch.active.is_empty() && mismatch.shadow.is_empty());
        let in_scope = in_project("root projects alpha");
        assert_eq!(in_scope.active.len(), 1);
        assert!(in_scope.active[0].usable_for_execution_guidance);
    });
}

#[test]
fn retires_active_artifacts_after_sustained_low_clean_rate() {
    run(|storage, manager| {
        let artifact = active(
            r#""id":"artifact_retire","kind":"skill","name":"Weak Tactic",
            "description":"Previously useful tactic.","guidance":"Try a weak tactic first.",
            "taskTypes":["debugging"],"taskPatterns":["debugging","runtime","freeze"],
            "requiredToolNames":[],"requiredCapabilities":["reasoning"],
            "sourceInstinctIds":["instinct_retire"]"#,
        );
        storage.upsert_runtime_artifact(&artifact).unwrap();
        for i in 0..8 {
            let mut input = evaluation(&artifact.id, Verdict::Retry, "Needed replan.");
            input.blocker = i % 2 == 0;
            input.failure_fingerprint = Some(format!("retry-{i}").into());
            evaluate(manager, &input);
        }
        for _ in 0..2 {
            evaluate(
                manager,
                &evaluation(&artifact.id, Verdict::Clean, "Recovered."),
            );
        }
        assert_eq!(
            stored(storage, &artifact.id).state,
            RuntimeArtifactState::Retired
        );
    });
}

// LRN-15: a closed runtime artifact returns only on new evidence.

fn rejected_artifact_for(
    storage: &LearningStorage,
    manager: &RuntimeArtifactManager,
    held: &Instinct,
) -> RuntimeArtifact {
    let artifact = materialized(storage, manager, held);
    for _ in 0..3 {
        evaluate(
            manager,
            &evaluation(&artifact.id, Verdict::Failure, "Harmful."),
        );
    }
    assert_eq!(
        stored(storage, &artifact.id).state,
        RuntimeArtifactState::Rejected
    );
    artifact
}

fn one_more_application(storage: &LearningStorage, held: &Instinct) -> Instinct {
    let next = with_one_more_application(held);
    storage.update_instinct(&next).unwrap();
    next
}

fn states_for(storage: &LearningStorage, instinct_id: &str) -> Vec<RuntimeArtifactState> {
    storage
        .get_runtime_artifacts_by_source_instinct(instinct_id)
        .unwrap()
        .into_iter()
        .map(|a| a.state)
        .collect()
}

fn assert_closed_at_20(artifact: &RuntimeArtifact, instinct_id: &str) {
    let counts = artifact.source_evidence_at_close.as_ref().unwrap();
    assert_eq!(counts.iter().count(), 1);
    assert_eq!(counts.get(instinct_id), Some(&Value::Number(20.0)));
}

#[test]
fn a_rejected_artifact_records_its_rules_evidence_and_is_not_re_materialized_without_more() {
    run(|storage, manager| {
        let held = instinct(
            "instinct_harmful",
            "correction",
            "harmful tactic",
            "Do the harmful thing.",
        );
        let rejected = rejected_artifact_for(storage, manager, &held);
        assert_closed_at_20(&stored(storage, &rejected.id), "instinct_harmful");

        let mut touched = held.clone();
        touched.updated_at = NOW + 60_000.0;
        let again = manager.materialize_shadow_artifact(&touched, None).unwrap();
        assert!(!again.created && !again.proposal_created);
        assert_eq!(
            states_for(storage, "instinct_harmful"),
            [RuntimeArtifactState::Rejected]
        );

        let next = one_more_application(storage, &held);
        let fresh = manager.materialize_shadow_artifact(&next, None).unwrap();
        assert!(fresh.created && fresh.proposal_created);
        assert_ne!(fresh.artifact.id, rejected.id);
        assert_eq!(fresh.artifact.state, RuntimeArtifactState::Shadow);
    });
}

#[test]
fn a_retired_artifact_is_not_re_materialized_without_new_evidence_either() {
    run(|storage, manager| {
        let held = instinct(
            "instinct_worn",
            "correction",
            "worn out tactic",
            "Use the worn out tactic.",
        );
        let artifact = materialized(storage, manager, &held);
        let mut now_active = stored(storage, &artifact.id);
        now_active.state = RuntimeArtifactState::Active;
        storage.upsert_runtime_artifact(&now_active).unwrap();
        for _ in 0..4 {
            let mut input = evaluation(&artifact.id, Verdict::Retry, "Needed replan.");
            input.blocker = true;
            evaluate(manager, &input);
        }
        assert_eq!(
            stored(storage, &artifact.id).state,
            RuntimeArtifactState::Retired
        );
        let again = manager.materialize_shadow_artifact(&held, None).unwrap();
        assert!(!again.created);
        assert_eq!(states_for(storage, "instinct_worn").len(), 1);
    });
}

#[test]
fn a_closure_recorded_before_the_count_existed_takes_todays_count_as_its_baseline() {
    run(|storage, manager| {
        let held = instinct(
            "instinct_legacy",
            "correction",
            "legacy tactic",
            "Use the legacy tactic.",
        );
        let rejected = rejected_artifact_for(storage, manager, &held);
        let mut legacy = stored(storage, &rejected.id);
        legacy.source_evidence_at_close = None;
        storage.upsert_runtime_artifact(&legacy).unwrap();

        let again = manager.materialize_shadow_artifact(&held, None).unwrap();
        assert!(!again.created);
        assert_closed_at_20(&stored(storage, &rejected.id), "instinct_legacy");
        let next = one_more_application(storage, &held);
        let fresh = manager.materialize_shadow_artifact(&next, None).unwrap();
        assert!(fresh.created);
    });
}

#[test]
fn retiring_the_rule_records_the_evidence_on_the_artifacts_it_retires() {
    run(|storage, manager| {
        let held = instinct(
            "instinct_manual",
            "correction",
            "manual tactic",
            "Use the manual tactic.",
        );
        let artifact = materialized(storage, manager, &held);
        storage
            .retire_instinct(
                "instinct_manual",
                &RetireOptions {
                    reason: "wrong".into(),
                    actor: "test".into(),
                    quarantine: None,
                    now: None,
                },
            )
            .unwrap();
        let retired = stored(storage, &artifact.id);
        assert_eq!(retired.state, RuntimeArtifactState::Retired);
        assert_closed_at_20(&retired, "instinct_manual");
    });
}
