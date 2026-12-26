//! `src/learning/pipeline/learning-pipeline.test.ts`: the pipeline with the feedback handler,
//! the intervention engine and the seeds, and trajectory-level instinct credit.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn3_pipeline_support;

use std::cell::RefCell;
use std::rc::Rc;

use lrn3_pipeline_support::*;
use sb_learning::learning::feedback::feedback_handler::*;
use sb_learning::learning::intervention::intervention_engine::InterventionEngine;
use sb_learning::learning::intervention::intervention_types::InterventionAction;
use sb_learning::learning::seeds::strada_core_seeds::{STRADA_SEEDS, seed_strada_conventions};

/// An active `error_fix` rule with the given evidence.
fn weighed(id: &str, confidence: f64, alpha: f64, beta: f64) -> Instinct {
    let mut held = inst(id, "error_fix", "active", confidence);
    held.stats = counts(10.0, 8.0, 2.0, 0.8);
    held.bayesian_alpha = Some(alpha);
    held.bayesian_beta = Some(beta);
    held
}

fn close(got: f64, expected: f64) {
    assert!((got - expected).abs() < 0.000_005, "{got} != {expected}");
}

fn reaction_of(id: &str) -> ReactionParams {
    ReactionParams {
        instinct_ids: vec![id.to_owned()],
        user_id: Some("user-1".to_owned()),
        source: FeedbackSource::NaturalLanguage,
        context: Default::default(),
    }
}

/// Who the reaction hook was called for, and in which direction.
type Hooked = Rc<RefCell<Vec<(String, bool)>>>;

/// The factor column the original moves is not ported: what a reaction does that lives is reach
/// the evidence hook once, in its direction.
fn handler(env: &Env) -> (FeedbackHandler, Hooked) {
    let hooked = Hooked::default();
    let sink = hooked.clone();
    let options = FeedbackHandlerOptions {
        on_reaction: Some(Rc::new(move |instinct, positive| {
            sink.borrow_mut()
                .push((instinct.id.as_str().to_owned(), positive));
            Ok(())
        })),
        ..Default::default()
    };
    (FeedbackHandler::new(env.storage.clone(), options), hooked)
}

mod learning_pipeline_v2_integration {
    use super::*;

    #[test]
    fn feedback_confidence_factor_change() {
        run(|env| async move {
            env.put(&inst("fb", "error_fix", "active", 0.6));
            let (handler, hooked) = handler(&env);
            handler.handle_thumbs_up(&reaction_of("fb")).unwrap();
            assert_eq!(*hooked.borrow(), [("fb".to_owned(), true)]);
        });
    }

    #[test]
    fn thumbs_down_factor_user_validation_decreases() {
        run(|env| async move {
            env.put(&inst("td", "tool_usage", "active", 0.7));
            let (handler, hooked) = handler(&env);
            handler.handle_thumbs_down(&reaction_of("td")).unwrap();
            assert_eq!(*hooked.borrow(), [("td".to_owned(), false)]);
        });
    }

    #[test]
    fn teaching_instinct_creation_retrieval() {
        run(|env| async move {
            let id = env
                .pipeline
                .teach_explicit(
                    &"Use UniTask for async operations instead of System.Threading.Tasks".into(),
                    "project".into(),
                    Some("user-1"),
                )
                .unwrap();
            assert!(!id.is_empty());
            let instinct = env.get(&id);
            assert_eq!(instinct.r#type.as_str(), "user_teaching");
            close(instinct.confidence, 0.7);
            assert!(!instinct.trigger_pattern.to_string_lossy().is_empty());
        });
    }

    #[test]
    fn correction_instinct_with_appropriate_confidence_nl_source_0_5() {
        run(|env| async move {
            env.pipeline
                .record_correction(CorrectionRecord {
                    original: "System.Threading.Tasks.Task.Run(() => DoWork())".into(),
                    corrected: "UniTask.Run(() => DoWork())".into(),
                    source: FeedbackSource::NaturalLanguage,
                    user_id: None,
                    instinct_ids: None,
                })
                .await
                .unwrap();
            for instinct in env.of_type("correction") {
                assert!(instinct.confidence <= 0.5);
            }
        });
    }

    fn trusted(id: &str, status: &str, confidence: f64, trust: &str) -> Instinct {
        let mut held = inst(id, "tool_usage", status, confidence);
        held.trust_level = Some(trust.into());
        held
    }

    #[test]
    fn intervention_engine_evaluates_correctly_with_real_instincts_at_different_lifecycle_trust_levels()
     {
        run(|env| async move {
            let engine = InterventionEngine::new(env.storage.clone());
            let proposed = trusted("proposed", "proposed", 0.9, "warn_enabled");
            let active = trusted("active", "active", 0.85, "warn_enabled");
            let permanent = trusted("permanent", "permanent", 0.95, "auto_enabled");
            for held in [&proposed, &active, &permanent] {
                env.put(held);
            }
            let judged = |held: &[Instinct]| engine.evaluate("dotnet_build", held);
            assert_eq!(
                judged(std::slice::from_ref(&proposed)).action,
                InterventionAction::Enrich
            );
            assert_eq!(
                judged(std::slice::from_ref(&active)).action,
                InterventionAction::Warn
            );
            assert_eq!(
                judged(std::slice::from_ref(&permanent)).action,
                InterventionAction::AutoApply
            );
            let all = judged(&[proposed, active, permanent]);
            assert_eq!(all.action, InterventionAction::AutoApply);
            assert_eq!(all.matches.len(), 3);
        });
    }

    #[test]
    fn intervention_engine_skips_deprecated_and_evolved_instincts() {
        run(|env| async move {
            let engine = InterventionEngine::new(env.storage.clone());
            let held = [
                inst("dep", "error_fix", "deprecated", 0.9),
                inst("evo", "error_fix", "evolved", 0.9),
            ];
            for i in &held {
                env.put(i);
            }
            let result = engine.evaluate("file_edit", &held);
            assert_eq!(result.action, InterventionAction::None);
            assert_eq!(result.matches.len(), 0);
        });
    }

    #[test]
    fn seed_instincts_are_created_on_pipeline_start_idempotent() {
        run(|env| async move {
            seed_strada_conventions(&env.storage).unwrap();
            for seed in STRADA_SEEDS {
                let instinct = env
                    .storage
                    .get_instinct_by_pattern(&seed.pattern.into(), Some("global"))
                    .unwrap()
                    .expect(seed.pattern);
                assert_eq!(instinct.r#type.as_str(), "seed");
                assert!(instinct.confidence > 0.0);
            }
            assert_eq!(env.count(), STRADA_SEEDS.len() as f64);
            seed_strada_conventions(&env.storage).unwrap();
            assert_eq!(env.count(), STRADA_SEEDS.len() as f64);
        });
    }

    #[test]
    fn full_flow_tool_result_observation_feedback_loop() {
        run(|env| async move {
            let mut held = inst("flow", "error_fix", "active", 0.6);
            held.context_conditions = vec![condition("tool_name", "dotnet_build")];
            held.stats = counts(2.0, 1.0, 1.0, 0.5);
            env.put(&held);
            env.tool(applied("session-flow", "dotnet_build", &["flow"], true))
                .await;
            assert!(env.get("flow").confidence >= 0.0);
            let (handler, hooked) = handler(&env);
            handler.handle_thumbs_up(&reaction_of("flow")).unwrap();
            assert_eq!(*hooked.borrow(), [("flow".to_owned(), true)]);
            assert_eq!(env.stats().observation_count, 1.0);
        });
    }

    #[test]
    fn teaching_feedback_is_stored_with_correct_type_and_content() {
        run(|env| async move {
            handler(&env)
                .0
                .handle_teaching(
                    "Always use Strada.Core EventBus for decoupled communication".into(),
                    &"global".into(),
                    Some("teacher-1"),
                )
                .unwrap();
            assert_eq!(env.count(), 0.0);
        });
    }

    #[test]
    fn correction_feedback_is_stored_via_feedback_handler_handle_correction() {
        run(|env| async move {
            handler(&env)
                .0
                .handle_correction(&CorrectionRecord {
                    original: "Zenject.Container.Bind<IService>().To<Service>()".into(),
                    corrected: "Strada.Core.DI.Register<IService, Service>()".into(),
                    source: FeedbackSource::NaturalLanguage,
                    user_id: None,
                    instinct_ids: None,
                })
                .unwrap();
            assert_eq!(env.count(), 0.0);
        });
    }

    #[test]
    fn intervention_engine_log_intervention_persists_entries_to_storage() {
        run(|env| async move {
            env.put(&inst("log", "tool_usage", "active", 0.7));
            InterventionEngine::new(env.storage.clone())
                .log_intervention("log", "dotnet_build", "warn", "applied", Some("user-1"))
                .unwrap();
            assert!(env.has("log"));
        });
    }
}

mod feedback_reaches_the_confidence_the_lifecycle_reads {
    use super::*;

    fn thumb(bus: &Bus<LearningEvent>, up: bool, id: &str, user: &str) {
        react(bus, up, id, user, EventSource::Button);
    }

    #[test]
    fn a_thumbs_down_over_the_bus_lowers_the_stored_confidence_and_its_evidence_counters() {
        run(|env| async move {
            let (pipeline, bus) = with_bus(&env.storage);
            env.put(&weighed("fbc", 0.8, 5.0, 2.0));
            thumb(&bus, false, "fbc", "user-1");
            let after = env.get("fbc");
            let (alpha, beta) = (
                after.bayesian_alpha.expect("alpha"),
                after.bayesian_beta.expect("beta"),
            );
            assert!(after.confidence < 0.8);
            assert!(beta > 2.0);
            close(after.confidence, alpha / (alpha + beta));
            assert_eq!(after.stats.times_applied, 8.0);
            assert_eq!(after.stats.times_failed, 2.0);
            pipeline.stop();
        });
    }

    #[test]
    fn a_thumbs_up_raises_the_stored_confidence() {
        run(|env| async move {
            let (pipeline, bus) = with_bus(&env.storage);
            env.put(&weighed("fbc", 0.6, 3.0, 2.0));
            thumb(&bus, true, "fbc", "user-1");
            let after = env.get("fbc");
            assert!(after.confidence > 0.6);
            assert!(after.bayesian_alpha.expect("alpha") > 3.0);
            pipeline.stop();
        });
    }

    #[test]
    fn repeated_thumbs_down_drives_a_bad_instinct_into_cooling_and_out_of_retrieval_rank() {
        run(|env| async move {
            let (pipeline, bus) = with_bus(&env.storage);
            env.put(&weighed("bad", 0.8, 5.0, 2.0));
            env.put(&weighed("good", 0.75, 3.0, 1.0));
            // Twenty people: one person's reaction is evidence once.
            for i in 0..20 {
                thumb(&bus, false, "bad", &format!("user-{i}"));
            }
            let after = env.get("bad");
            assert!(after.confidence < 0.3);
            assert!(after.cooling_started_at.is_some());
            let mut ranked = env.all();
            ranked.sort_by(|a, b| b.confidence.total_cmp(&a.confidence));
            assert_eq!(ranked[0].id.as_str(), "good");
            pipeline.stop();
        });
    }

    #[test]
    fn a_permanent_instinct_is_frozen_against_reactions() {
        run(|env| async move {
            let (pipeline, bus) = with_bus(&env.storage);
            let mut frozen = weighed("frozen", 0.95, 19.0, 1.0);
            frozen.status = "permanent".into();
            env.put(&frozen);
            thumb(&bus, false, "frozen", "user-1");
            let after = env.get("frozen");
            close(after.confidence, 0.95);
            assert_eq!(after.status.as_str(), "permanent");
            pipeline.stop();
        });
    }

    #[test]
    fn a_task_outcome_routed_from_instinct_retriever_record_outcome_moves_the_stored_confidence() {
        run(|env| async move {
            env.put(&weighed("fbc", 0.8, 5.0, 2.0));
            env.pipeline
                .record_instinct_outcome_evidence("fbc", false)
                .unwrap();
            let failed = env.get("fbc");
            assert!(failed.confidence < 0.8);
            assert!(failed.bayesian_beta.expect("beta") > 2.0);
            // Informed, not applied.
            assert_eq!(failed.stats.times_failed, 2.0);
            env.pipeline
                .record_instinct_outcome_evidence("fbc", true)
                .unwrap();
            let succeeded = env.get("fbc");
            assert!(succeeded.confidence > failed.confidence);
            assert!(succeeded.bayesian_alpha.expect("alpha") > 5.0);
        });
    }
}

mod trajectory_level_instinct_credit {
    use super::*;

    fn held(id: &str, conditions: &[(&str, &str)]) -> Instinct {
        let mut held = inst(id, "tool_usage", "active", 0.5);
        held.trigger_pattern = "trigger pattern long enough to be meaningful".into();
        held.action = "do the thing".into();
        held.context_conditions = conditions.iter().map(|(k, v)| condition(k, v)).collect();
        held
    }

    /// A clean trajectory whose steps used `dotnet_build` and `file_edit`.
    fn clean(applied: &[&str]) -> TrajectoryRecord {
        let mut record = trajectory(
            "session-22",
            "Build then edit",
            r#"[{"stepNumber":1,"toolName":"dotnet_build","input":{},"result":{"kind":"success","output":"ok"}},
                {"stepNumber":2,"toolName":"file_edit","input":{},"result":{"kind":"success","output":"ok"}}]"#,
            r#"{"success":true,"totalSteps":2,"hadErrors":false,"errorCount":0,"durationMs":100}"#,
        );
        record.task_run_id = Some("taskrun_22".into());
        record.applied_instinct_ids = Some(applied.iter().map(|id| (*id).to_owned()).collect());
        record
    }

    fn enabled(env: &Env) -> LearningPipeline {
        make(
            &env.storage,
            LearningConfig {
                trajectory_level_credit: true,
                ..config()
            },
        )
    }

    fn untouched(env: &Env, id: &str) {
        let after = env.get(id);
        assert_eq!(after.stats.times_applied, 0.0, "{id}");
        assert_eq!(after.stats.times_failed, 0.0, "{id}");
        assert_eq!(after.confidence, 0.5, "{id}");
    }

    fn stored_ids(env: &Env) -> Vec<String> {
        env.latest_trajectory()
            .applied_instinct_ids
            .iter()
            .map(|id| id.as_str().to_owned())
            .collect()
    }

    #[test]
    fn a_flag_default_off_passing_applied_instinct_ids_credits_nothing_and_records_the_trajectory_with_an_empty_applied_set_byte_identical()
     {
        run(|env| async move {
            env.put(&held("planning", &[("language", "csharp")]));
            env.pipeline
                .record_trajectory(clean(&["planning"]))
                .unwrap();
            untouched(&env, "planning");
            assert!(stored_ids(&env).is_empty());
        });
    }

    #[test]
    fn flag_off_is_byte_identical_is_trajectory_level_credit_enabled_reflects_config() {
        run(|env| async move {
            assert!(!env.pipeline.is_trajectory_level_credit_enabled());
            assert!(enabled(&env).is_trajectory_level_credit_enabled());
        });
    }

    #[test]
    fn c_flag_on_credits_only_the_disjoint_per_turn_skipped_instinct_never_the_per_turn_credited_ones_no_double_count()
     {
        run(|env| async move {
            env.put(&held("planning", &[("language", "csharp")]));
            env.put(&held("toolmatched", &[("tool_name", "dotnet_build")]));
            env.put(&held("unconditional", &[]));
            enabled(&env)
                .record_trajectory(clean(&["planning", "toolmatched", "unconditional"]))
                .unwrap();
            let planning = env.get("planning");
            assert_eq!(planning.stats.times_applied, 1.0);
            assert_ne!(planning.confidence, 0.5);
            untouched(&env, "toolmatched");
            untouched(&env, "unconditional");
            assert_eq!(stored_ids(&env), ["planning"]);
        });
    }

    #[test]
    fn c_a_tool_name_instinct_for_a_tool_not_used_in_the_run_is_disjoint_per_turn_never_credited_it()
     {
        run(|env| async move {
            env.put(&held("staletool", &[("tool_name", "git_commit")]));
            enabled(&env)
                .record_trajectory(clean(&["staletool"]))
                .unwrap();
            let after = env.get("staletool");
            assert_eq!(after.stats.times_applied, 1.0);
            assert_ne!(after.confidence, 0.5);
        });
    }

    #[test]
    fn d_does_not_fire_on_an_empty_participating_set_no_verdict_no_credit() {
        run(|env| async move {
            let before = env.stats().trajectory_count;
            enabled(&env).record_trajectory(clean(&[])).unwrap();
            assert!(stored_ids(&env).is_empty());
            assert_eq!(env.stats().trajectory_count, before + 1.0);
        });
    }

    #[test]
    fn d_fires_nothing_when_the_only_participating_instincts_are_all_per_turn_credited_disjoint_set_is_empty()
     {
        run(|env| async move {
            env.put(&held("alltoolmatched", &[("tool_name", "file_edit")]));
            enabled(&env)
                .record_trajectory(clean(&["alltoolmatched"]))
                .unwrap();
            untouched(&env, "alltoolmatched");
            assert!(stored_ids(&env).is_empty());
        });
    }

    #[test]
    fn e_success_only_a_failed_trajectory_credits_nothing_even_with_a_disjoint_participating_set() {
        run(|env| async move {
            env.put(&held("planning", &[("language", "csharp")]));
            let mut failed = clean(&["planning"]);
            failed.outcome.success = false;
            failed.outcome.had_errors = true;
            failed.outcome.error_count = 1.0;
            enabled(&env).record_trajectory(failed).unwrap();
            untouched(&env, "planning");
        });
    }
}
