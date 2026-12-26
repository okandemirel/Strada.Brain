//! `src/learning/promotion-reachable.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn3_hooks_support;

use lrn3_hooks_support::*;
use sb_contracts::config::subsystem_config_types::BayesianConfig;
use sb_contracts::core::event_bus::{
    FeedbackReactionEvent, FeedbackReactionType, FeedbackSource, LearningEvent, typed_event_bus,
};
use sb_contracts::learning::types::{
    DEFAULT_LEARNING_CONFIG, Instinct, InstinctStatus, RuntimeArtifactState,
};
use sb_learning::learning::pipeline::learning_pipeline::*;
use sb_learning::learning::scoring::confidence_scorer::ConfidenceScorer;
use sb_learning::learning::storage::learning_storage::{ArtifactFilter, LearningStorage};
use sb_rt::date_now;

fn rule(id: &str, applied: u32, failed: u32) -> Instinct {
    let total = applied + failed;
    let rate = if total == 0 {
        0.0
    } else {
        f64::from(applied) / f64::from(total)
    };
    instinct(&format!(
        r#""id":"{id}","name":"{id}","type":"tool_usage","confidence":0.5,
        "triggerPattern":"trigger for {id}","action":"read error -> inspect files -> dotnet build",
        "stats":{{"timesSuggested":{total},"timesApplied":{applied},"timesFailed":{failed},"successRate":{rate},"averageExecutionMs":0}}"#
    ))
}

fn shadows(storage: &LearningStorage) -> usize {
    storage
        .get_runtime_artifacts(&ArtifactFilter {
            states: Some(vec![RuntimeArtifactState::Shadow]),
            ..Default::default()
        })
        .unwrap()
        .len()
}

fn evolution(pipeline: &LearningPipeline) -> (f64, f64) {
    let run = pipeline.run_evolution().unwrap();
    (run.proposals, run.artifacts)
}

mod promotion_and_evolution_are_reachable {
    use super::*;

    #[test]
    fn a_rule_with_a_flawless_record_is_promoted_and_materialized_after_a_bounded_number_of_clean_runs()
     {
        with_world(|w| async move {
            let pipeline = pipeline(&w.storage);
            let scorer = ConfidenceScorer::default();
            store(&w.storage, &rule("rule_clean_record", 0, 0));

            let mut promoted_after = None;
            for run in 1..=60 {
                let current = get(&w.storage, "rule_clean_record");
                pipeline
                    .update_instinct_status(&scorer.update_confidence(&current, true, Some(0.9)))
                    .unwrap();
                if get(&w.storage, "rule_clean_record").status == InstinctStatus::Permanent {
                    promoted_after = Some(run);
                    break;
                }
            }

            assert_eq!(promoted_after, Some(25));
            assert_eq!(evolution(&pipeline), (1.0, 1.0));
            assert_eq!(shadows(&w.storage), 1);
        });
    }

    #[test]
    fn a_rule_with_a_failing_record_is_not_promoted() {
        with_world(|w| async move {
            let pipeline = pipeline(&w.storage);
            let scorer = ConfidenceScorer::default();
            store(&w.storage, &rule("rule_mixed_record", 0, 0));

            for run in 1..=60 {
                let current = get(&w.storage, "rule_mixed_record");
                let failed = run % 5 == 0;
                let score = if failed { 0.2 } else { 0.9 };
                pipeline
                    .update_instinct_status(&scorer.update_confidence(
                        &current,
                        !failed,
                        Some(score),
                    ))
                    .unwrap();
            }

            assert_eq!(
                get(&w.storage, "rule_mixed_record").status,
                InstinctStatus::Active
            );
            assert_eq!(evolution(&pipeline), (0.0, 0.0));
        });
    }

    #[test]
    fn a_barely_observed_rule_inflated_by_reactions_alone_is_not_materialized() {
        with_world(|w| async move {
            let bus = typed_event_bus::<LearningEvent>();
            let pipeline = pipeline_with(
                &w.storage,
                DEFAULT_LEARNING_CONFIG.clone(),
                Some(bus.clone()),
            );
            store(&w.storage, &rule("rule_reaction_inflated", 3, 0));

            for i in 0..60 {
                bus.emit(&LearningEvent::FeedbackReaction(FeedbackReactionEvent {
                    r#type: FeedbackReactionType::ThumbsUp,
                    instinct_ids: vec!["rule_reaction_inflated".into()],
                    user_id: Some(format!("user-{i}")),
                    source: FeedbackSource::Reaction,
                    channel: "discord".into(),
                    timestamp: date_now(),
                    run_id: None,
                    requester_user_id: None,
                    warned_rules: None,
                }));
            }

            let inflated = get(&w.storage, "rule_reaction_inflated");
            assert!(inflated.confidence > 0.95);
            assert_eq!(inflated.status, InstinctStatus::Active);
            assert_eq!(evolution(&pipeline), (0.0, 0.0));
            assert_eq!(shadows(&w.storage), 0);
        });
    }

    #[test]
    fn the_bar_honours_a_configured_threshold_that_is_reachable() {
        let scorer = ConfidenceScorer::default();
        let config = BayesianConfig {
            enabled: false,
            deprecated_threshold: 0.0,
            active_threshold: 0.0,
            evolution_threshold: 0.0,
            auto_evolve_threshold: 0.8,
            max_initial: 0.0,
            cooling_period_days: 0.0,
            cooling_min_observations: 0.0,
            cooling_max_failures: 0.0,
            promotion_min_observations: 25.0,
            verdict_clean_success: 0.9,
            verdict_retry_success: 0.0,
            verdict_failure: 0.0,
        };
        assert_eq!(reachable_auto_evolve_bar(&config, &scorer), 0.8);
        let unreachable = BayesianConfig {
            auto_evolve_threshold: 0.95,
            ..config
        };
        let bar = reachable_auto_evolve_bar(&unreachable, &scorer);
        assert!(bar < 0.95);
        assert!((bar - scorer.confidence_after_clean_runs(25.0, 0.9)).abs() < 1e-6);
    }
}
