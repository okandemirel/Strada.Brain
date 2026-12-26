//! `src/learning/pipeline/learning-pipeline.test.ts`: per-run credit, the semantic wiring, what
//! counts as a repair, settlement by the run's verdict and the quarantine of permanent rules.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn3_pipeline_support;

use std::cell::RefCell;
use std::rc::Rc;

use lrn3_pipeline_support::*;
use sb_contracts::AppError;
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_contracts::rag::types::{EmbeddingBatch, EmbeddingUsage};
use sb_js::JsString;

const BUILD_FAILURE: &str = "error CS0246: The type or namespace name 'WeatherStationView' could not be found. Build FAILED.";

/// An instinct with no context condition: every seed, taught and corrected rule.
fn general(id: &str, confidence: f64) -> Instinct {
    let mut held = inst(id, "error_fix", "active", confidence);
    held.trigger_pattern = "Any tool".into();
    held.action = "Do the thing".into();
    held
}

fn shell(session: &str, command: &str, output: &str, success: bool) -> ToolResultEvent {
    event(
        session,
        "shell_exec",
        &format!(r#"{{"command":"{command}"}}"#),
        output,
        success,
    )
}

fn error_fixes(env: &Env) -> Vec<Instinct> {
    env.storage.flush().unwrap();
    env.of_type("error_fix")
}

fn text(value: &JsString) -> String {
    value.to_string_lossy()
}

mod per_run_instinct_credit {
    use super::*;

    #[test]
    fn credits_an_instinct_retrieved_once_for_a_run_once_not_once_per_tool_call() {
        run(|env| async move {
            env.put(&general("once", 0.5));
            for tool in [
                "file_read",
                "shell",
                "file_edit",
                "dotnet_build",
                "shell",
                "file_read",
            ] {
                env.tool(applied("run-1", tool, &["once"], true)).await;
            }
            env.end_run("run-1", Some(true));
            let after = env.get("once");
            assert_eq!(
                after.stats.times_suggested, 1.0,
                "one retrieval was counted once per tool call"
            );
            assert_eq!(after.stats.times_applied, 1.0);
        });
    }

    #[test]
    fn a_run_of_failing_unrelated_tool_calls_cannot_deprecate_the_instinct_by_volume() {
        run(|env| async move {
            env.put(&general("fail", 0.8));
            for _ in 0..40 {
                env.tool(applied("run-2", "shell", &["fail"], false)).await;
            }
            env.end_run("run-2", Some(false));
            let after = env.get("fail");
            assert_eq!(after.stats.times_failed, 1.0);
            assert_ne!(after.status.as_str(), "deprecated");
        });
    }

    #[test]
    fn credits_again_on_the_next_run_once_the_runs_ledger_is_cleared() {
        run(|env| async move {
            env.put(&general("next", 0.5));
            env.tool(applied("chat-A", "shell", &["next"], true)).await;
            env.tool(applied("chat-A", "shell", &["next"], true)).await;
            env.end_run("chat-A", Some(true));
            env.tool(applied("chat-A", "shell", &["next"], true)).await;
            env.end_run("chat-A", Some(true));
            assert_eq!(env.get("next").stats.times_applied, 2.0);
        });
    }

    #[test]
    fn a_tool_name_instinct_is_credited_on_its_own_tool_once_per_run() {
        run(|env| async move {
            let mut held = general("tool", 0.5);
            held.context_conditions = vec![condition("tool_name", "file_read")];
            env.put(&held);
            for tool in ["shell", "file_read", "file_read"] {
                env.tool(applied("run-3", tool, &["tool"], true)).await;
            }
            env.end_run("run-3", Some(true));
            assert_eq!(env.get("tool").stats.times_applied, 1.0);
        });
    }
}

struct Provider {
    asked: Rc<RefCell<Vec<Vec<JsString>>>>,
}

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Provider {
    fn name(&self) -> String {
        "fake".into()
    }

    fn dimensions(&self) -> f64 {
        3.0
    }

    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        let embeddings = texts.iter().map(|_| vec![1.0, 0.0, 0.0]).collect();
        self.asked.borrow_mut().push(texts);
        Ok(EmbeddingBatch {
            embeddings,
            usage: EmbeddingUsage {
                total_tokens: 1.0,
                prompt_tokens: None,
            },
            model: None,
            dimensions: None,
        })
    }
}

mod semantic_retrieval_wiring {
    use super::*;

    #[test]
    fn gives_its_matcher_the_same_provider_it_embeds_instincts_with_so_stored_vectors_are_read_back()
     {
        run(|env| async move {
            let asked = Rc::new(RefCell::new(Vec::new()));
            let pipeline = LearningPipeline::new(
                env.storage.clone(),
                DEFAULT_LEARNING_CONFIG.clone(),
                Some(Rc::new(Provider {
                    asked: asked.clone(),
                })),
                None,
                None,
            )
            .unwrap();
            let mut held = inst("scene", "error_fix", "active", 0.9);
            held.trigger_pattern = "NullReferenceException in SceneLoader".into();
            held.action = "guard the loader".into();
            env.put(&held);
            env.storage
                .update_instinct_embedding("scene", &[1.0, 0.0, 0.0])
                .unwrap();

            // A lexically unrelated query: only the vector path can find this instinct.
            let found = sb_rt::start({
                let found = pipeline.matcher().find_similar_instincts(
                    "crash when the level opens".into(),
                    Default::default(),
                );
                async move { Rc::new(found.await.unwrap()) }
            })
            .await;

            assert!(
                asked
                    .borrow()
                    .contains(&vec![JsString::from("crash when the level opens")])
            );
            assert!(found.iter().any(|m| {
                m.instinct
                    .as_ref()
                    .is_some_and(|i| i.id.as_str() == "scene")
            }));
            pipeline.stop();
        });
    }
}

mod an_auto_resolution_must_share_the_failures_target {
    use super::*;

    const WRITE_FAILURE: &str =
        "error: EACCES permission denied while writing 'Assets/WeatherStation.cs' — write failed.";

    #[test]
    fn an_unrelated_command_that_merely_succeeded_on_the_same_tool_is_not_a_repair() {
        run(|env| async move {
            env.tool(shell("chat-A", "dotnet build", BUILD_FAILURE, false))
                .await;
            env.tool(shell(
                "chat-A",
                "git push origin feature/unrelated",
                "Everything up-to-date",
                true,
            ))
            .await;
            assert_eq!(
                error_fixes(&env).len(),
                0,
                "an unrelated success was booked as the repair"
            );
            assert!(
                !env.all()
                    .iter()
                    .any(|i| text(&i.action).contains("git push"))
            );
        });
    }

    #[test]
    fn an_unrelated_read_of_a_different_file_is_not_a_repair() {
        run(|env| async move {
            env.tool(event(
                "chat-A",
                "file_read",
                r#"{"path":"Assets/WeatherStation.cs"}"#,
                "error: ENOENT no such file — read failed",
                false,
            ))
            .await;
            env.tool(event(
                "chat-A",
                "file_read",
                r#"{"path":"Assets/Player.cs"}"#,
                "public class Player {}",
                true,
            ))
            .await;
            assert_eq!(
                error_fixes(&env).len(),
                0,
                "reading another file was booked as the repair"
            );
        });
    }

    #[test]
    fn never_lets_a_file_body_become_the_action_text_of_an_instinct() {
        run(|env| async move {
            let input = r#"{"path":"Assets/WeatherStation.cs","content":"using UnityEngine;\n\npublic class WeatherStation : MonoBehaviour { void Start() { Debug.Log(\"secret body\"); } }"}"#;
            env.tool(event("chat-A", "file_write", input, WRITE_FAILURE, false))
                .await;
            env.tool(event(
                "chat-A",
                "file_write",
                input,
                "Wrote 118 bytes",
                true,
            ))
            .await;
            let created = error_fixes(&env);
            assert_eq!(
                created.len(),
                1,
                "a same-target retry is a repair and should still be learned"
            );
            let action = text(&created[0].action);
            assert!(!action.contains("secret body"));
            assert!(!action.contains("MonoBehaviour"));
            assert!(action.contains("Assets/WeatherStation.cs"));
        });
    }

    #[test]
    fn a_re_run_of_the_same_command_operation_is_a_repair_legitimate_behaviour_still_accepted() {
        run(|env| async move {
            env.tool(shell("chat-A", "dotnet build", BUILD_FAILURE, false))
                .await;
            env.tool(shell(
                "chat-A",
                "dotnet restore && dotnet build",
                "Build succeeded.",
                true,
            ))
            .await;
            let created = error_fixes(&env);
            assert_eq!(created.len(), 1);
            assert!(text(&created[0].action).contains("dotnet restore && dotnet build"));
            assert!(text(&created[0].trigger_pattern).contains("CS0246"));
        });
    }

    #[test]
    fn an_unrelated_success_does_not_consume_the_pending_error_so_the_real_repair_still_lands() {
        run(|env| async move {
            env.tool(shell("chat-A", "dotnet build", BUILD_FAILURE, false))
                .await;
            env.tool(shell("chat-A", "git status", "clean", true)).await;
            env.tool(shell("chat-A", "dotnet build", "Build succeeded.", true))
                .await;
            let created = error_fixes(&env);
            assert_eq!(
                created.len(),
                1,
                "the unrelated success evicted the pending error"
            );
            assert!(text(&created[0].trigger_pattern).contains("CS0246"));
        });
    }

    #[test]
    fn a_tool_call_whose_input_names_no_target_at_all_cannot_be_repaired_by_guesswork() {
        run(|env| async move {
            env.tool(event("chat-A", "mystery_tool", "{}", BUILD_FAILURE, false))
                .await;
            env.tool(event("chat-A", "mystery_tool", "{}", "done", true))
                .await;
            assert_eq!(
                error_fixes(&env).len(),
                0,
                "a targetless pair was booked as an error→fix"
            );
        });
    }
}

mod instinct_credit_is_settled_by_the_runs_terminal_verdict {
    use super::*;

    fn put(env: &Env, id: &str) {
        let mut held = general(id, 0.5);
        held.bayesian_alpha = Some(3.0);
        held.bayesian_beta = Some(3.0);
        env.put(&held);
    }

    async fn results(env: &Env, session: &str, id: &str, verdicts: &[bool]) {
        for success in verdicts {
            env.tool(applied(session, "shell", &[id], *success)).await;
        }
    }

    #[test]
    fn a_tool_result_alone_does_not_credit_the_instinct_the_run_has_to_end_first() {
        run(|env| async move {
            put(&env, "pending");
            results(&env, "run-pending", "pending", &[true]).await;
            let mid = env.get("pending");
            assert_eq!(
                mid.stats.times_suggested, 0.0,
                "credit was applied mid-run, before any outcome was known"
            );
            assert_eq!(mid.confidence, 0.5);
            env.end_run("run-pending", Some(true));
            let settled = env.get("pending");
            assert_eq!(settled.stats.times_applied, 1.0);
            assert!(settled.confidence > 0.5);
        });
    }

    #[test]
    fn a_run_that_started_green_and_ended_in_failure_credits_the_instinct_with_the_failure() {
        run(|env| async move {
            put(&env, "late");
            results(&env, "run-late-fail", "late", &[true, true]).await;
            env.end_run("run-late-fail", Some(false));
            let after = env.get("late");
            assert_eq!(after.stats.times_failed, 1.0);
            assert_eq!(after.stats.times_applied, 0.0);
            assert!(
                after.confidence < 0.5,
                "confidence rose on a run that failed"
            );
        });
    }

    #[test]
    fn a_run_that_really_succeeded_still_reinforces_the_instinct_legitimate_behaviour_still_accepted()
     {
        run(|env| async move {
            put(&env, "green");
            results(&env, "run-green", "green", &[true]).await;
            env.end_run("run-green", Some(true));
            let after = env.get("green");
            assert_eq!(after.stats.times_applied, 1.0);
            assert_eq!(after.stats.times_failed, 0.0);
            assert!(after.confidence > 0.5);
        });
    }

    #[test]
    fn settles_a_failing_first_run_that_ended_well_as_the_success_it_was() {
        run(|env| async move {
            put(&env, "recovered");
            results(&env, "run-recovered", "recovered", &[false, true]).await;
            env.end_run("run-recovered", Some(true));
            let after = env.get("recovered");
            assert_eq!(after.stats.times_applied, 1.0);
            assert_eq!(after.stats.times_failed, 0.0);
        });
    }

    #[test]
    fn with_no_terminal_verdict_a_failure_seen_anywhere_in_the_run_outweighs_a_green_first_call() {
        run(|env| async move {
            put(&env, "noverdict");
            results(&env, "run-noverdict", "noverdict", &[true, false]).await;
            env.end_run("run-noverdict", None);
            let after = env.get("noverdict");
            assert_eq!(after.stats.times_failed, 1.0);
            assert_eq!(after.stats.times_applied, 0.0);
        });
    }

    #[test]
    fn credits_at_most_once_per_run_however_many_tool_calls_carry_the_instinct() {
        run(|env| async move {
            put(&env, "many");
            results(&env, "run-many", "many", &[true; 12]).await;
            env.end_run("run-many", Some(true));
            let after = env.get("many");
            assert_eq!(after.stats.times_suggested, 1.0);
            assert_eq!(after.stats.times_applied, 1.0);
        });
    }
}

mod pending_error_resolutions_end_with_the_run {
    use super::*;

    #[test]
    fn the_runs_teardown_evicts_its_pending_failures() {
        run(|env| async move {
            env.tool(shell("chat-A", "dotnet build", BUILD_FAILURE, false))
                .await;
            assert_eq!(env.pipeline.pending_resolution_count(), 1);
            env.end_run("chat-A", None);
            assert_eq!(env.pipeline.pending_resolution_count(), 0);
        });
    }

    #[test]
    fn a_later_run_cannot_be_booked_as_the_repair_of_a_finished_runs_failure() {
        run(|env| async move {
            env.tool(shell("chat-A", "dotnet build", BUILD_FAILURE, false))
                .await;
            env.end_run("chat-A", None);
            env.tool(shell("chat-A", "dotnet build", "Build succeeded.", true))
                .await;
            assert_eq!(error_fixes(&env).len(), 0);
        });
    }

    #[test]
    fn another_sessions_pending_failure_survives_this_runs_teardown_legitimate_behaviour_kept() {
        run(|env| async move {
            env.tool(shell("chat-A", "dotnet build", BUILD_FAILURE, false))
                .await;
            env.tool(shell("chat-B", "dotnet build", BUILD_FAILURE, false))
                .await;
            env.end_run("chat-A", None);
            assert_eq!(env.pipeline.pending_resolution_count(), 1);
            env.tool(shell(
                "chat-B",
                "dotnet restore && dotnet build",
                "Build succeeded.",
                true,
            ))
            .await;
            assert_eq!(error_fixes(&env).len(), 1, "chat-B lost its own repair");
            assert_eq!(env.pipeline.pending_resolution_count(), 0);
        });
    }
}

mod a_permanent_instinct_can_be_quarantined {
    use super::*;

    const PROJECT: &str = "/projects/quarantine-fixture";

    #[derive(Clone)]
    struct Watched {
        env: Env,
        pipeline: LearningPipeline,
        bus: Bus<LearningEvent>,
        quarantined: Rc<RefCell<Vec<InstinctLifecycleEvent>>>,
    }

    fn watched<F: Future<Output = ()> + 'static>(test: impl FnOnce(Watched) -> F + 'static) {
        run(|env| async move {
            let bus = typed_event_bus::<LearningEvent>();
            let quarantined = heard(&bus, "instinct:quarantined");
            let pipeline =
                LearningPipeline::new(env.storage.clone(), config(), None, None, Some(bus.clone()))
                    .unwrap();
            pipeline.set_project_path(PROJECT);
            let held = pipeline.clone();
            test(Watched {
                env,
                pipeline,
                bus,
                quarantined,
            })
            .await;
            held.stop();
        });
    }

    impl Watched {
        fn permanent(&self, id: &str) {
            let mut held = inst(id, "user_teaching", "permanent", 0.97);
            held.trigger_pattern = "Any tool".into();
            held.action = "Always regenerate the module from the template".into();
            held.stats = counts(60.0, 58.0, 2.0, 0.96);
            held.bayesian_alpha = Some(40.0);
            held.bayesian_beta = Some(1.0);
            self.env
                .storage
                .create_instinct(&held, Some(PROJECT))
                .unwrap();
        }

        /// One run that applied the instinct and ended with the given verdict.
        async fn run(&self, id: &str, session: &str, success: bool) {
            self.pipeline
                .handle_tool_result(applied(session, "shell", &[id], success))
                .await
                .unwrap();
            self.pipeline
                .clear_run_instinct_credits(
                    session,
                    Some(TerminalVerdict {
                        success,
                        verdict_score: None,
                    }),
                    None,
                )
                .unwrap();
        }

        fn status(&self, id: &str) -> String {
            self.env.get(id).status.as_str().to_owned()
        }

        fn outcome(&self, id: &str, success: bool) {
            self.pipeline
                .record_instinct_outcome_evidence(id, success)
                .unwrap();
        }
    }

    #[test]
    fn three_consecutive_failed_runs_quarantine_it() {
        watched(|w| async move {
            w.permanent("quar");
            w.run("quar", "run-1", false).await;
            assert_eq!(
                w.status("quar"),
                "permanent",
                "quarantined on the first failure"
            );
            w.run("quar", "run-2", false).await;
            w.run("quar", "run-3", false).await;
            assert_eq!(w.status("quar"), "quarantined");
        });
    }

    #[test]
    fn says_so_a_lifecycle_event_a_lifecycle_log_entry_and_a_reportable_row() {
        watched(|w| async move {
            w.permanent("report");
            for session in ["r1", "r2", "r3"] {
                w.run("report", session, false).await;
            }
            {
                let events = w.quarantined.borrow();
                assert_eq!(events.len(), 1, "the quarantine was silent");
                assert_eq!(events[0].instinct.id.as_str(), "report");
                assert_eq!(events[0].from_status.as_str(), "permanent");
                assert_eq!(events[0].to_status.as_str(), "quarantined");
                assert!(text(&events[0].reason).contains('3'));
            }
            assert!(
                w.env
                    .logs("report")
                    .iter()
                    .any(|l| l.to_status.as_str() == "quarantined"),
                "no lifecycle log entry"
            );
            // The original's `getQuarantinedInstincts` is not ported: the row it reads.
            let rows = w
                .env
                .storage
                .get_instincts(&InstinctFilter {
                    status: Some("quarantined".into()),
                    ..filter()
                })
                .unwrap();
            assert!(rows.iter().any(|i| i.id.as_str() == "report"));
        });
    }

    #[test]
    fn is_no_longer_retrieved_or_applied_once_quarantined() {
        watched(|w| async move {
            w.permanent("gone");
            for session in ["r1", "r2", "r3"] {
                w.run("gone", session, false).await;
            }
            let retrievable = w
                .env
                .storage
                .get_instincts_for_scope(&ScopeQuery {
                    project_path: PROJECT.into(),
                    scope_filter: ScopeFilterMode::All,
                    max_age_days: None,
                    status: None,
                    min_confidence: None,
                    user_id: None,
                    event_bus: None,
                    with_embedding: None,
                })
                .unwrap();
            assert!(!retrievable.iter().any(|i| i.id.as_str() == "gone"));
        });
    }

    #[test]
    fn a_permanent_instinct_that_keeps_working_is_never_quarantined_and_stays_frozen() {
        watched(|w| async move {
            w.permanent("good");
            for session in ["g1", "g2", "g3", "g4", "g5"] {
                w.run("good", session, true).await;
            }
            let after = w.env.get("good");
            assert_eq!(after.status.as_str(), "permanent");
            assert!((after.confidence - 0.97).abs() < 0.000_005);
            assert_eq!(
                after.stats.times_applied, 58.0,
                "a frozen instinct's stats moved"
            );
            assert_eq!(w.quarantined.borrow().len(), 0);
        });
    }

    #[test]
    fn a_successful_run_resets_the_consecutive_count_only_consecutive_evidence_quarantines() {
        watched(|w| async move {
            w.permanent("reset");
            for (session, success) in [
                ("r1", false),
                ("r2", false),
                ("r3", true),
                ("r4", false),
                ("r5", false),
            ] {
                w.run("reset", session, success).await;
            }
            assert_eq!(
                w.status("reset"),
                "permanent",
                "two failures after a recovery quarantined it"
            );
            w.run("reset", "r6", false).await;
            assert_eq!(w.status("reset"), "quarantined");
        });
    }

    #[test]
    fn repeated_thumbs_down_quarantines_a_permanent_instinct_too() {
        watched(|w| async move {
            w.permanent("thumbs");
            // Three people: one person's reaction is evidence once.
            for user in ["u0", "u1", "u2"] {
                react(&w.bus, false, "thumbs", user, EventSource::Reaction);
            }
            assert_eq!(w.status("thumbs"), "quarantined");
        });
    }

    #[test]
    fn the_outcome_of_a_task_a_permanent_instinct_informed_still_counts_against_it() {
        watched(|w| async move {
            w.permanent("outcome");
            w.outcome("outcome", false);
            w.outcome("outcome", false);
            assert_eq!(w.status("outcome"), "permanent");
            w.outcome("outcome", false);
            assert_eq!(w.status("outcome"), "quarantined");
        });
    }

    #[test]
    fn the_retriever_hands_a_permanent_instincts_failed_outcome_to_the_pipeline() {
        let retriever = include_str!("../src/agents/instinct_retriever.rs");
        let body = retriever
            .split_once("pub fn record_outcome(")
            .and_then(|(_, rest)| rest.split_once("fn render("))
            .expect("record_outcome, then the next function")
            .0;
        assert!(
            !body.to_ascii_lowercase().contains("permanent"),
            "record_outcome drops a permanent instinct's outcome before the pipeline can count it"
        );
    }
}
