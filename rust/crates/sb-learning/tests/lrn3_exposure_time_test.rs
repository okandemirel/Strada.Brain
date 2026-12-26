//! `src/learning/exposure-time.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn3_hooks_support;

use lrn3_hooks_support::*;
use sb_learning::learning::ledger::*;
use sb_learning::learning::pipeline::learning_pipeline::*;
use sb_learning::learning::storage::learning_storage::*;
use sb_rt::{date_now, sleep};

/// A fixed past clock, so "before the retirement" is not a race against the test.
const T0: f64 = 1_700_000_000_000.0;
const HOUR: f64 = 3_600_000.0;
const CHAT: &str = "chat-exposure";

fn seeded(storage: &LearningStorage, id: &str) {
    store(
        storage,
        &instinct(&format!(
            r#""id":"{id}","name":"using-directive rule","triggerPattern":"CS0246",
            "action":"Add a using directive for the missing namespace",
            "stats":{{"timesSuggested":3,"timesApplied":3,"timesFailed":0,"successRate":1,"averageExecutionMs":10}},
            "createdAt":{T0},"updatedAt":{T0}"#
        )),
    );
}

fn tool_event(
    run: Option<&str>,
    ids: &[&str],
    at: f64,
) -> sb_contracts::core::event_bus::ToolResultEvent {
    let mut made = event(CHAT, run, "dotnet_build", ids);
    made.timestamp = at;
    made
}

fn shown(pipeline: &LearningPipeline, run: Option<&str>, id: &str, at: f64) {
    pipeline.note_guidance_shown(&GuidanceShown {
        session_id: CHAT.into(),
        task_run_id: run.map(Into::into),
        instinct_ids: vec![id.into()],
        shown_at: Some(at),
        exposure_run_id: None,
    });
}

fn retire(storage: &LearningStorage, id: &str, at: f64) {
    retire_guidance(storage, id, "trigger too wide", "okan", None, Some(at)).unwrap();
}

fn credit_row(storage: &LearningStorage, id: &str) -> InstinctCreditRecord {
    let rows = credits(storage, id);
    assert_eq!(rows.len(), 1, "no credit row was written at all");
    rows.into_iter().next().unwrap()
}

fn entry(storage: &LearningStorage, id: &str) -> InstinctLedgerEntry {
    build_instinct_ledger(
        storage,
        id,
        LedgerOptions {
            run_limit: None,
            now: Some(T0 + 4.0 * HOUR),
        },
    )
    .unwrap()
    .unwrap()
}

fn setup(storage: &LearningStorage) -> LearningPipeline {
    pipeline_with(storage, test_config(), None)
}

mod the_exposure_time_comes_from_the_prompt_not_from_the_queue {
    use super::*;

    #[test]
    fn proof_a_run_shown_a_rule_before_its_retirement_is_not_reported_as_applying_it_afterwards() {
        with_world(|w| async move {
            let (s, p, id) = (
                w.storage.clone(),
                setup(&w.storage),
                "instinct_shown_before",
            );
            seeded(&s, id);
            shown(&p, Some("run-9a"), id, T0);
            let used = tool_event(Some("run-9a"), &[id], T0 + HOUR / 2.0);
            retire(&s, id, T0 + HOUR);
            handle(&p, used).await;
            settle(&p, CHAT, true, None, Some("run-9a"));

            assert_eq!(credit_row(&s, id).exposed_at, Some(T0));
            let entry = entry(&s, id);
            assert_eq!(entry.effect.runs_after_retirement, 0.0);
            assert_eq!(
                entry.effect.runs_settled_after_retirement_exposed_before,
                1.0
            );
            p.stop();
        });
    }

    #[test]
    fn proof_with_nobody_recording_the_exposure_the_events_own_time_is_used_never_the_processing_clock()
     {
        with_world(|w| async move {
            let (s, p, id) = (w.storage.clone(), setup(&w.storage), "instinct_event_time");
            seeded(&s, id);
            let used = tool_event(Some("run-9b"), &[id], T0 + HOUR / 2.0);
            retire(&s, id, T0 + HOUR);
            handle(&p, used).await;
            settle(&p, CHAT, false, None, Some("run-9b"));

            let row = credit_row(&s, id);
            assert_eq!(row.exposed_at, Some(T0 + HOUR / 2.0));
            assert!(
                row.timestamp > T0 + HOUR,
                "the settlement time should still be now"
            );
            assert_eq!(entry(&s, id).effect.runs_after_retirement, 0.0);
            p.stop();
        });
    }

    #[test]
    fn guard_a_run_genuinely_shown_the_rule_after_its_retirement_is_still_reported_as_a_leak() {
        with_world(|w| async move {
            let (s, p, id) = (w.storage.clone(), setup(&w.storage), "instinct_real_leak");
            seeded(&s, id);
            retire(&s, id, T0 + HOUR);
            shown(&p, Some("run-9c"), id, T0 + 2.0 * HOUR);
            handle(
                &p,
                tool_event(Some("run-9c"), &[id], T0 + 2.0 * HOUR + 60_000.0),
            )
            .await;
            settle(&p, CHAT, true, None, Some("run-9c"));

            assert_eq!(credit_row(&s, id).exposed_at, Some(T0 + 2.0 * HOUR));
            assert_eq!(entry(&s, id).effect.runs_after_retirement, 1.0);
            p.stop();
        });
    }

    #[test]
    fn proof_a_late_event_for_an_already_settled_run_is_dated_by_the_event_not_by_when_it_was_processed()
     {
        with_world(|w| async move {
            let (s, p, id) = (w.storage.clone(), setup(&w.storage), "instinct_late_event");
            seeded(&s, id);
            settle(&p, CHAT, true, None, Some("run-9d"));
            retire(&s, id, T0 + HOUR);
            handle(&p, tool_event(Some("run-9d"), &[id], T0 + HOUR / 2.0)).await;

            assert_eq!(credit_row(&s, id).exposed_at, Some(T0 + HOUR / 2.0));
            assert_eq!(entry(&s, id).effect.runs_after_retirement, 0.0);
            p.stop();
        });
    }

    #[test]
    fn the_exposure_the_run_was_shown_is_the_earliest_one_and_a_later_event_does_not_move_it() {
        with_world(|w| async move {
            let (s, p, id) = (w.storage.clone(), setup(&w.storage), "instinct_earliest");
            seeded(&s, id);
            shown(&p, Some("run-9e"), id, T0);
            shown(&p, Some("run-9e"), id, T0 + HOUR);
            handle(&p, tool_event(Some("run-9e"), &[id], T0 + 2.0 * HOUR)).await;
            settle(&p, CHAT, true, None, Some("run-9e"));

            assert_eq!(credit_row(&s, id).exposed_at, Some(T0));
            p.stop();
        });
    }

    #[test]
    fn a_settled_runs_exposures_are_forgotten_so_the_next_run_on_the_chat_cannot_inherit_them() {
        with_world(|w| async move {
            let (s, p, id) = (
                w.storage.clone(),
                setup(&w.storage),
                "instinct_not_inherited",
            );
            seeded(&s, id);
            shown(&p, None, id, T0);
            handle(&p, tool_event(None, &[id], T0 + 60_000.0)).await;
            settle(&p, CHAT, true, None, None);
            assert_eq!(credit_row(&s, id).exposed_at, Some(T0));

            seeded(&s, "instinct_second_run");
            let both = [id, "instinct_second_run"];
            handle(&p, tool_event(None, &both, T0 + 3.0 * HOUR)).await;
            settle(&p, CHAT, true, None, None);

            let mut exposed: Vec<f64> = credits(&s, id)
                .iter()
                .map(|r| r.exposed_at.unwrap())
                .collect();
            exposed.sort_by(f64::total_cmp);
            assert_eq!(exposed, [T0, T0 + 3.0 * HOUR]);
            p.stop();
        });
    }
}

mod the_error_recovery_hooks_when_it_was_shown_is_the_same_fact {
    use super::*;

    #[test]
    fn guidance_shown_by_the_recovery_hooks_dates_the_tool_events_credit_too() {
        with_world(|w| async move {
            let (s, p, id) = (
                w.storage.clone(),
                setup(&w.storage),
                "instinct_recovery_shown",
            );
            seeded(&s, id);
            let hooks = hooks_over(&s, &p);
            hooks.enable();
            let context = context(
                "dotnet_build",
                "error CS0246: The type or namespace name could not be found",
                CHAT,
            );

            let before = date_now();
            let offer = hooks.on_before_error_analysis(&context).unwrap();
            let after = date_now();
            assert!(!offer.recovery_injection.to_string_lossy().is_empty());

            sleep(25.0).await;
            handle(&p, tool_event(None, &[id], date_now())).await;
            settle(&p, CHAT, true, None, None);

            let exposed = credit_row(&s, id).exposed_at.unwrap();
            assert!(exposed >= before && exposed <= after);
            p.stop();
        });
    }
}
