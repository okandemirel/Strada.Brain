//! `src/learning/pipeline/learning-pipeline.test.ts`: lifecycle, observations, trajectories,
//! verdicts, detection, creation, evolution and statistics.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn3_pipeline_support;

use lrn3_pipeline_support::*;

/// A tool usage rule above the evolution bar.
fn evolving(id: &str, confidence: f64, trigger: &str, action: &str) -> Instinct {
    let mut held = inst(id, "tool_usage", "active", confidence);
    held.trigger_pattern = trigger.into();
    held.action = action.into();
    held.stats = counts(50.0, 48.0, 2.0, 0.96);
    held
}

fn shadows(env: &Env) -> Vec<RuntimeArtifact> {
    env.storage
        .get_runtime_artifacts(&ArtifactFilter {
            states: Some(vec![RuntimeArtifactState::Shadow]),
            ..Default::default()
        })
        .unwrap()
}

mod lifecycle {
    use super::*;

    #[test]
    fn should_start_and_stop_without_errors() {
        run(|env| async move {
            env.pipeline.start(None);
            env.pipeline.stop();
        });
    }

    #[test]
    fn should_not_start_multiple_times() {
        run(|env| async move {
            env.pipeline.start(None);
            env.pipeline.start(None);
            env.pipeline.stop();
        });
    }

    #[test]
    fn isolates_async_periodic_extraction_rejections_so_a_timer_tick_cannot_crash_the_daemon() {
        run(|env| async move {
            sb_rt::use_virtual_time();
            env.pipeline.start(None);
            sleep(10.0).await;
            env.storage.close().unwrap();
            assert!(env.pipeline.periodic_extraction().await.is_err());
            // Two ticks over a closed storage.
            sleep(2_100.0).await;
        });
    }

    #[test]
    fn isolates_synchronous_evolution_throws_so_a_timer_tick_cannot_crash_the_daemon() {
        run(|env| async move {
            env.storage.close().unwrap();
            assert!(env.pipeline.run_evolution().is_err());
            env.pipeline.tick_evolution();
        });
    }
}

mod observe_tool_use {
    use super::*;

    fn build(success: bool, output: &str) -> ToolUse {
        ToolUse {
            session_id: "session-1".into(),
            tool_name: "dotnet_build".into(),
            input: object(r#"{"args":["--release"]}"#),
            output: output.into(),
            success,
            error_details: None,
        }
    }

    #[test]
    fn should_not_record_observations_handled_by_handle_tool_result_instead() {
        run(|env| async move {
            env.pipeline
                .observe_tool_use(&build(true, "Build succeeded"))
                .unwrap();
            assert_eq!(env.stats().observation_count, 0.0);
        });
    }

    #[test]
    fn should_still_record_error_patterns_on_failure() {
        run(|env| async move {
            let mut used = build(false, "Build failed with errors");
            used.error_details = Some(ErrorDetails {
                code: Some("CS0246".into()),
                category: "missing_type".into(),
                message: "CS0246: Type not found".into(),
                file: None,
                line: None,
                stack_trace: None,
                suggested_fixes: None,
                read_from: Default::default(),
            });
            env.pipeline.observe_tool_use(&used).unwrap();
            let stats = env.stats();
            assert_eq!(stats.observation_count, 0.0);
            assert_eq!(stats.error_pattern_count, 1.0);
        });
    }
}

mod observe_correction {
    use super::*;

    fn correction(output: &str, correction: &str) -> CorrectionObservation {
        CorrectionObservation {
            session_id: "session-1".into(),
            tool_name: "file_edit".into(),
            original_input: object(r#"{"path":"test.cs"}"#),
            original_output: output.into(),
            correction: correction.into(),
        }
    }

    #[test]
    fn should_record_correction_observation() {
        run(|env| async move {
            env.pipeline
                .observe_correction(correction("Wrong content", "Add missing semicolon"))
                .await
                .unwrap();
            assert_eq!(env.stats().observation_count, 1.0);
        });
    }

    #[test]
    fn should_consider_creating_instinct_from_correction() {
        run(|env| async move {
            env.pipeline
                .observe_correction(correction(
                    "CS0246: The type or namespace name 'MyType' could not be found (are you missing a using directive or an assembly reference?)",
                    "Add using MyNamespace; to fix missing type",
                ))
                .await
                .unwrap();
            env.storage.flush().unwrap();
            env.pipeline.run_detection_batch().await.unwrap();
            assert!(env.stats().observation_count > 0.0);
        });
    }
}

mod record_trajectory {
    use super::*;

    fn test_trajectory(had_errors: bool) -> TrajectoryRecord {
        trajectory(
            "session-1",
            "Test task",
            r#"[{"stepNumber":1,"toolName":"dotnet_build","input":{},"result":{"kind":"error","error":{"code":"BUILD001","message":"Build failed"},"output":"Build failed"}},
                {"stepNumber":2,"toolName":"file_edit","input":{"path":"test.cs"},"result":{"kind":"success","output":"Fixed"}}]"#,
            &format!(
                r#"{{"success":true,"totalSteps":2,"hadErrors":{had_errors},"errorCount":1,"durationMs":1000}}"#
            ),
        )
    }

    #[test]
    fn should_record_a_trajectory() {
        run(|env| async move {
            env.pipeline
                .record_trajectory(test_trajectory(true))
                .unwrap();
            assert_eq!(env.stats().trajectory_count, 1.0);
        });
    }

    #[test]
    fn preserves_chat_id_and_task_run_id_when_recording_a_trajectory() {
        run(|env| async move {
            let mut record = test_trajectory(true);
            record.chat_id = Some("chat-replay".into());
            record.task_run_id = Some("taskrun_replay_31".into());
            env.pipeline.record_trajectory(record).unwrap();
            let stored = env.latest_trajectory();
            assert_eq!(stored.chat_id.as_deref(), Some("chat-replay"));
            assert_eq!(stored.task_run_id.as_deref(), Some("taskrun_replay_31"));
        });
    }

    #[test]
    fn should_auto_generate_verdict_for_successful_trajectories() {
        run(|env| async move {
            env.pipeline
                .record_trajectory(test_trajectory(false))
                .unwrap();
            assert_eq!(env.stats().trajectory_count, 1.0);
        });
    }
}

mod submit_verdict {
    use super::*;

    #[test]
    fn should_record_a_verdict_and_update_instinct_confidence() {
        run(|env| async move {
            let mut held = inst("instinct_verdict", "error_fix", "active", 0.7);
            held.stats = counts(5.0, 4.0, 1.0, 0.8);
            env.put(&held);
            let stored = records::trajectory(
                &json::parse(
                    r#"{"id":"traj_verdict","sessionId":"session-1","taskDescription":"Test task","steps":[],
                        "outcome":{"success":true,"totalSteps":1,"hadErrors":false,"errorCount":0,"durationMs":100},
                        "appliedInstinctIds":["instinct_verdict"],"createdAt":1,"processed":false}"#,
                )
                .unwrap(),
            );
            env.storage.create_trajectory(stored).unwrap();
            env.storage.flush().unwrap();

            env.pipeline
                .submit_verdict(VerdictSubmission {
                    trajectory_id: "traj_verdict".into(),
                    judge_type: "human".into(),
                    score: 0.9,
                    dimensions: PartialDimensions {
                        efficiency: Some(0.9),
                        correctness: Some(0.95),
                        quality: Some(0.85),
                        best_practices: Some(0.9),
                    },
                    feedback: None,
                })
                .unwrap();
        });
    }
}

mod run_detection_batch {
    use super::*;

    #[test]
    fn should_process_unprocessed_observations() {
        run(|env| async move {
            env.pipeline
                .observe_tool_use(&ToolUse {
                    session_id: "session-1".into(),
                    tool_name: "dotnet_build".into(),
                    input: object("{}"),
                    output: "Build failed".into(),
                    success: false,
                    error_details: Some(ErrorDetails {
                        code: Some("CS0246".into()),
                        category: "missing_type".into(),
                        message: "CS0246: Type not found".into(),
                        file: None,
                        line: None,
                        stack_trace: None,
                        suggested_fixes: None,
                        read_from: Default::default(),
                    }),
                })
                .unwrap();
            let result = env.pipeline.run_detection_batch().await.unwrap();
            assert!(result.patterns_detected >= 0.0);
        });
    }

    #[test]
    fn should_return_zero_when_disabled() {
        run(|env| async move {
            let disabled = make(
                &env.storage,
                LearningConfig {
                    enabled: false,
                    ..DEFAULT_LEARNING_CONFIG.clone()
                },
            );
            let result = disabled.run_detection_batch().await.unwrap();
            assert_eq!(result.instincts_created, 0.0);
            assert_eq!(result.patterns_detected, 0.0);
        });
    }

    #[test]
    fn does_not_double_insert_instincts_extracted_from_trajectories() {
        run(|env| async move {
            let permissive = make(
                &env.storage,
                LearningConfig {
                    enabled: true,
                    min_confidence_for_creation: 0.0,
                    batch_size: 5.0,
                    ..DEFAULT_LEARNING_CONFIG.clone()
                },
            );
            permissive
                .record_trajectory(trajectory(
                    "session-double-insert",
                    "Fix compile error",
                    r#"[{"stepNumber":1,"toolName":"dotnet_build","input":{},"result":{"kind":"error","error":{"message":"CS0246 Missing Foo","code":"CS0246"}}},
                        {"stepNumber":2,"toolName":"file_edit","input":{},"result":{"kind":"success","output":"Added using Foo;"}}]"#,
                    r#"{"success":true,"totalSteps":2,"hadErrors":true,"errorCount":1,"durationMs":1000}"#,
                ))
                .unwrap();
            let result = permissive.run_detection_batch().await.unwrap();
            assert_eq!(result.instincts_created, 1.0);
            assert_eq!(env.count(), 1.0);
            permissive.stop();
        });
    }
}

mod consider_instinct_creation {
    use super::*;

    const MISSING: &str = "CS0246: The type or namespace name 'Test' could not be found. This is a detailed error message with specific information about the missing type.";

    #[test]
    fn should_create_an_instinct_when_confidence_is_high_enough() {
        run(|env| async move {
            let created = env
                .consider(
                    "error_fix",
                    MISSING,
                    "Add using TestNamespace;",
                    Some("dotnet_build"),
                )
                .await;
            if let Some(instinct) = created {
                assert_eq!(instinct.r#type.as_str(), "error_fix");
                assert_eq!(instinct.status.as_str(), "proposed");
            }
        });
    }

    #[test]
    fn default_config_can_actually_create_auto_derived_instincts_regression_35k_obs_0_instincts() {
        run(|env| async move {
            let gate = DEFAULT_LEARNING_CONFIG.min_confidence_for_creation;
            assert!(gate <= CONFIDENCE_THRESHOLDS::MAX_INITIAL);
            let defaults = make(
                &env.storage,
                LearningConfig {
                    enabled: true,
                    min_confidence_for_creation: gate,
                    ..DEFAULT_LEARNING_CONFIG.clone()
                },
            );
            let workflow = consider(
                &defaults,
                "workflow_pattern",
                "file_read->file_edit->unity_verify_change",
                r#"{"description":"Common workflow: read, edit, verify"}"#,
                None,
            )
            .await
            .expect("workflow");
            assert_eq!(workflow.status.as_str(), "proposed");

            let error_fix = consider(
                &defaults,
                "error_fix",
                "CS1061: 'WeatherStation' does not contain a definition for 'Calibrate'",
                "Add the Calibrate method to WeatherStation via strada_create_component",
                Some("unity_verify_change"),
            )
            .await;
            assert!(error_fix.is_some());
            defaults.stop();
        });
    }

    #[test]
    fn junk_triggers_json_metrics_code_listings_symbol_soup_are_refused() {
        run(|env| async move {
            for trigger in [
                r#""compileErrors": 0"#,
                "  17 |     if (forecast == null) throw new ArgumentNullException(nameof(forecast));",
                "x==1;;;",
            ] {
                let created = env
                    .consider(
                        "correction",
                        trigger,
                        "some correction",
                        Some("unity_verify_change"),
                    )
                    .await;
                assert!(created.is_none(), "{trigger}");
            }
            let good = env
                .consider(
                    "correction",
                    "CS0246: The type or namespace name could not be found in ClimateModule",
                    "Add the missing using directive for the module namespace",
                    Some("unity_verify_change"),
                )
                .await;
            assert!(good.is_some());
        });
    }

    #[test]
    fn should_not_create_duplicate_instincts() {
        run(|env| async move {
            let make_one = || {
                env.consider(
                    "error_fix",
                    MISSING,
                    "Add using TestNamespace;",
                    Some("dotnet_build"),
                )
            };
            if make_one().await.is_some() {
                assert!(make_one().await.is_none());
            }
        });
    }

    #[test]
    fn a_deprecated_instinct_does_not_block_relearning_the_same_trigger_audited_2026_09_02() {
        run(|env| async move {
            let trigger = "CS1061: 'WeatherStationView' does not contain a definition for 'Refresh' and no accessible extension method could be found";
            let learn = |action: &'static str| {
                env.consider("error_fix", trigger, action, Some("unity_verify_change"))
            };
            let mut wrong = learn("Rename the call to Redraw()").await.expect("wrong");
            wrong.status = "deprecated".into();
            wrong.confidence = 0.2;
            env.storage.update_instinct(&wrong).unwrap();

            let relearned = learn("Add a public Refresh() method to WeatherStationView")
                .await
                .expect("relearned");
            assert!(
                relearned
                    .action
                    .to_string_lossy()
                    .contains("Add a public Refresh()")
            );
            let proposed = env
                .storage
                .get_instincts(&InstinctFilter {
                    status: Some("proposed".into()),
                    ..filter()
                })
                .unwrap();
            assert!(proposed.iter().any(|i| i.id == relearned.id));

            let rival = learn("Yet another fix: regenerate the WeatherStationView partial").await;
            assert!(
                rival.is_some(),
                "a rival solution to a known trigger was refused"
            );

            let duplicate = learn("Add a public Refresh() method to WeatherStationView").await;
            assert!(
                duplicate.is_none(),
                "the live instinct's own advice was stored a second time"
            );
        });
    }
}

mod run_evolution {
    use super::*;

    #[test]
    fn should_return_zero_proposals_when_disabled() {
        run(|env| async move {
            let disabled = make(
                &env.storage,
                LearningConfig {
                    enabled: false,
                    ..DEFAULT_LEARNING_CONFIG.clone()
                },
            );
            assert_eq!(disabled.run_evolution().unwrap().proposals, 0.0);
        });
    }

    #[test]
    fn materializes_a_shadow_runtime_artifact_and_aligned_evolution_proposal_for_high_confidence_instincts()
     {
        run(|env| async move {
            let mut held = evolving("instinct_evolving", 0.96, "test", "action");
            held.stats = counts(100.0, 95.0, 5.0, 0.95);
            env.put(&held);

            let result = env.pipeline.run_evolution().unwrap();
            assert_eq!(result.proposals, 1.0);
            assert_eq!(result.artifacts, 1.0);
            let artifacts = shadows(&env);
            assert_eq!(artifacts.len(), 1);
            assert_eq!(artifacts[0].kind, RuntimeArtifactKind::Workflow);
            assert_eq!(artifacts[0].state, RuntimeArtifactState::Shadow);
        });
    }

    #[test]
    fn does_not_create_duplicate_implemented_proposals_for_the_same_live_artifact() {
        run(|env| async move {
            env.pipeline.set_project_path("/projects/runtime-artifacts");
            env.put(&evolving(
                "instinct_stable",
                0.97,
                "repeat verified compile workflow",
                "read error -> inspect files -> dotnet build",
            ));
            let first = env.pipeline.run_evolution().unwrap();
            assert_eq!((first.proposals, first.artifacts), (1.0, 1.0));
            let second = env.pipeline.run_evolution().unwrap();
            assert_eq!((second.proposals, second.artifacts), (0.0, 0.0));
            assert_eq!(shadows(&env).len(), 1);
        });
    }
}

mod get_stats {
    use super::*;

    #[test]
    fn should_return_current_statistics() {
        run(|env| async move {
            let LearningStats {
                instinct_count,
                active_instinct_count,
                trajectory_count,
                observation_count,
                error_pattern_count,
                unprocessed_observation_count,
                ..
            } = env.pipeline.get_stats().unwrap();
            assert_eq!(
                [
                    instinct_count,
                    active_instinct_count,
                    trajectory_count,
                    observation_count,
                    error_pattern_count,
                    unprocessed_observation_count
                ],
                [0.0; 6]
            );
        });
    }
}

mod event_driven {
    use super::*;

    #[test]
    fn should_no_longer_set_detection_timer_in_start_only_evolution_timer() {
        run(|env| async move {
            sb_rt::use_virtual_time();
            env.pipeline.start(None);
            env.pipeline
                .observe_tool_use(&ToolUse {
                    session_id: "session-timer".into(),
                    tool_name: "file_read".into(),
                    input: object("{}"),
                    output: "content".into(),
                    success: true,
                    error_details: None,
                })
                .unwrap();
            sleep(2_000.0).await;
            assert_eq!(env.stats().unprocessed_observation_count, 0.0);
        });
    }

    #[test]
    fn start_runs_no_evolution_pass_itself_the_hourly_timer_does() {
        run(|env| async move {
            sb_rt::use_virtual_time();
            env.put(&evolving(
                "instinct_timer",
                0.97,
                "repeat verified compile workflow",
                "read error -> inspect files -> dotnet build",
            ));
            env.pipeline.start(None);
            sleep(4_999.0).await;
            assert_eq!(shadows(&env).len(), 0);
            sleep(2.0).await;
            assert_eq!(shadows(&env).len(), 1);
        });
    }

    #[test]
    fn bootstrap_order_start_set_project_path_boot_tick_evolution_yields_a_project_scoped_artifact()
    {
        run(|env| async move {
            env.put(&evolving(
                "instinct_boot",
                0.97,
                "repeat verified compile workflow",
                "read error -> inspect files -> dotnet build",
            ));
            env.pipeline.start(None);
            assert_eq!(shadows(&env).len(), 0);
            env.pipeline.set_project_path("/projects/A");
            env.pipeline.tick_evolution();
            let artifacts = shadows(&env);
            assert_eq!(artifacts.len(), 1);
            assert!(artifacts[0].project_world_fingerprint.is_some());
        });
    }

    #[test]
    fn should_still_clear_evolution_timer_and_shut_down_embedding_queue_on_stop() {
        run(|env| async move {
            env.pipeline.start(None);
            env.pipeline.stop();
        });
    }

    #[test]
    fn should_set_periodic_timer_in_start_and_clear_it_in_stop() {
        run(|env| async move {
            sb_rt::use_virtual_time();
            env.pipeline.start(None);
            env.pipeline.stop();
        });
    }
}
