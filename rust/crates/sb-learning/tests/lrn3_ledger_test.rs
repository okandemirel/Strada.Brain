//! `src/learning/ledger.test.ts`.

#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

#[path = "common/records.rs"]
mod records;

#[path = "lrn3_ledger_support/mod.rs"]
mod support;

use sb_contracts::learning::types::{Instinct, ScopeFilterMode};
use sb_js::JsString;
use sb_learning::learning::ledger::*;
use sb_learning::learning::storage::learning_storage::*;
use support::*;

const T0: f64 = 1_800_000_000_000.0;

fn plain() -> Instinct {
    instinct(T0, "{}")
}

fn add(storage: &LearningStorage, over: &str) -> Instinct {
    let made = instinct(T0, over);
    storage.create_instinct(&made, None).unwrap();
    made
}

fn credit(storage: &LearningStorage, id: &str, at: f64, success: bool) {
    storage
        .record_instinct_credit(&credit_row(id, at, success))
        .unwrap();
}

fn credits(storage: &LearningStorage, id: &str) -> Vec<InstinctCreditRecord> {
    let filter = CreditFilter {
        instinct_id: Some(id.to_owned()),
        ..CreditFilter::default()
    };
    storage.get_instinct_credits(&filter).unwrap()
}

fn ids(rows: &[SuspectGuidance]) -> Vec<&str> {
    rows.iter().map(|r| r.id.as_str()).collect()
}

fn found(storage: &LearningStorage, query: &str) -> Vec<String> {
    search_guidance(storage, &JsString::from(query), None)
        .unwrap()
        .into_iter()
        .map(|m| m.id)
        .collect()
}

fn retire(
    storage: &LearningStorage,
    id: &str,
    reason: &str,
    quarantine: Option<bool>,
    now: Option<f64>,
) -> RetireGuidanceResult {
    retire_guidance(storage, id, reason, "okan", quarantine, now).unwrap()
}

fn scoped(storage: &LearningStorage) -> Vec<String> {
    storage
        .get_instincts_for_scope(&ScopeQuery::new("/proj", ScopeFilterMode::All))
        .unwrap()
        .into_iter()
        .map(|i| i.id)
        .collect()
}

mod the_credit_ledger {
    use super::*;

    #[test]
    fn records_a_settled_run_with_its_verdict_its_source_and_the_confidence_it_moved() {
        with_storage(|storage| {
            let i = add(&storage, "{}");
            let mut row = credit_row(&i.id, T0 + HOUR, false);
            row.session_id = "chat-7".to_owned();
            row.verdict_score = 0.15;
            storage.record_instinct_credit(&row).unwrap();

            let rows = credits(&storage, &i.id);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].session_id, "chat-7");
            assert!(!rows[0].success);
            assert_eq!(rows[0].verdict_score, 0.15);
            assert_eq!(rows[0].source, CreditSource::Terminal);
            assert_eq!(rows[0].confidence_before, 0.8);
            assert_eq!(rows[0].status_at, "active");
        });
    }

    #[test]
    fn says_whether_an_outcome_was_the_runs_terminal_verdict_or_inferred() {
        with_storage(|storage| {
            let i = add(&storage, "{}");
            let mut row = credit_row(&i.id, T0 + 1.0, true);
            row.source = CreditSource::Observed;
            storage.record_instinct_credit(&row).unwrap();
            assert_eq!(credits(&storage, &i.id)[0].source, CreditSource::Observed);
        });
    }

    #[test]
    fn filters_by_instinct_window_and_limit_newest_first() {
        with_storage(|storage| {
            let a = add(&storage, "{}");
            let b = add(&storage, r#"{"name":"other"}"#);
            credit(&storage, &a.id, T0 + HOUR, false);
            credit(&storage, &a.id, T0 + 2.0 * HOUR, true);
            credit(&storage, &b.id, T0 + 3.0 * HOUR, false);

            let times: Vec<f64> = credits(&storage, &a.id)
                .iter()
                .map(|r| r.timestamp)
                .collect();
            assert_eq!(times, [T0 + 2.0 * HOUR, T0 + HOUR]);
            let since = CreditFilter {
                instinct_id: Some(a.id.clone()),
                since: Some(T0 + 2.0 * HOUR),
                ..CreditFilter::default()
            };
            assert_eq!(storage.get_instinct_credits(&since).unwrap().len(), 1);
            let limit = CreditFilter {
                limit: Some(1.0),
                ..CreditFilter::default()
            };
            assert_eq!(storage.get_instinct_credits(&limit).unwrap().len(), 1);
        });
    }

    #[test]
    fn prunes_old_rows_and_reports_how_many_went() {
        with_storage(|storage| {
            let i = add(&storage, "{}");
            credit(&storage, &i.id, T0, false);
            credit(&storage, &i.id, T0 + 10.0 * HOUR, false);
            assert_eq!(storage.prune_instinct_credits(T0 + HOUR).unwrap(), 1.0);
            assert_eq!(credits(&storage, &i.id).len(), 1);
        });
    }
}

mod the_record_for_one_piece_of_guidance {
    use super::*;

    #[test]
    fn carries_where_it_came_from_the_evidence_both_ways_the_runs_and_the_status_changes() {
        with_storage(|storage| {
            let i = add(
                &storage,
                r#"{"originSessionId":"sess-origin","sourceTrajectoryIds":["traj_1"],
                "userId":"u-okan","scopeType":"user","stats":{"timesSuggested":4,"timesApplied":3,
                "timesFailed":2,"successRate":0.6,"averageExecutionMs":10}}"#,
            );
            storage
                .add_instinct_scope_v2(&i.id, "/proj", Some("user"), Some("u-okan"))
                .unwrap();
            credit(&storage, &i.id, T0 + HOUR, true);
            credit(&storage, &i.id, T0 + 2.0 * HOUR, false);
            storage
                .write_lifecycle_log(&LifecycleEntry {
                    instinct_id: i.id.clone(),
                    from_status: "proposed".into(),
                    to_status: "active".into(),
                    reason: "Auto-promoted".into(),
                    confidence_at_transition: 0.7,
                    bayesian_alpha: 3.0,
                    bayesian_beta: 2.0,
                    observation_count: 5.0,
                    timestamp: T0 + 30.0 * 60_000.0,
                })
                .unwrap();

            let entry = ledger(&storage, &i.id, Some(T0 + 3.0 * HOUR));
            assert_eq!(
                entry.origin.origin_session_id.as_deref(),
                Some("sess-origin")
            );
            assert_eq!(entry.origin.owner.as_deref(), Some("u-okan"));
            assert_eq!(entry.origin.scope_type.as_ref().unwrap().as_str(), "user");
            assert!(
                entry
                    .origin
                    .scopes
                    .iter()
                    .any(|s| s.project_path == "/proj")
            );
            assert_eq!(entry.evidence.r#for, 3.0.into());
            assert_eq!(entry.evidence.against, 2.0);
            assert!(!entry.evidence.unmeasured);
            assert_eq!(
                entry.evidence.first_negative_at,
                Some((T0 + 2.0 * HOUR).into())
            );
            let times: Vec<_> = entry.runs.iter().map(|r| r.timestamp.clone()).collect();
            assert_eq!(times, [(T0 + 2.0 * HOUR).into(), (T0 + HOUR).into()]);
            assert_eq!(entry.timeline.len(), 1);
            assert_eq!(entry.timeline[0].from_status.as_str(), "proposed");
            assert_eq!(entry.timeline[0].to_status.as_str(), "active");
            assert_eq!(entry.timeline[0].reason.to_string_lossy(), "Auto-promoted");
            // Still offered to runs, with evidence against it, and for how long.
            assert!(entry.effect.in_effect);
            assert_eq!(entry.effect.ms_wrong_and_still_in_effect, Some(HOUR));
        });
    }

    #[test]
    fn an_unknown_id_has_no_ledger() {
        with_storage(|storage| {
            let entry = build_instinct_ledger(&storage, "nope", LedgerOptions::default()).unwrap();
            assert!(entry.is_none());
        });
    }

    #[test]
    fn no_evidence_is_not_good_evidence() {
        with_storage(|storage| {
            let i = add(&storage, "{}");
            let entry = ledger(&storage, &i.id, None);
            assert!(entry.evidence.unmeasured);
            let text = render(&entry);
            assert!(text.contains("NOT MEASURED"));
            assert!(text.contains("not the same as clean"));
            assert!(text.contains("none recorded — no run has settled credit"));
        });
    }

    #[test]
    fn evidence_that_is_counted_but_undated_is_disclosed() {
        with_storage(|storage| {
            let i = add(
                &storage,
                r#"{"stats":{"timesSuggested":9,"timesApplied":2,"timesFailed":7,
                "successRate":0.22,"averageExecutionMs":1}}"#,
            );
            let entry = ledger(&storage, &i.id, None);
            assert!(!entry.evidence.unmeasured);
            assert_eq!(entry.evidence.against, 7.0);
            assert!(entry.evidence.negative_evidence_undated);
            assert_eq!(entry.effect.ms_wrong_and_still_in_effect, None);
            assert!(render(&entry).contains("COUNTED BUT UNDATED"));
        });
    }
}

mod finding_a_bad_rule_without_knowing_its_id {
    use super::*;

    #[test]
    fn ranks_the_guidance_whose_runs_failed_above_a_confident_one_nothing_has_tested() {
        with_storage(|storage| {
            let bad = add(&storage, r#"{"name":"bad rule","confidence":0.9}"#);
            add(&storage, r#"{"name":"untested rule","confidence":0.95}"#);
            let good = add(&storage, r#"{"name":"good rule","confidence":0.6}"#);
            credit(&storage, &bad.id, T0 + HOUR, false);
            credit(&storage, &bad.id, T0 + 2.0 * HOUR, false);
            credit(&storage, &good.id, T0 + HOUR, true);

            let rows = suspects(&storage, Some(T0 + 3.0 * HOUR));
            assert_eq!(ids(&rows), [bad.id.as_str()]);
            assert_eq!(rows[0].failed_runs, 2.0);
            assert!(
                rows[0]
                    .why
                    .contains("2 of the 2 run(s) it influenced failed")
            );
            assert_eq!(rows[0].ms_wrong_and_still_in_effect, Some(2.0 * HOUR));
            let text = render_suspects(&rows).unwrap().to_string_lossy();
            assert!(text.contains("strada learning retire"));
        });
    }

    #[test]
    fn a_real_failure_with_undated_counters_still_makes_the_list() {
        with_storage(|storage| {
            let old = add(
                &storage,
                r#"{"name":"old bad rule","stats":{"timesSuggested":5,"timesApplied":1,
                "timesFailed":4,"successRate":0.2,"averageExecutionMs":1}}"#,
            );
            let rows = suspects(&storage, None);
            assert_eq!(ids(&rows), [old.id.as_str()]);
            assert!(rows[0].why.contains("undated"));
        });
    }

    #[test]
    fn an_empty_list_says_nothing_is_flagged_and_that_unmeasured_is_not_clean() {
        with_storage(|storage| {
            storage.create_instinct(&plain(), None).unwrap();
            assert!(suspects(&storage, None).is_empty());
            let text = render_suspects(&[]).unwrap().to_string_lossy();
            assert!(text.contains("unmeasured, not clean"));
        });
    }

    #[test]
    fn guidance_already_out_of_effect_is_not_listed_unless_asked_for() {
        with_storage(|storage| {
            let retired = add(&storage, r#"{"name":"retired rule","status":"deprecated"}"#);
            credit(&storage, &retired.id, T0 + HOUR, false);
            assert!(suspects(&storage, None).is_empty());
            let options = SuspectOptions {
                include_retired: Some(true),
                ..SuspectOptions::default()
            };
            let rows = find_suspect_guidance(&storage, options).unwrap();
            assert_eq!(ids(&rows), [retired.id.as_str()]);
        });
    }

    #[test]
    fn finds_a_rule_by_what_it_says() {
        with_storage(|storage| {
            let i = add(
                &storage,
                r#"{"name":"Pooling rule","action":"Reuse the object pool instead of Instantiate"}"#,
            );
            assert_eq!(found(&storage, "object pool"), [i.id]);
            assert!(found(&storage, "nothing matches this").is_empty());
            assert!(found(&storage, "   ").is_empty());
        });
    }
}

mod retiring_a_piece_of_guidance_and_proving_it_stopped {
    use super::*;

    #[test]
    fn one_action_ends_the_status_retires_what_it_generated_and_records_actor_and_reason() {
        with_storage(|storage| {
            let i = add(&storage, r#"{"name":"bad rule"}"#);
            storage.add_instinct_scope(&i.id, "/proj").unwrap();
            storage
                .upsert_runtime_artifact(&artifact(T0, &i.id, "active", None))
                .unwrap();
            credit(&storage, &i.id, T0 + HOUR, false);

            let result = retire(
                &storage,
                &i.id,
                "it tells runs to delete the asset database",
                None,
                Some(T0 + 4.0 * HOUR),
            );
            assert!(result.ok);
            assert!(result.detail.contains("active → deprecated"));
            assert!(result.detail.contains("1 generated artifact(s) retired"));

            let entry = result.entry.unwrap();
            assert_eq!(entry.status.as_str(), "deprecated");
            assert!(!entry.effect.in_effect);
            let reason = entry.effect.retired_reason.unwrap().to_string_lossy();
            assert!(reason.contains("Retired by okan"));
            assert!(reason.contains("asset database"));
            assert!(entry.effect.live_artifacts.is_empty());
            assert_eq!(
                entry.effect.ms_from_first_negative_to_retirement,
                Some(3.0 * HOUR)
            );
            let last = entry.timeline.last().unwrap();
            assert_eq!(last.from_status.as_str(), "active");
            assert_eq!(last.to_status.as_str(), "deprecated");
            // And it is out of the scope query a run retrieves through.
            assert!(!scoped(&storage).contains(&i.id));
        });
    }

    #[test]
    fn the_retirement_takes_effect_only_for_the_rule_retired() {
        with_storage(|storage| {
            let bad = add(&storage, r#"{"name":"bad"}"#);
            let keep = add(&storage, r#"{"name":"keep"}"#);
            for i in [&bad, &keep] {
                storage.add_instinct_scope(&i.id, "/proj").unwrap();
            }
            retire(&storage, &bad.id, "wrong", None, None);
            let ids = scoped(&storage);
            assert!(ids.contains(&keep.id));
            assert!(!ids.contains(&bad.id));
        });
    }

    #[test]
    fn quarantine_is_available_for_a_rule_that_must_never_come_back() {
        with_storage(|storage| {
            let i = add(&storage, r#"{"status":"permanent"}"#);
            let result = retire(&storage, &i.id, "keeps being wrong", Some(true), None);
            assert!(result.ok);
            assert_eq!(result.entry.unwrap().status.as_str(), "quarantined");
            assert!(!is_retrievable_status("quarantined"));
        });
    }

    #[test]
    fn an_unknown_id_and_an_already_retired_rule_are_refused() {
        with_storage(|storage| {
            let options = RetireOptions {
                reason: "r".into(),
                actor: "a".into(),
                quarantine: None,
                now: None,
            };
            assert!(!storage.retire_instinct("nope", &options).unwrap().ok);
            let i = add(&storage, r#"{"status":"deprecated"}"#);
            let again = storage.retire_instinct(&i.id, &options).unwrap();
            assert!(!again.ok);
            assert!(again.detail.contains("already deprecated"));
        });
    }

    #[test]
    fn a_retirement_is_not_an_effect_ending_by_itself() {
        with_storage(|storage| {
            let i = add(&storage, r#"{"status":"deprecated"}"#);
            storage
                .upsert_runtime_artifact(&artifact(T0, &i.id, "active", None))
                .unwrap();
            let entry = ledger(&storage, &i.id, None);
            assert!(entry.effect.in_effect);
            assert!(
                entry
                    .effect
                    .why
                    .to_string_lossy()
                    .contains("still carry its guidance")
            );
            assert_eq!(entry.effect.live_artifacts.len(), 1);
            assert!(render(&entry).contains("IS IT STILL HAVING AN EFFECT?\n  YES"));
            // And it is listed as suspect while anything still carries it.
            credit(&storage, &i.id, T0 + HOUR, false);
            assert_eq!(ids(&suspects(&storage, None)), [i.id.as_str()]);
        });
    }

    #[test]
    fn a_run_shown_the_rule_after_a_retirement_is_flagged() {
        with_storage(|storage| {
            let i = add(&storage, "{}");
            retire(&storage, &i.id, "wrong", None, Some(T0 + HOUR));
            let mut row = credit_row(&i.id, T0 + 3.0 * HOUR, false);
            row.exposed_at = Some(T0 + 2.0 * HOUR);
            storage.record_instinct_credit(&row).unwrap();
            let entry = ledger(&storage, &i.id, None);
            assert_eq!(entry.effect.runs_after_retirement, 1.0);
            assert!(render(&entry).contains("after it was retired"));
        });
    }

    #[test]
    fn credit_settled_after_a_retirement_with_no_recorded_exposure_is_unplaceable() {
        with_storage(|storage| {
            let i = add(&storage, "{}");
            retire(&storage, &i.id, "wrong", None, Some(T0 + HOUR));
            credit(&storage, &i.id, T0 + 2.0 * HOUR, false);
            let entry = ledger(&storage, &i.id, None);
            assert_eq!(entry.effect.runs_after_retirement, 0.0);
            assert_eq!(entry.effect.runs_after_retirement_exposure_unknown, 1.0);
            assert!(render(&entry).contains("exposure time was never recorded"));
        });
    }

    #[test]
    fn a_superseded_rule_explains_itself_in_the_timeline() {
        with_storage(|storage| {
            let winner = add(&storage, r#"{"name":"winner"}"#);
            let loser = add(&storage, r#"{"name":"loser"}"#);
            storage.merge_instincts(&winner.id, &loser.id).unwrap();

            let entry = ledger(&storage, &loser.id, None);
            assert_eq!(entry.status.as_str(), "deprecated");
            assert_eq!(entry.timeline.len(), 1);
            let superseded = format!("Superseded by {}", winner.id);
            assert!(
                entry.timeline[0]
                    .reason
                    .to_string_lossy()
                    .contains(&superseded)
            );
            assert!(!entry.effect.in_effect);
            let reason = entry.effect.retired_reason.unwrap().to_string_lossy();
            assert!(reason.contains("Superseded"));
        });
    }
}

mod a_run_shown_the_rule_that_did_not_use_it {
    use super::*;
    use sb_contracts::learning::hooks::error_learning_hooks::{
        ErrorAnalysis, ErrorContext, ResolutionContext,
    };
    use sb_contracts::learning::types::DEFAULT_LEARNING_CONFIG;
    use sb_learning::learning::hooks::error_learning_hooks::ErrorLearningHooks;
    use sb_learning::learning::matching::pattern_matcher::PatternMatcher;
    use sb_learning::learning::pipeline::learning_pipeline::LearningPipeline;
    use sb_learning::learning::scoring::confidence_scorer::ConfidenceScorer;
    use sb_replay::TempDir;
    use sb_sqlite::Db;

    #[test]
    fn reports_the_misfire_under_its_own_heading_never_as_a_failed_run_or_a_verdict() {
        sb_rt::run(async {
            let dir = TempDir::new().unwrap();
            let db = Db::spawn().unwrap();
            let storage =
                LearningStorage::with_strada_home(db, dir.join("learning.db"), dir.join("home"));
            storage.initialize().unwrap();
            let pipeline = LearningPipeline::new(
                storage.clone(),
                DEFAULT_LEARNING_CONFIG.clone(),
                None,
                None,
                None,
            )
            .unwrap();
            let hooks = ErrorLearningHooks::new(
                pipeline.clone(),
                PatternMatcher::new(storage.clone(), Default::default()),
                ConfidenceScorer::default(),
                storage.clone(),
            );
            hooks.enable();
            let message = "error CS0246: The type or namespace name could not be found";
            let rule = add(&storage, &format!(r#"{{"triggerPattern":"{message}"}}"#));
            let error_context = ErrorContext {
                tool_name: "dotnet_build".to_owned(),
                error_output: message.into(),
                analysis: ErrorAnalysis {
                    has_errors: true,
                    error_count: 1.0,
                    summary: "1 error".into(),
                    recovery_injection: "".into(),
                    learned_solutions: None,
                },
                session_id: "session-other-fix".to_owned(),
                task_run_id: None,
                user_id: None,
                timestamp: sb_rt::date_now(),
                file_path: None,
                metadata: None,
            };
            let shown = hooks.on_before_error_analysis(&error_context).unwrap();
            assert!(
                shown
                    .suggestions
                    .iter()
                    .any(|m| m.instinct.as_ref().is_some_and(|i| i.id == rule.id))
            );
            // The run repaired it another way, succeeded, and said it used none of what it
            // was shown.
            hooks
                .on_after_error_resolution(ResolutionContext {
                    error_context,
                    action: "Referenced the package that defines the type".into(),
                    success: true,
                    resolution_tool: None,
                    resolution_time_ms: None,
                    attempts: None,
                    applied_instinct_ids: Some(Vec::new()),
                    task_run_id: None,
                    correlation_id: Some(shown.correlation_id),
                    derivation: None,
                })
                .await
                .unwrap();
            let rows = credits(&storage, &rule.id);
            assert_eq!(rows.len(), 1);
            assert!(!rows[0].applied && !rows[0].success);

            let entry = ledger(&storage, &rule.id, None);
            let suspect = suspects(&storage, None)
                .into_iter()
                .find(|s| s.id == rule.id)
                .unwrap();
            // The two surfaces agree about the one row.
            assert_eq!(suspect.failed_runs, 0.0);
            assert_eq!(suspect.shown_not_applied, 1.0);
            assert!(entry.runs.is_empty());
            assert_eq!(entry.shown_not_applied.len(), 1);
            assert_eq!(entry.evidence.against, 0.0);
            assert_eq!(entry.evidence.shown_not_applied, 1.0);
            assert!(!entry.evidence.unmeasured);
            assert_eq!(
                entry.evidence.first_negative_at,
                Some(rows[0].timestamp.into())
            );

            let text = render(&entry);
            assert!(!text.contains("FAILED"));
            assert!(!text.contains("verdict 0.25"));
            assert!(text.contains("RUNS IT INFLUENCED (0 recorded)"));
            let listed = text.split("SHOWN, NOT USED (1 recorded)").nth(1).unwrap();
            assert!(listed.contains("session session-other-fix"));
            pipeline.stop();
            storage.close().unwrap();
        })
        .unwrap();
    }

    #[test]
    fn an_application_that_failed_is_still_a_failed_run_it_influenced() {
        with_storage(|storage| {
            let i = add(&storage, "{}");
            let mut row = credit_row(&i.id, T0 + HOUR, false);
            row.session_id = "run-applied".to_owned();
            row.verdict_score = 0.15;
            storage.record_instinct_credit(&row).unwrap();

            let entry = ledger(&storage, &i.id, Some(T0 + 2.0 * HOUR));
            assert_eq!(entry.runs.len(), 1);
            assert_eq!(entry.evidence.against, 1.0);
            assert_eq!(entry.evidence.shown_not_applied, 0.0);
            let text = render(&entry);
            let line = text
                .split("RUNS IT INFLUENCED (1 recorded)\n")
                .nth(1)
                .unwrap()
                .lines()
                .next()
                .unwrap();
            assert!(line.contains("FAILED  session run-applied  verdict 0.15"));
        });
    }
}

mod the_run_to_ledger_path {
    use super::*;
    use sb_contracts::core::event_bus::ToolResultEvent;
    use sb_contracts::learning::types::DEFAULT_LEARNING_CONFIG;
    use sb_js::json::Object;
    use sb_learning::learning::pipeline::learning_pipeline::{LearningPipeline, TerminalVerdict};
    use sb_replay::TempDir;
    use sb_sqlite::Db;

    #[test]
    fn a_settled_run_appears_in_the_ledger_with_its_terminal_verdict() {
        sb_rt::run(async {
            let dir = TempDir::new().unwrap();
            let db = Db::spawn().unwrap();
            let storage =
                LearningStorage::with_strada_home(db, dir.join("learning.db"), dir.join("home"));
            storage.initialize().unwrap();
            let mut config = DEFAULT_LEARNING_CONFIG.clone();
            config.enabled = true;
            config.detection_interval_ms = 1000.0;
            config.evolution_interval_ms = 5000.0;
            config.min_confidence_for_creation = 0.5;
            config.batch_size = 5.0;
            let pipeline =
                LearningPipeline::new(storage.clone(), config, None, None, None).unwrap();
            let i = add(
                &storage,
                r#"{"confidence":0.5,"bayesianAlpha":3,"bayesianBeta":3}"#,
            );
            let event = |session: &str| ToolResultEvent {
                session_id: session.to_owned(),
                tool_name: "shell".to_owned(),
                input: Object::new(),
                output: "ok".into(),
                success: true,
                error_details: None,
                retry_count: None,
                task_run_id: None,
                applied_instinct_ids: Some(vec![i.id.clone()]),
                timestamp: sb_rt::date_now(),
            };

            // A run whose terminal verdict is known.
            pipeline.handle_tool_result(event("run-a")).await.unwrap();
            assert!(
                credits(&storage, &i.id).is_empty(),
                "credit was booked mid-run"
            );
            let failed = TerminalVerdict {
                success: false,
                verdict_score: None,
            };
            pipeline
                .clear_run_instinct_credits("run-a", Some(failed), None)
                .unwrap();

            // And one whose caller knew no terminal verdict.
            pipeline.handle_tool_result(event("run-b")).await.unwrap();
            pipeline
                .clear_run_instinct_credits("run-b", None, None)
                .unwrap();

            let rows = credits(&storage, &i.id);
            assert_eq!(rows.len(), 2);
            let of = |session: &str| rows.iter().find(|r| r.session_id == session).unwrap();
            let a = of("run-a");
            assert!(!a.success);
            assert_eq!(a.source, CreditSource::Terminal);
            let b = of("run-b");
            assert!(b.success);
            assert_eq!(b.source, CreditSource::Observed);
            assert!(a.confidence_after < a.confidence_before);

            let entry = ledger(&storage, &i.id, None);
            assert_eq!(entry.runs.len(), 2);
            assert!(render(&entry).contains("session run-a"));
            pipeline.stop();
            storage.close().unwrap();
        })
        .unwrap();
    }
}
