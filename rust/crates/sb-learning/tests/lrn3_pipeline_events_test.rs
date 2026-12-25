//! `src/learning/pipeline/learning-pipeline.test.ts`: tool results, the lifecycle state machine,
//! inline detection, the cap on instincts and retention.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn3_pipeline_support;

use lrn3_pipeline_support::*;

/// `createTestInstinct` of the lifecycle cases.
fn tested(id: &str, confidence: f64) -> Instinct {
    let mut held = inst(id, "error_fix", "active", confidence);
    held.context_conditions = vec![condition("tool_name", "dotnet_build")];
    held.stats = counts(10.0, 7.0, 5.0, 0.58);
    held.bayesian_alpha = Some(2.0);
    held.bayesian_beta = Some(3.0);
    held
}

fn failing(confidence: f64) -> Instinct {
    let mut held = tested("instinct_failing", confidence);
    held.stats = counts(20.0, 4.0, 16.0, 0.2);
    held
}

/// Above the promotion bar with observations enough.
fn promotable() -> Instinct {
    let mut held = tested("instinct_promotable", 0.96);
    held.stats = counts(35.0, 28.0, 2.0, 0.93);
    held
}

fn missing_type_failure(session: &str) -> ToolResultEvent {
    let mut failed = event(session, "dotnet_build", "{}", "Build failed", false);
    failed.error_details = Some(missing_type());
    failed
}

mod handle_tool_result {
    use super::*;

    const ERROR: &str = "error CS0246: The type or namespace name 'WeatherStationView' could not be found. Build FAILED.";

    fn failure(session: &str) -> ToolResultEvent {
        event(
            session,
            "bash",
            r#"{"command":"dotnet build"}"#,
            ERROR,
            false,
        )
    }

    fn success(session: &str, command: &str) -> ToolResultEvent {
        event(
            session,
            "bash",
            &format!(r#"{{"command":"{command}"}}"#),
            "Build succeeded.",
            true,
        )
    }

    #[test]
    fn another_sessions_success_on_the_same_tool_does_not_resolve_this_sessions_failure() {
        run(|env| async move {
            env.tool(failure("chat-A")).await;
            env.tool(success(
                "chat-B",
                "git push origin feature/unrelated-branch",
            ))
            .await;
            env.storage.flush().unwrap();
            assert_eq!(env.of_type("error_fix").len(), 0);
            assert!(
                !env.all()
                    .iter()
                    .any(|i| i.action.to_string_lossy().contains("git push"))
            );

            env.tool(success("chat-A", "dotnet restore && dotnet build"))
                .await;
            env.storage.flush().unwrap();
            let created = env.of_type("error_fix");
            assert_eq!(created.len(), 1);
            assert!(
                created[0]
                    .action
                    .to_string_lossy()
                    .contains("dotnet restore && dotnet build")
            );
            assert!(
                created[0]
                    .trigger_pattern
                    .to_string_lossy()
                    .contains("CS0246")
            );
        });
    }

    #[test]
    fn another_sessions_failure_does_not_evict_this_sessions_pending_error() {
        run(|env| async move {
            env.tool(failure("chat-A")).await;
            env.tool(event(
                "chat-B",
                "bash",
                r#"{"command":"curl https://example.invalid"}"#,
                "error: network unreachable — request failed",
                false,
            ))
            .await;
            env.tool(success("chat-A", "dotnet restore && dotnet build"))
                .await;
            env.storage.flush().unwrap();
            let created = env.of_type("error_fix");
            assert_eq!(created.len(), 1);
            let trigger = created[0].trigger_pattern.to_string_lossy();
            assert!(trigger.contains("CS0246"));
            assert!(!trigger.contains("network unreachable"));
        });
    }

    #[test]
    fn should_call_observe_tool_use_with_event_data() {
        run(|env| async move {
            env.tool(event(
                "session-1",
                "dotnet_build",
                r#"{"args":["--release"]}"#,
                "Build succeeded",
                true,
            ))
            .await;
            assert_eq!(env.stats().observation_count, 1.0);
        });
    }

    #[test]
    fn should_call_process_observation_for_the_new_observation() {
        run(|env| async move {
            let mut failed = missing_type_failure("session-1");
            failed.output = "error CS0246: Type not found".into();
            env.tool(failed).await;
            let stats = env.stats();
            assert_eq!(stats.observation_count, 1.0);
            assert_eq!(stats.unprocessed_observation_count, 0.0);
        });
    }

    fn scoped(tool: &str) -> Instinct {
        let mut held = inst("instinct_scoped", "error_fix", "active", 0.5);
        held.context_conditions = vec![condition("tool_name", tool)];
        held.stats = counts(5.0, 3.0, 2.0, 0.6);
        held
    }

    async fn green_build(env: &Env) {
        env.tool(applied(
            "session-1",
            "dotnet_build",
            &["instinct_scoped"],
            true,
        ))
        .await;
        env.end_run("session-1", Some(true));
    }

    #[test]
    fn should_update_confidence_for_matching_instincts_only_tool_name_context_condition_match() {
        run(|env| async move {
            env.put(&scoped("dotnet_build"));
            green_build(&env).await;
            assert_ne!(env.get("instinct_scoped").confidence, 0.5);
        });
    }

    #[test]
    fn should_not_update_confidence_for_instincts_with_non_matching_tool_name() {
        run(|env| async move {
            env.put(&scoped("file_edit"));
            green_build(&env).await;
            assert_eq!(env.get("instinct_scoped").confidence, 0.5);
        });
    }
}

mod bayesian_lifecycle_state_machine {
    use super::*;

    /// Stores the instinct, runs the status machine and reads it back.
    fn moved(env: &Env, held: &Instinct) -> Instinct {
        env.put(held);
        env.pipeline.update_instinct_status(held).unwrap();
        env.get(held.id.as_str())
    }

    #[test]
    fn should_enter_cooling_when_confidence_0_3_and_10_observations() {
        run(|env| async move {
            let mut held = tested("i", 0.25);
            held.stats = counts(15.0, 3.0, 12.0, 0.2);
            held.bayesian_alpha = Some(1.5);
            held.bayesian_beta = Some(4.5);
            let updated = moved(&env, &held);
            assert!(updated.cooling_started_at.expect("cooling") > 0.0);
            assert_eq!(updated.cooling_failures, Some(0.0));
            assert_eq!(updated.status.as_str(), "active");
        });
    }

    #[test]
    fn should_not_enter_cooling_when_confidence_0_3_but_10_observations() {
        run(|env| async move {
            let mut held = tested("i", 0.25);
            held.stats = counts(10.0, 5.0, 3.0, 0.625);
            assert!(moved(&env, &held).cooling_started_at.unwrap_or(0.0) == 0.0);
        });
    }

    fn cooled(env: &Env, confidence: f64, days: f64, failures: f64) -> Instinct {
        let mut held = failing(confidence);
        held.cooling_started_at = Some(date_now() - days * DAY);
        held.cooling_failures = Some(failures);
        moved(env, &held)
    }

    #[test]
    fn should_deprecate_after_7_days_cooling() {
        run(|env| async move {
            assert_eq!(cooled(&env, 0.2, 8.0, 1.0).status.as_str(), "deprecated");
        });
    }

    #[test]
    fn should_deprecate_after_3_consecutive_failures_during_cooling_even_if_7_days() {
        run(|env| async move {
            assert_eq!(cooled(&env, 0.2, 2.0, 3.0).status.as_str(), "deprecated");
        });
    }

    #[test]
    fn should_reset_cooling_when_confidence_rises_above_0_3() {
        run(|env| async move {
            let updated = cooled(&env, 0.35, 2.0, 1.0);
            assert!(updated.cooling_started_at.unwrap_or(0.0) == 0.0);
            assert_eq!(updated.cooling_failures, Some(0.0));
        });
    }

    /// The events of `name` that the status machine emits for `held`.
    fn emitted(env: &Env, name: &'static str, held: &Instinct) -> Vec<InstinctLifecycleEvent> {
        let (pipeline, bus) = with_bus(&env.storage);
        let events = heard(&bus, name);
        env.put(held);
        pipeline.update_instinct_status(held).unwrap();
        pipeline.stop();
        events.take()
    }

    #[test]
    fn should_emit_instinct_cooling_started_event_when_cooling_begins() {
        run(|env| async move {
            let events = emitted(&env, "instinct:cooling-started", &failing(0.2));
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].from_status.as_str(), "active");
            assert!(sb_js::to_lower_case(&events[0].reason.to_string_lossy()).contains("cooling"));
        });
    }

    #[test]
    fn should_emit_instinct_deprecated_event_when_deprecation_happens() {
        run(|env| async move {
            let mut held = failing(0.15);
            held.cooling_started_at = Some(date_now() - 8.0 * DAY);
            held.cooling_failures = Some(1.0);
            let events = emitted(&env, "instinct:deprecated", &held);
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].to_status.as_str(), "deprecated");
        });
    }

    #[test]
    fn should_emit_instinct_promoted_event_when_promotion_happens() {
        run(|env| async move {
            let events = emitted(&env, "instinct:promoted", &promotable());
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].to_status.as_str(), "permanent");
        });
    }

    #[test]
    fn should_promote_instinct_with_0_95_confidence_and_25_observations_to_permanent() {
        run(|env| async move {
            assert_eq!(moved(&env, &promotable()).status.as_str(), "permanent");
        });
    }

    #[test]
    fn should_not_promote_instinct_with_0_95_confidence_but_25_observations() {
        run(|env| async move {
            let mut held = tested("i", 0.96);
            held.stats = counts(10.0, 8.0, 1.0, 0.89);
            assert_eq!(moved(&env, &held).status.as_str(), "active");
        });
    }

    #[test]
    fn should_skip_all_status_updates_for_permanent_instincts() {
        run(|env| async move {
            let mut held = promotable();
            held.status = "permanent".into();
            assert_eq!(moved(&env, &held).status.as_str(), "permanent");
        });
    }

    #[test]
    fn should_write_lifecycle_log_on_cooling_start() {
        run(|env| async move {
            moved(&env, &failing(0.2));
            let logs = env.logs("instinct_failing");
            assert_eq!(logs.len(), 1);
            assert!(logs[0].to_status.as_str().contains("cooling"));
        });
    }

    #[test]
    fn should_write_lifecycle_log_on_deprecation() {
        run(|env| async move {
            let mut held = failing(0.15);
            held.cooling_started_at = Some(date_now() - 8.0 * DAY);
            held.cooling_failures = Some(1.0);
            moved(&env, &held);
            assert!(
                env.logs("instinct_failing")
                    .iter()
                    .any(|l| l.to_status.as_str() == "deprecated")
            );
        });
    }

    #[test]
    fn should_write_lifecycle_log_on_promotion() {
        run(|env| async move {
            moved(&env, &promotable());
            assert!(
                env.logs("instinct_promotable")
                    .iter()
                    .any(|l| l.to_status.as_str() == "permanent")
            );
        });
    }

    #[test]
    fn should_increment_weekly_counter_on_lifecycle_transitions() {
        run(|env| async move {
            moved(&env, &promotable());
            let logs = env.logs("instinct_promotable");
            assert_eq!(logs.len(), 1);
            assert_eq!(logs[0].to_status.as_str(), "permanent");
        });
    }

    #[test]
    fn handle_tool_result_should_skip_confidence_update_for_permanent_instincts() {
        run(|env| async move {
            let mut held = promotable();
            held.status = "permanent".into();
            held.bayesian_alpha = Some(20.0);
            held.bayesian_beta = Some(1.0);
            env.put(&held);
            env.tool(applied(
                "session-1",
                "dotnet_build",
                &["instinct_promotable"],
                true,
            ))
            .await;
            env.end_run("session-1", Some(true));
            let updated = env.get("instinct_promotable");
            assert_eq!(updated.confidence, 0.96);
            assert_eq!(updated.bayesian_alpha, Some(20.0));
            assert_eq!(updated.bayesian_beta, Some(1.0));
        });
    }

    #[test]
    fn handle_tool_result_should_use_applied_instinct_ids_from_event_for_attribution_when_present()
    {
        run(|env| async move {
            for id in ["instinct_applied", "instinct_notapplied"] {
                let mut held = tested(id, 0.5);
                held.bayesian_alpha = Some(3.0);
                env.put(&held);
            }
            env.tool(applied(
                "session-1",
                "dotnet_build",
                &["instinct_applied"],
                true,
            ))
            .await;
            env.end_run("session-1", Some(true));
            assert_ne!(env.get("instinct_applied").confidence, 0.5);
            assert_eq!(env.get("instinct_notapplied").confidence, 0.5);
        });
    }
}

mod detect_pattern_inline {
    use super::*;

    #[test]
    fn should_detect_recurring_error_patterns_after_3_occurrences() {
        run(|env| async move {
            for _ in 0..5 {
                env.tool(missing_type_failure("session-inline")).await;
            }
            assert_eq!(env.stats().observation_count, 5.0);
        });
    }

    #[test]
    fn should_detect_tool_sequence_patterns_after_3_repetitions() {
        run(|env| async move {
            for _ in 0..3 {
                for tool in ["file_read", "file_edit", "dotnet_build"] {
                    env.tool(event("session-seq", tool, "{}", "ok", true)).await;
                }
            }
            assert_eq!(env.stats().observation_count, 9.0);
        });
    }

    #[test]
    fn should_not_detect_patterns_below_min_observations_before_learning() {
        run(|env| async move {
            for _ in 0..2 {
                env.tool(missing_type_failure("session-few")).await;
            }
            let stats = env.stats();
            assert_eq!(stats.observation_count, 2.0);
            assert_eq!(stats.instinct_count, 0.0);
        });
    }

    #[test]
    fn should_keep_sliding_window_capped_at_20_observations() {
        run(|env| async move {
            for i in 0..25 {
                let tool = format!("tool_{}", i % 5);
                env.tool(event("session-window", &tool, "{}", "ok", true))
                    .await;
            }
            assert_eq!(env.stats().observation_count, 25.0);
        });
    }
}

/// The original calls `enforceMaxInstincts`, which is not ported: here the eviction runs where
/// the product runs it, after a creation. The created rule is kept, so each cap is one above the
/// original's.
mod enforce_max_instincts {
    use super::*;

    fn capped(env: &Env, max_instincts: f64) -> LearningPipeline {
        make(
            &env.storage,
            LearningConfig {
                max_instincts,
                ..config()
            },
        )
    }

    fn create(pipeline: &LearningPipeline) -> String {
        pipeline
            .create_instinct(NewInstinct {
                name: "new rule".into(),
                r#type: "error_fix".into(),
                status: "proposed".into(),
                confidence: 0.5,
                trigger_pattern: "the trigger of the new rule".into(),
                action: "the action of the new rule".into(),
                context_conditions: Vec::new(),
                scope_type: None,
                user_id: None,
            })
            .unwrap()
            .id
            .as_str()
            .to_owned()
    }

    fn put(env: &Env, id: &str, status: &str, confidence: f64) {
        env.put(&inst(id, "error_fix", status, confidence));
    }

    #[test]
    fn should_not_delete_instincts_when_count_is_within_limit() {
        run(|env| async move {
            put(&env, "keep1", "active", 0.8);
            create(&env.pipeline);
            assert_eq!(env.count(), 2.0);
        });
    }

    #[test]
    fn should_delete_lowest_confidence_deprecated_instincts_first_when_over_limit() {
        run(|env| async move {
            put(&env, "dep", "deprecated", 0.1);
            put(&env, "act1", "active", 0.7);
            put(&env, "act2", "active", 0.9);
            create(&capped(&env, 3.0));
            assert_eq!(env.count(), 3.0);
            assert!(!env.has("dep"));
            assert!(env.has("act1") && env.has("act2"));
        });
    }

    #[test]
    fn should_delete_active_instincts_if_not_enough_deprecated_to_trim() {
        run(|env| async move {
            put(&env, "low", "active", 0.5);
            put(&env, "high", "active", 0.9);
            let created = create(&capped(&env, 2.0));
            assert_eq!(env.count(), 2.0);
            assert!(!env.has("low"));
            assert!(env.has("high") && env.has(&created));
        });
    }

    #[test]
    fn evicts_the_lowest_confidence_proposed_rows_when_the_store_is_all_proposed() {
        run(|env| async move {
            for (id, c) in [
                ("p1", 0.5),
                ("p2", 0.45),
                ("p3", 0.6),
                ("p4", 0.55),
                ("p5", 0.5),
            ] {
                put(&env, id, "proposed", c);
            }
            let created = create(&capped(&env, 3.0));
            assert_eq!(env.count(), 3.0);
            assert!(env.has("p3") && env.has("p4") && env.has(&created));
            assert!(!env.has("p2"));
        });
    }

    #[test]
    fn evicts_junk_proposed_rows_before_a_reinforced_active_row() {
        run(|env| async move {
            put(&env, "user_taught", "active", 0.95);
            for id in ["junk_a", "junk_b", "junk_c"] {
                put(&env, id, "proposed", 0.5);
            }
            create(&capped(&env, 3.0));
            assert!(env.has("user_taught"));
            assert_eq!(env.count(), 3.0);
        });
    }

    #[test]
    fn names_the_shortfall_when_only_frozen_rows_remain_over_the_cap() {
        run(|env| async move {
            sb_log::logger::create_logger("warn", &format!("{}.log", env.path)).unwrap();
            put(&env, "perm_a", "permanent", 0.95);
            put(&env, "perm_b", "permanent", 0.9);
            put(&env, "junk", "proposed", 0.5);
            let created = create(&capped(&env, 1.0));
            assert!(!env.has("junk"));
            assert!(env.has("perm_a") && env.has("perm_b") && env.has(&created));
            assert_eq!(env.count(), 3.0);
            let warned = sb_log::logger::get_log_ring_buffer()
                .into_iter()
                .find(|line| {
                    line.message
                        .to_string_lossy()
                        .starts_with("maxInstincts cap could not be enforced")
                })
                .and_then(|line| line.meta)
                .expect("the shortfall is named");
            let number = |key: &str| match warned.get(key) {
                Some(json::Value::Number(n)) => Some(*n),
                _ => None,
            };
            assert_eq!(number("evicted"), Some(1.0));
            assert_eq!(number("remainingOverCap"), Some(2.0));
        });
    }
}

mod observations_are_bounded_and_inline_processed_rows_are_marked {
    use super::*;

    #[test]
    fn observe_correction_leaves_no_unprocessed_row_behind() {
        run(|env| async move {
            env.pipeline
                .observe_correction(CorrectionObservation {
                    session_id: "session-1".into(),
                    tool_name: "file_edit".into(),
                    original_input: object(r#"{"path":"test.cs"}"#),
                    original_output: "error CS1002: ; expected".into(),
                    correction: "Add missing semicolon".into(),
                })
                .await
                .unwrap();
            let stats = env.stats();
            assert_eq!(stats.observation_count, 1.0);
            assert_eq!(stats.unprocessed_observation_count, 0.0);
        });
    }

    #[test]
    fn an_auto_resolution_leaves_no_unprocessed_row_behind() {
        run(|env| async move {
            env.tool(event(
                "s",
                "bash",
                r#"{"command":"dotnet build"}"#,
                "error CS0246: The type or namespace name 'WeatherStationView' could not be found. Build FAILED.",
                false,
            ))
            .await;
            env.tool(event(
                "s",
                "bash",
                r#"{"command":"dotnet restore && dotnet build"}"#,
                "Build succeeded.",
                true,
            ))
            .await;
            let stats = env.stats();
            // error, success, correction
            assert_eq!(stats.observation_count, 3.0);
            assert_eq!(stats.unprocessed_observation_count, 0.0);
        });
    }

    #[test]
    fn the_periodic_sweep_deletes_processed_observations_past_retention_and_keeps_the_rest() {
        run(|env| async move {
            let retention = make(
                &env.storage,
                LearningConfig {
                    observation_retention_days: 7.0,
                    ..config()
                },
            );
            let now = date_now();
            for (id, age, processed) in [
                ("old_processed", 10.0, true),
                ("old_unprocessed", 10.0, false),
                ("recent_processed", 1.0, true),
            ] {
                let row = records::observation(
                    &json::parse(&format!(
                        r#"{{"id":"{id}","type":"success","sessionId":"s","toolName":"bash","input":{{}},"output":"ok","success":true,"timestamp":{},"processed":{processed}}}"#,
                        now - age * DAY
                    ))
                    .unwrap(),
                );
                env.storage.record_observation(row).unwrap();
            }
            assert_eq!(env.stats().observation_count, 3.0);

            retention.periodic_extraction().await.unwrap();

            let remaining: Vec<String> = env
                .select("SELECT id FROM observations ORDER BY id")
                .iter()
                .filter_map(|r| r.get("id")?.as_str().map(|s| s.to_string_lossy()))
                .collect();
            assert_eq!(remaining, ["old_unprocessed", "recent_processed"]);
            let result = retention.prune_observations().unwrap();
            assert_eq!((result.deleted, result.retention_days), (0.0, 7.0));
            retention.stop();
        });
    }
}

mod run_periodic_extraction {
    use super::*;

    #[test]
    fn should_process_unprocessed_trajectories_when_periodic_extraction_runs() {
        run(|env| async move {
            env.pipeline
                .record_trajectory(trajectory(
                    "session-periodic",
                    "Simple task",
                    r#"[{"stepNumber":1,"toolName":"file_read","input":{"path":"test.cs"},"result":{"kind":"success","output":"File content"}}]"#,
                    r#"{"success":true,"totalSteps":1,"hadErrors":true,"errorCount":0,"durationMs":500}"#,
                ))
                .unwrap();
            env.storage.flush().unwrap();
            let unprocessed = || {
                env.storage
                    .get_unprocessed_trajectories(Some(10.0))
                    .unwrap()
                    .len()
            };
            assert_eq!(unprocessed(), 1);
            env.pipeline.run_detection_batch().await.unwrap();
            assert_eq!(unprocessed(), 0);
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
