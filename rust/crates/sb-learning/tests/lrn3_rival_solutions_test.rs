//! `src/learning/rival-solutions.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn3_hooks_support;

use lrn3_hooks_support::*;
use sb_contracts::learning::types::{Instinct, InstinctStatus, InstinctType, ScopeType};
use sb_learning::learning::pipeline::learning_pipeline::*;
use sb_learning::learning::storage::learning_storage::LearningStorage;

const PROJECT: &str = "/projects/widget-shop";
const TRIGGER: &str = "NullReferenceException in BoardController.Resolve";
const ACTION_A: &str = "add a null guard around the resolved board reference";
const ACTION_B: &str = "construct the board eagerly in Awake so it is never null";

fn rival(action: &str, confidence: f64, scope_type: Option<&str>, user: Option<&str>) -> Instinct {
    let mut made = instinct(&format!(
        r#""name":"rival","confidence":{confidence},"triggerPattern":"{TRIGGER}","action":"{action}",
        "stats":{{"timesSuggested":3,"timesApplied":3,"timesFailed":0,"successRate":1,"averageExecutionMs":10}}"#
    ));
    made.scope_type = scope_type.map(Into::into);
    made.user_id = user.map(str::to_owned);
    made
}

fn setup(storage: &LearningStorage) -> LearningPipeline {
    let pipeline = pipeline_with(storage, test_config(), None);
    pipeline.set_project_path(PROJECT);
    pipeline
}

async fn create(
    pipeline: &LearningPipeline,
    action: &str,
    owner: Option<&str>,
) -> Option<Instinct> {
    let mut wanted = ConsiderInstinct::new(InstinctType::ErrorFix, TRIGGER, action);
    wanted.confidence = Some(0.6);
    if let Some(owner) = owner {
        wanted.scope_type = Some(ScopeType::User);
        wanted.user_id = Some(owner.to_owned());
    }
    pipeline.consider_instinct_creation(wanted).await.unwrap()
}

fn seed(storage: &LearningStorage, instincts: &[&Instinct]) {
    for made in instincts {
        storage.create_instinct(made, None).unwrap();
        let scope = made.scope_type.as_ref().map_or("project", |s| s.as_str());
        storage
            .add_instinct_scope_v2(&made.id, PROJECT, Some(scope), made.user_id.as_deref())
            .unwrap();
    }
}

async fn found(storage: &LearningStorage, user: Option<&str>) -> Vec<String> {
    retrieved(storage, scope(PROJECT, None, 1.0), TRIGGER, user).await
}

mod rival_solutions_to_one_trigger {
    use super::*;

    #[test]
    fn a_second_solution_to_a_trigger_that_already_has_one_is_created() {
        with_world(|w| async move {
            let pipeline = setup(&w.storage);
            let first = create(&pipeline, ACTION_A, None).await.unwrap();
            let second = create(&pipeline, ACTION_B, None).await.unwrap();
            assert_ne!(second.id, first.id);
            assert_eq!(
                get(&w.storage, &first.id).action.to_string_lossy(),
                ACTION_A
            );
            assert_eq!(
                get(&w.storage, &second.id).action.to_string_lossy(),
                ACTION_B
            );
            pipeline.stop();
        });
    }

    #[test]
    fn guard_the_same_solution_to_the_same_trigger_is_still_refused() {
        with_world(|w| async move {
            let pipeline = setup(&w.storage);
            assert!(create(&pipeline, ACTION_A, None).await.is_some());
            assert!(create(&pipeline, ACTION_A, None).await.is_none());
            pipeline.stop();
        });
    }

    #[test]
    fn another_owners_private_instinct_does_not_block_creation() {
        with_world(|w| async move {
            let pipeline = setup(&w.storage);
            let alices = create(&pipeline, ACTION_A, Some("alice")).await.unwrap();
            let bobs = create(&pipeline, ACTION_A, Some("bob")).await.unwrap();
            assert_ne!(bobs.id, alices.id);
            pipeline.stop();
        });
    }

    #[test]
    fn guard_the_same_owners_duplicate_private_instinct_is_still_refused() {
        with_world(|w| async move {
            let pipeline = setup(&w.storage);
            assert!(create(&pipeline, ACTION_A, Some("alice")).await.is_some());
            assert!(create(&pipeline, ACTION_A, Some("alice")).await.is_none());
            pipeline.stop();
        });
    }

    #[test]
    fn a_quarantined_instinct_does_not_block_its_replacement() {
        with_world(|w| async move {
            let pipeline = setup(&w.storage);
            let wrong = create(&pipeline, ACTION_A, None).await.unwrap();
            let mut held = get(&w.storage, &wrong.id);
            held.status = InstinctStatus::Quarantined;
            w.storage.update_instinct(&held).unwrap();

            let replacement = create(&pipeline, ACTION_A, None).await.unwrap();
            assert_ne!(replacement.id, wrong.id);
            pipeline.stop();
        });
    }

    #[test]
    fn both_rival_solutions_surface_from_retrieval() {
        with_world(|w| async move {
            let a = rival(ACTION_A, 0.9, None, None);
            let b = rival(ACTION_B, 0.7, None, None);
            seed(&w.storage, &[&a, &b]);

            let ids = found(&w.storage, None).await;
            assert!(ids.contains(&a.id), "{ids:?}");
            assert!(ids.contains(&b.id), "{ids:?}");

            let insights = retriever(&w.storage, scope(PROJECT, None, 1.0))
                .get_insights_for_task(TRIGGER.into(), Some(5.0), None)
                .await
                .unwrap()
                .insights;
            let says = |part: &str| insights.iter().any(|s| s.to_string_lossy().contains(part));
            assert!(says("null guard"));
            assert!(says("eagerly in Awake"));
        });
    }

    #[test]
    fn guard_a_true_duplicate_is_still_collapsed_to_one() {
        with_world(|w| async move {
            let shared = rival(ACTION_A, 0.9, Some("global"), None);
            let narrow = rival(ACTION_A, 0.7, Some("project"), None);
            seed(&w.storage, &[&shared, &narrow]);

            let ids = found(&w.storage, None).await;
            assert_eq!(ids.len(), 1);
            assert!(ids[0] == shared.id || ids[0] == narrow.id);
        });
    }

    #[test]
    fn two_owners_identically_triggered_rules_are_not_collapsed_into_one() {
        with_world(|w| async move {
            let alices = rival(ACTION_A, 0.9, Some("user"), Some("alice"));
            let bobs = rival(ACTION_A, 0.7, Some("user"), Some("bob"));
            seed(&w.storage, &[&alices, &bobs]);

            assert_eq!(
                found(&w.storage, Some("alice")).await,
                std::slice::from_ref(&alices.id)
            );
            assert_eq!(
                found(&w.storage, Some("bob")).await,
                std::slice::from_ref(&bobs.id)
            );
            assert_eq!(get(&w.storage, &alices.id).status, InstinctStatus::Active);
            assert_eq!(get(&w.storage, &bobs.id).status, InstinctStatus::Active);
        });
    }

    #[test]
    fn created_rivals_both_come_back_out_of_retrieval() {
        with_world(|w| async move {
            let pipeline = setup(&w.storage);
            let first = create(&pipeline, ACTION_A, None).await.unwrap();
            let second = create(&pipeline, ACTION_B, None).await.unwrap();

            let ids = found(&w.storage, None).await;
            assert!(ids.contains(&first.id), "{ids:?}");
            assert!(ids.contains(&second.id), "{ids:?}");
            pipeline.stop();
        });
    }
}
