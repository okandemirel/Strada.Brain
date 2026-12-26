//! `src/learning/pipeline/lifecycle-settlement.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn3_hooks_support;
mod lrn3_queue_support;

use std::cell::{Cell, RefCell};
use std::future::{Future, pending};
use std::rc::Rc;

use lrn3_hooks_support::*;
use lrn3_queue_support::*;
use sb_contracts::core::event_bus::ToolResultEvent;
use sb_learning::learning::pipeline::learning_pipeline::*;
use sb_learning::learning::pipeline::learning_queue::{LearningQueue, LearningQueueOptions};
use sb_learning::learning::storage::learning_storage::{CreditSource, LearningStorage};
use sb_rt::{sleep, yield_now};

const CHAT: &str = "chat-pressure";

type Order = Rc<RefCell<Vec<String>>>;

fn bounded(max: f64, max_durable: Option<f64>) -> LearningQueue {
    LearningQueue::new(LearningQueueOptions {
        max_queue_size: Some(max),
        max_durable_queue_size: max_durable,
    })
}

fn note(order: &Order, id: &str) -> impl Future<Output = ()> + 'static {
    let (order, id) = (order.clone(), id.to_owned());
    async move { order.borrow_mut().push(id) }
}

fn blocker(order: &Order, delay: f64) -> impl Future<Output = ()> + 'static {
    let order = order.clone();
    async move {
        sleep(delay).await;
        order.borrow_mut().push("blocker".to_owned());
    }
}

fn run_queue_case<F, Fut>(queue: fn() -> LearningQueue, case: F)
where
    F: FnOnce(LearningQueue) -> Fut + 'static,
    Fut: Future<Output = ()> + 'static,
{
    sb_rt::run(async move {
        let queue = queue();
        case(queue.clone()).await;
        shutdown(&queue).await;
    })
    .unwrap();
}

mod learning_queue_lifecycle_work_is_non_droppable {
    use super::*;

    #[test]
    fn proof_a_durable_item_is_not_evicted_when_the_queue_overflows() {
        run_queue_case(
            || bounded(3.0, None),
            |queue| async move {
                let order = Order::default();
                add(&queue, blocker(&order, 40.0));
                add_durable(&queue, note(&order, "settlement"));
                for i in 1..=5 {
                    add(&queue, note(&order, &format!("observation-{i}")));
                }
                sleep(200.0).await;

                let order = order.borrow();
                assert!(order.iter().any(|o| o == "settlement"));
                assert!(
                    order
                        .iter()
                        .filter(|o| o.starts_with("observation"))
                        .count()
                        < 5
                );
            },
        );
    }

    #[test]
    fn proof_shutdown_drains_a_queued_durable_item_instead_of_discarding_it() {
        run_queue_case(LearningQueue::default, |queue| async move {
            let order = Order::default();
            add(&queue, blocker(&order, 40.0));
            add(&queue, note(&order, "observation"));
            add_durable(&queue, note(&order, "settlement"));
            sleep(5.0).await;
            shutdown(&queue).await;

            assert_eq!(*order.borrow(), ["blocker", "observation", "settlement"]);
        });
    }

    #[test]
    fn guard_observations_are_still_droppable_and_still_bounded() {
        run_queue_case(
            || bounded(2.0, None),
            |queue| async move {
                let order = Order::default();
                add(&queue, blocker(&order, 40.0));
                for i in 1..=4 {
                    add(&queue, note(&order, &format!("observation-{i}")));
                }
                sleep(200.0).await;
                assert_eq!(
                    *order.borrow(),
                    ["blocker", "observation-3", "observation-4"]
                );
            },
        );
    }

    #[test]
    fn guard_shutdown_still_discards_trailing_observations_once_nothing_durable_is_left() {
        run_queue_case(LearningQueue::default, |queue| async move {
            let order = Order::default();
            add(&queue, blocker(&order, 40.0));
            add(&queue, note(&order, "discarded-1"));
            add(&queue, note(&order, "discarded-2"));
            sleep(5.0).await;
            shutdown(&queue).await;
            assert_eq!(*order.borrow(), ["blocker"]);
        });
    }
}

mod every_run_settles_exactly_once_under_pressure_and_at_shutdown {
    use super::*;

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

    fn used(run: &str, id: &str) -> ToolResultEvent {
        event(CHAT, Some(run), "shell", &[id])
    }

    fn bury(queue: &LearningQueue) {
        for _ in 0..6 {
            add(queue, async { yield_now().await });
        }
    }

    #[test]
    fn proof_a_run_under_queue_pressure_still_gets_its_terminal_credit_exactly_once() {
        with_world(|w| async move {
            let (s, p, id) = (w.storage.clone(), setup(&w.storage), "instinct_pressure");
            seed_shaped(&s, id);
            let queue = bounded(3.0, None);
            wire(&p, &queue);

            add(&queue, async { sleep(40.0).await });
            handle(&p, used("run-1", id)).await;
            settle(&p, CHAT, false, None, Some("run-1"));
            bury(&queue);
            sleep(250.0).await;
            shutdown(&queue).await;

            let rows = credits(&s, id);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].task_run_id.as_deref(), Some("run-1"));
            assert!(!rows[0].success);
            assert_eq!(rows[0].source, CreditSource::Terminal);
            assert_eq!(get(&s, id).stats.times_failed, 1.0);
            p.stop();
        });
    }

    #[test]
    fn proof_a_settlement_still_queued_when_the_daemon_shuts_down_is_drained_not_discarded() {
        with_world(|w| async move {
            let (s, p, id) = (w.storage.clone(), setup(&w.storage), "instinct_shutdown");
            seed_shaped(&s, id);
            let queue = LearningQueue::default();
            wire(&p, &queue);

            add(&queue, async { sleep(40.0).await });
            handle(&p, used("run-2", id)).await;
            settle(&p, CHAT, true, None, Some("run-2"));
            sleep(5.0).await;
            shutdown(&queue).await;

            let rows = credits(&s, id);
            assert_eq!(rows.len(), 1);
            assert!(rows[0].success);
            assert_eq!(get(&s, id).stats.times_applied, 1.0);
            p.stop();
        });
    }

    #[test]
    fn r12_7_a_settlement_the_queue_refuses_at_its_durable_bound_is_still_recorded_exactly_once() {
        with_world(|w| async move {
            let (s, p) = (w.storage.clone(), setup(&w.storage));
            let (first, refused) = ("instinct_bound_first", "instinct_bound_refused");
            seed_shaped(&s, first);
            seed_shaped(&s, refused);
            let queue = bounded(4.0, Some(1.0));
            wire(&p, &queue);
            add(&queue, async { sleep(60.0).await });

            handle(&p, used("run-bound-1", first)).await;
            handle(&p, used("run-bound-2", refused)).await;
            settle(&p, CHAT, true, None, Some("run-bound-1"));
            settle(&p, CHAT, false, None, Some("run-bound-2"));

            let early = credits(&s, refused);
            assert_eq!(early.len(), 1);
            assert_eq!(early[0].task_run_id.as_deref(), Some("run-bound-2"));
            assert!(!early[0].success);
            assert!(credits(&s, first).is_empty());

            sleep(120.0).await;
            shutdown(&queue).await;
            assert_eq!(credits(&s, first).len(), 1);
            assert_eq!(credits(&s, refused).len(), 1);
            assert_eq!(get(&s, refused).stats.times_failed, 1.0);
            assert_eq!(get(&s, first).stats.times_applied, 1.0);
            p.stop();
        });
    }

    #[test]
    fn r12_7_a_barrier_that_refuses_and_runs_no_fallback_still_does_not_cost_the_run_its_settlement()
     {
        with_world(|w| async move {
            let (s, p, id) = (
                w.storage.clone(),
                setup(&w.storage),
                "instinct_refusing_barrier",
            );
            seed_shaped(&s, id);
            let refusals = Rc::new(Cell::new(0));
            let counted = refusals.clone();
            p.set_settlement_barrier(Rc::new(move |_, _| {
                counted.set(counted.get() + 1);
                Ok(Some(false))
            }));

            handle(&p, used("run-refuse", id)).await;
            settle(&p, CHAT, true, None, Some("run-refuse"));

            assert_eq!(refusals.get(), 1);
            let rows = credits(&s, id);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].task_run_id.as_deref(), Some("run-refuse"));
            assert_eq!(rows[0].source, CreditSource::Terminal);
            p.stop();
        });
    }

    #[test]
    fn guard_a_barrier_that_takes_the_work_returning_nothing_settles_once_not_twice() {
        with_world(|w| async move {
            let (s, p, id) = (
                w.storage.clone(),
                setup(&w.storage),
                "instinct_legacy_barrier",
            );
            seed_shaped(&s, id);
            type Held = Box<dyn FnOnce() -> Result<(), sb_contracts::AppError>>;
            let taken: Rc<RefCell<Vec<Held>>> = Rc::default();
            let held = taken.clone();
            p.set_settlement_barrier(Rc::new(move |task, _| {
                held.borrow_mut().push(task);
                Ok(None)
            }));

            handle(&p, used("run-legacy", id)).await;
            settle(&p, CHAT, true, None, Some("run-legacy"));

            assert!(credits(&s, id).is_empty(), "the barrier was bypassed");
            let task = taken.borrow_mut().remove(0);
            task().unwrap();
            assert_eq!(credits(&s, id).len(), 1);
            p.stop();
        });
    }

    #[test]
    fn r12_8_a_settlement_the_shutdown_drain_cannot_reach_is_settled_by_its_fallback_not_lost() {
        with_world(|w| async move {
            let (s, p, id) = (
                w.storage.clone(),
                setup(&w.storage),
                "instinct_drain_budget",
            );
            seed_shaped(&s, id);
            let queue = LearningQueue::default();
            wire(&p, &queue);

            add(&queue, pending::<()>());
            handle(&p, used("run-drain", id)).await;
            settle(&p, CHAT, true, None, Some("run-drain"));
            sleep(5.0).await;
            let report = shutdown_within(&queue, 120.0).await;

            assert_eq!(report.durable_abandoned, 1.0);
            assert!(report.abandoned[0].contains("run-drain"));
            assert_eq!(report.abandoned_without_fallback, 0.0);
            let rows = credits(&s, id);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].task_run_id.as_deref(), Some("run-drain"));
            assert!(rows[0].success);
            p.stop();
        });
    }

    #[test]
    fn a_late_event_after_a_pressured_settlement_is_judged_by_that_runs_retained_verdict() {
        with_world(|w| async move {
            let (s, p) = (w.storage.clone(), setup(&w.storage));
            seed_shaped(&s, "instinct_early");
            seed_shaped(&s, "instinct_late");
            let queue = bounded(3.0, None);
            wire(&p, &queue);

            add(&queue, async { sleep(40.0).await });
            handle(&p, used("run-3", "instinct_early")).await;
            settle(&p, CHAT, false, None, Some("run-3"));
            bury(&queue);
            sleep(250.0).await;

            handle(&p, used("run-3", "instinct_late")).await;
            shutdown(&queue).await;

            assert_eq!(get(&s, "instinct_late").stats.times_failed, 1.0);
            let rows = credits(&s, "instinct_late");
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].task_run_id.as_deref(), Some("run-3"));
            p.stop();
        });
    }

    #[test]
    fn r11_8_the_credit_row_records_when_the_run_was_shown_the_rule_not_only_when_it_settled() {
        with_world(|w| async move {
            let (s, p, id) = (
                w.storage.clone(),
                setup(&w.storage),
                "instinct_exposure_time",
            );
            seed_shaped(&s, id);
            let queue = LearningQueue::default();
            wire(&p, &queue);

            handle(&p, used("run-5", id)).await;
            add(&queue, async { sleep(40.0).await });
            settle(&p, CHAT, true, None, Some("run-5"));
            shutdown(&queue).await;

            let row = credits(&s, id).remove(0);
            assert!(row.exposed_at.unwrap() < row.timestamp);
            p.stop();
        });
    }

    #[test]
    fn guard_the_settlement_still_runs_behind_its_own_runs_queued_tool_events() {
        with_world(|w| async move {
            let (s, p, id) = (w.storage.clone(), setup(&w.storage), "instinct_order_guard");
            seed_shaped(&s, id);
            let queue = LearningQueue::default();
            wire(&p, &queue);

            enqueue_event(&queue, &p, used("run-4", id));
            settle(&p, CHAT, false, None, Some("run-4"));
            shutdown(&queue).await;

            let rows = credits(&s, id);
            assert_eq!(rows.len(), 1);
            assert!(!rows[0].success);
            assert_eq!(rows[0].source, CreditSource::Terminal);
            p.stop();
        });
    }
}
