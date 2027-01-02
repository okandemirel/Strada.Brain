//! `src/learning/pipeline/run-scoped-credit.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn3_hooks_support;
mod lrn3_queue_support;

use lrn3_hooks_support::*;
use lrn3_queue_support::*;
use sb_contracts::core::event_bus::ToolResultEvent;
use sb_contracts::learning::types::InstinctType;
use sb_learning::learning::pipeline::learning_pipeline::*;
use sb_learning::learning::pipeline::learning_queue::LearningQueue;
use sb_learning::learning::storage::learning_storage::{CreditSource, LearningStorage};

const CHAT: &str = "chat-shared";
const ERROR_OUTPUT: &str =
    "error CS0103: the name ValveScheduler does not exist in the current context";

fn seed_shaped(storage: &LearningStorage, id: &str) {
    store(
        storage,
        &instinct(&format!(
            r#""id":"{id}","name":"Seed-shaped","confidence":0.5,"triggerPattern":"Any tool""#
        )),
    );
}

fn setup(storage: &LearningStorage) -> LearningPipeline {
    pipeline_with(storage, test_config(), None)
}

fn used(run: &str, ids: &[&str]) -> ToolResultEvent {
    event(CHAT, Some(run), "shell", ids)
}

fn edit(run: &str, success: bool) -> ToolResultEvent {
    let mut made = event(CHAT, Some(run), "file_edit", &[]);
    made.input = input("file_path", "/src/Irrigation/Valve.cs").into();
    if success {
        made
    } else {
        failed(made, "build", ERROR_OUTPUT)
    }
}

fn counts(storage: &LearningStorage, id: &str) -> (f64, f64) {
    let stats = get(storage, id).stats;
    (stats.times_applied, stats.times_failed)
}

fn fixes(storage: &LearningStorage) -> usize {
    all(storage)
        .iter()
        .filter(|i| i.r#type == InstinctType::ErrorFix)
        .count()
}

mod run_scoped_instinct_credit {
    use super::*;

    #[test]
    fn two_runs_in_one_chat_settle_independently_each_on_its_own_verdict() {
        with_world(|w| async move {
            let (s, p) = (w.storage.clone(), setup(&w.storage));
            seed_shaped(&s, "instinct_run1");
            seed_shaped(&s, "instinct_run2");
            handle(&p, used("run-1", &["instinct_run1"])).await;
            handle(&p, used("run-2", &["instinct_run2"])).await;

            settle(&p, CHAT, true, None, Some("run-1"));
            settle(&p, CHAT, false, None, Some("run-2"));

            assert_eq!(counts(&s, "instinct_run1"), (1.0, 0.0));
            assert_eq!(counts(&s, "instinct_run2"), (0.0, 1.0));
            p.stop();
        });
    }

    #[test]
    fn the_first_siblings_teardown_does_not_delete_the_others_pending_credit() {
        with_world(|w| async move {
            let (s, p, id) = (w.storage.clone(), setup(&w.storage), "instinct_survivor");
            seed_shaped(&s, id);
            handle(&p, used("run-2", &[id])).await;
            settle(&p, CHAT, true, None, Some("run-1"));
            assert_eq!(counts(&s, id).0, 0.0, "settled by a sibling's teardown");

            settle(&p, CHAT, false, None, Some("run-2"));
            assert_eq!(counts(&s, id).1, 1.0);
            p.stop();
        });
    }

    #[test]
    fn the_credit_ledger_row_names_the_run_that_settled_it() {
        with_world(|w| async move {
            let (s, p, id) = (w.storage.clone(), setup(&w.storage), "instinct_ledger");
            seed_shaped(&s, id);
            handle(&p, used("run-7", &[id])).await;
            settle(&p, CHAT, true, None, Some("run-7"));

            let rows = credits(&s, id);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].session_id, CHAT);
            assert_eq!(rows[0].task_run_id.as_deref(), Some("run-7"));
            assert_eq!(rows[0].source, CreditSource::Terminal);
            p.stop();
        });
    }

    #[test]
    fn a_failure_in_one_run_is_not_repaired_by_a_success_in_its_sibling() {
        with_world(|w| async move {
            let (s, p) = (w.storage.clone(), setup(&w.storage));
            let before = fixes(&s);
            handle(&p, edit("run-1", false)).await;
            handle(&p, edit("run-2", true)).await;
            assert_eq!(fixes(&s), before);
            p.stop();
        });
    }

    #[test]
    fn guard_a_repair_inside_one_run_still_links() {
        with_world(|w| async move {
            let (s, p) = (w.storage.clone(), setup(&w.storage));
            let before = fixes(&s);
            handle(&p, edit("run-1", false)).await;
            handle(&p, edit("run-1", true)).await;
            assert!(fixes(&s) > before);
            p.stop();
        });
    }

    #[test]
    fn guard_without_a_run_identity_the_chat_is_still_the_scope_unchanged_behaviour() {
        with_world(|w| async move {
            let (s, p, id) = (w.storage.clone(), setup(&w.storage), "instinct_legacy_key");
            seed_shaped(&s, id);
            let plain = || event(CHAT, None, "shell", &[id]);
            handle(&p, plain()).await;
            handle(&p, plain()).await;
            settle(&p, CHAT, true, None, None);
            handle(&p, plain()).await;
            settle(&p, CHAT, true, None, None);
            assert_eq!(counts(&s, id).0, 2.0);
            p.stop();
        });
    }

    #[test]
    fn terminal_settlement_waits_behind_the_tool_events_it_is_meant_to_judge() {
        with_world(|w| async move {
            let (s, p, id) = (w.storage.clone(), setup(&w.storage), "instinct_ordering");
            seed_shaped(&s, id);
            let queue = LearningQueue::default();
            plain_barrier(&p, &queue);

            enqueue_event(&queue, &p, used("run-1", &[id]));
            settle(&p, CHAT, false, None, Some("run-1"));

            drain_signal(&queue).await;
            shutdown(&queue).await;

            assert_eq!(counts(&s, id), (0.0, 1.0));
            let rows = credits(&s, id);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].task_run_id.as_deref(), Some("run-1"));
            assert!(!rows[0].success);
            p.stop();
        });
    }

    #[test]
    fn teardown_does_not_evict_a_repair_the_runs_own_queued_events_were_about_to_link() {
        with_world(|w| async move {
            let (s, p) = (w.storage.clone(), setup(&w.storage));
            let before = fixes(&s);
            let queue = LearningQueue::default();
            plain_barrier(&p, &queue);

            enqueue_event(&queue, &p, edit("run-1", false));
            enqueue_event(&queue, &p, edit("run-1", true));
            settle(&p, CHAT, true, None, Some("run-1"));

            drain_signal(&queue).await;
            shutdown(&queue).await;
            assert!(fixes(&s) > before);
            p.stop();
        });
    }

    #[test]
    fn an_event_that_lands_after_teardown_is_settled_on_its_own_runs_verdict_once() {
        with_world(|w| async move {
            let (s, p, id) = (w.storage.clone(), setup(&w.storage), "instinct_late");
            seed_shaped(&s, id);
            settle(&p, CHAT, false, None, Some("run-1"));
            handle(&p, used("run-1", &[id])).await;
            assert_eq!(counts(&s, id), (0.0, 1.0));

            handle(&p, used("run-2", &[id])).await;
            settle(&p, CHAT, true, None, Some("run-2"));

            let rows = credits(&s, id);
            let of = |run: &str| {
                rows.iter()
                    .filter(|r| r.task_run_id.as_deref() == Some(run))
                    .collect::<Vec<_>>()
            };
            assert_eq!(of("run-1").len(), 1);
            assert!(!of("run-1")[0].success);
            assert_eq!(of("run-2").len(), 1);
            assert!(of("run-2")[0].success);
            p.stop();
        });
    }

    #[test]
    fn a_second_late_event_for_a_settled_run_does_not_settle_it_twice() {
        with_world(|w| async move {
            let (s, p, id) = (w.storage.clone(), setup(&w.storage), "instinct_twice");
            seed_shaped(&s, id);
            settle(&p, CHAT, false, None, Some("run-1"));
            handle(&p, used("run-1", &[id])).await;
            handle(&p, event(CHAT, Some("run-1"), "file_read", &[id])).await;

            assert_eq!(counts(&s, id).1, 1.0);
            assert_eq!(credits(&s, id).len(), 1);
            p.stop();
        });
    }

    #[test]
    fn guard_a_run_whose_events_all_arrive_in_time_is_unaffected_by_the_retention() {
        with_world(|w| async move {
            let (s, p, id) = (w.storage.clone(), setup(&w.storage), "instinct_intime");
            seed_shaped(&s, id);
            handle(&p, used("run-1", &[id])).await;
            settle(&p, CHAT, true, None, Some("run-1"));

            assert_eq!(counts(&s, id), (1.0, 0.0));
            assert_eq!(credits(&s, id).len(), 1);
            p.stop();
        });
    }
}
