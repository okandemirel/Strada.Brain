//! `src/learning/pipeline/learning-queue-bounds.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn2_a;

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use lrn2_a::*;
use sb_learning::learning::pipeline::learning_queue::*;
use sb_rt::{Task, sleep, start};

type Names = Rc<RefCell<Vec<String>>>;

fn work(body: impl Future<Output = ()> + 'static) -> Work {
    Box::new(move || {
        start(async move {
            body.await;
            Ok(())
        })
    })
}

/// Work that records `name`.
fn record(names: &Names, name: &str) -> Work {
    let (names, name) = (names.clone(), name.to_owned());
    work(async move { names.borrow_mut().push(name) })
}

fn add(queue: &LearningQueue, work: Work) -> bool {
    queue.enqueue(work, Default::default())
}

fn durable(label: &str, abandoned: Option<&Names>) -> EnqueueOptions {
    let fallback = abandoned.map(|names| {
        let (names, label) = (names.clone(), label.to_owned());
        Box::new(move || {
            names.borrow_mut().push(label);
            Ok(())
        }) as Fallback
    });
    EnqueueOptions {
        durable: true,
        label: Some(label.to_owned()),
        on_abandoned: fallback,
    }
}

/// A gate the test opens by hand, and the work that waits at it.
fn blocker(queue: &LearningQueue, ran: &Names) -> Task<()> {
    let gate: Task<()> = Task::pending();
    let (wait, ran) = (gate.clone(), ran.clone());
    add(
        queue,
        work(async move {
            wait.await;
            ran.borrow_mut().push("blocker".to_owned());
        }),
    );
    gate
}

async fn shutdown(queue: &LearningQueue, options: ShutdownOptions) -> ShutdownReport {
    start(queue.shutdown(options)).await
}

fn with_queue<F, Fut>(max_queue_size: Option<f64>, test: F)
where
    F: FnOnce(LearningQueue) -> Fut + 'static,
    Fut: Future<Output = ()> + 'static,
{
    block_on(async move {
        let queue = LearningQueue::new(LearningQueueOptions {
            max_queue_size,
            ..Default::default()
        });
        test(queue.clone()).await;
        shutdown(&queue, Default::default()).await;
    });
}

#[test]
fn proof_a_queue_configured_for_two_does_not_hold_a_hundred_pending_settlements() {
    with_queue(Some(2.0), |queue| async move {
        let ran = Names::default();
        let fallback = Names::default();
        let gate = blocker(&queue, &ran);

        let mut refused = 0;
        for i in 0..100 {
            let name = format!("settlement-{i}");
            if !queue.enqueue(record(&ran, &name), durable(&name, Some(&fallback))) {
                refused += 1;
            }
        }

        assert!(queue.stats().durable_queued <= 2.0);
        assert_eq!(refused, 98);
        assert_eq!(fallback.borrow().len(), 98);

        gate.settle(());
        shutdown(&queue, Default::default()).await;

        let queued: Vec<String> = ran
            .borrow()
            .iter()
            .filter(|r| r.starts_with("settlement"))
            .cloned()
            .collect();
        assert_eq!(queued.len(), 2);
        assert!(!queued.iter().any(|id| fallback.borrow().contains(id)));
        let all: HashSet<String> = fallback.borrow().iter().cloned().chain(queued).collect();
        assert_eq!(all.len(), 100);
    });
}

#[test]
fn a_refused_settlement_with_no_fallback_is_counted_and_named_never_silently_lost() {
    with_queue(Some(1.0), |queue| async move {
        let ran = Names::default();
        let gate = blocker(&queue, &ran);

        assert!(queue.enqueue(work(async {}), durable("kept", None)));
        assert!(!queue.enqueue(work(async {}), durable("refused-without-a-fallback", None)));

        let stats = queue.stats();
        assert_eq!(stats.durable_refused, 1.0);
        assert_eq!(stats.durable_refused_without_fallback, 1.0);

        gate.settle(());
    });
}

#[test]
fn guard_observations_stay_droppable_and_the_total_bound_still_holds() {
    with_queue(Some(2.0), |queue| async move {
        let ran = Names::default();
        let gate = blocker(&queue, &ran);

        for i in 1..=6 {
            add(&queue, record(&ran, &format!("observation-{i}")));
        }
        assert_eq!(queue.stats().queued, 2.0);

        gate.settle(());
        sleep(50.0).await;
        assert_eq!(*ran.borrow(), ["blocker", "observation-5", "observation-6"]);
    });
}

#[test]
fn guard_a_durable_item_is_still_preferred_over_an_observation_at_the_bound() {
    with_queue(Some(2.0), |queue| async move {
        let ran = Names::default();
        let gate = blocker(&queue, &ran);

        queue.enqueue(record(&ran, "settlement"), durable("settlement", None));
        for i in 1..=4 {
            add(&queue, record(&ran, &format!("observation-{i}")));
        }

        gate.settle(());
        shutdown(&queue, Default::default()).await;
        assert!(ran.borrow().iter().any(|r| r == "settlement"));
        let observations = ran
            .borrow()
            .iter()
            .filter(|r| r.starts_with("observation"))
            .count();
        assert!(observations < 4);
    });
}

/// A durable item that enqueues another when it runs.
fn spawn(queue: LearningQueue, spawned: Rc<Cell<u32>>, abandoned: Names) {
    spawned.set(spawned.get() + 1);
    let name = format!("follow-up-{}", spawned.get());
    let options = durable(&name, Some(&abandoned));
    let again = queue.clone();
    queue.enqueue(
        work(async move {
            spawn(again, spawned, abandoned);
            sleep(1.0).await;
        }),
        options,
    );
}

#[test]
fn proof_shutdown_returns_even_while_draining_work_keeps_enqueueing_more_durable_work() {
    with_queue(None, |queue| async move {
        let abandoned = Names::default();
        spawn(queue.clone(), Rc::default(), abandoned.clone());

        sleep(10.0).await;
        let started = sb_rt::date_now();
        let report = shutdown(
            &queue,
            ShutdownOptions {
                deadline_ms: Some(150.0),
                ..Default::default()
            },
        )
        .await;
        let elapsed = sb_rt::date_now() - started;

        assert!(elapsed < 2000.0, "{elapsed}");
        assert!(report.durable_abandoned > 0.0);
        assert_eq!(report.abandoned.len() as f64, report.durable_abandoned);
        assert_eq!(abandoned.borrow().len() as f64, report.durable_abandoned);
        assert!(report.abandoned[0].contains("follow-up-"));
    });
}

#[test]
fn proof_a_single_durable_item_that_never_settles_cannot_hold_shutdown_open_for_ever() {
    with_queue(None, |queue| async move {
        let abandoned = Names::default();
        queue.enqueue(
            work(async { Task::<()>::pending().await }),
            durable("hung-settlement", None),
        );
        queue.enqueue(work(async {}), durable("behind-the-hang", Some(&abandoned)));

        sleep(10.0).await;
        let report = shutdown(
            &queue,
            ShutdownOptions {
                deadline_ms: Some(120.0),
                ..Default::default()
            },
        )
        .await;

        assert!(report.abandoned.iter().any(|a| a == "behind-the-hang"));
        assert_eq!(*abandoned.borrow(), ["behind-the-hang"]);
    });
}

#[test]
fn proof_the_drain_stops_at_its_item_budget_too_and_hands_the_rest_to_their_fallbacks() {
    with_queue(None, |queue| async move {
        let ran = Names::default();
        let abandoned = Names::default();
        let gate = blocker(&queue, &Names::default());
        for i in 1..=10 {
            let name = format!("settlement-{i}");
            queue.enqueue(record(&ran, &name), durable(&name, Some(&abandoned)));
        }

        gate.settle(());
        let report = shutdown(
            &queue,
            ShutdownOptions {
                max_items: Some(3.0),
                ..Default::default()
            },
        )
        .await;

        assert_eq!(
            *ran.borrow(),
            ["settlement-1", "settlement-2", "settlement-3"]
        );
        assert_eq!(report.durable_abandoned, 7.0);
        let rest: Vec<String> = (4..=10).map(|n| format!("settlement-{n}")).collect();
        assert_eq!(report.abandoned, rest);
        assert_eq!(abandoned.borrow().len(), 7);
        assert_eq!(report.abandoned_without_fallback, 0.0);
    });
}

#[test]
fn guard_an_ordinary_drain_still_runs_every_durable_item_queued_in_order() {
    with_queue(None, |queue| async move {
        let ran = Names::default();
        let abandoned = Names::default();

        let names = ran.clone();
        add(
            &queue,
            work(async move {
                sleep(20.0).await;
                names.borrow_mut().push("blocker".to_owned());
            }),
        );
        add(&queue, record(&ran, "observation"));
        queue.enqueue(
            record(&ran, "settlement"),
            durable("settlement", Some(&abandoned)),
        );

        sleep(5.0).await;
        let report = shutdown(&queue, Default::default()).await;

        assert_eq!(*ran.borrow(), ["blocker", "observation", "settlement"]);
        assert_eq!(report.durable_abandoned, 0.0);
        assert!(abandoned.borrow().is_empty());
    });
}
