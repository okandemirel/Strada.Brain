//! `src/learning/pipeline/learning-queue.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn2_a;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use lrn2_a::*;
use sb_contracts::AppError;
use sb_learning::learning::pipeline::learning_queue::*;
use sb_rt::{Task, sleep, start};

type Order = Rc<RefCell<Vec<String>>>;

fn work(body: impl Future<Output = ()> + 'static) -> Work {
    Box::new(move || {
        start(async move {
            body.await;
            Ok(())
        })
    })
}

fn add(queue: &LearningQueue, body: impl Future<Output = ()> + 'static) {
    queue.enqueue(work(body), Default::default());
}

fn push(order: &Order, id: &str) {
    order.borrow_mut().push(id.to_owned());
}

/// Waits `delay` ms and records `id`.
fn delayed(id: &str, order: &Order, delay: f64) -> impl Future<Output = ()> + 'static {
    let (id, order) = (id.to_owned(), order.clone());
    async move {
        sleep(delay).await;
        order.borrow_mut().push(id);
    }
}

/// Enqueues a last item and waits for it.
async fn drain_signal(queue: &LearningQueue) {
    let done: Task<()> = Task::pending();
    let signal = done.clone();
    add(queue, async move { signal.settle(()) });
    done.await;
}

async fn shutdown(queue: &LearningQueue) {
    start(queue.shutdown(Default::default())).await;
}

fn with_queue<F, Fut>(options: LearningQueueOptions, test: F)
where
    F: FnOnce(LearningQueue) -> Fut + 'static,
    Fut: Future<Output = ()> + 'static,
{
    block_on(async move {
        let queue = LearningQueue::new(options);
        test(queue.clone()).await;
        shutdown(&queue).await;
    });
}

#[test]
fn enqueued_functions_execute_serially_second_waits_for_first_to_complete() {
    with_queue(Default::default(), |queue| async move {
        let order = Order::default();
        for (n, delay) in [(1, 30.0), (2, 10.0)] {
            let order = order.clone();
            add(&queue, async move {
                push(&order, &format!("start-{n}"));
                sleep(delay).await;
                push(&order, &format!("end-{n}"));
            });
        }
        drain_signal(&queue).await;
        assert_eq!(*order.borrow(), ["start-1", "end-1", "start-2", "end-2"]);
    });
}

#[test]
fn multiple_rapid_enqueues_process_in_fifo_order() {
    with_queue(Default::default(), |queue| async move {
        let order = Order::default();
        for id in ["a", "b", "c", "d", "e"] {
            add(&queue, delayed(id, &order, 5.0));
        }
        drain_signal(&queue).await;
        assert_eq!(*order.borrow(), ["a", "b", "c", "d", "e"]);
    });
}

#[test]
fn queue_size_bounded_at_max_queue_size_oldest_item_dropped_on_overflow() {
    let options = LearningQueueOptions {
        max_queue_size: Some(3.0),
        ..Default::default()
    };
    with_queue(options, |queue| async move {
        let order = Order::default();
        add(&queue, delayed("blocker", &order, 50.0));
        for id in ["item-1", "item-2", "item-3", "item-4"] {
            add(&queue, delayed(id, &order, 1.0));
        }
        sleep(200.0).await;
        assert_eq!(*order.borrow(), ["blocker", "item-2", "item-3", "item-4"]);
    });
}

#[test]
fn enqueue_after_shutdown_is_silently_ignored() {
    with_queue(Default::default(), |queue| async move {
        let order = Order::default();
        shutdown(&queue).await;
        add(&queue, delayed("should-not-run", &order, 0.0));
        sleep(20.0).await;
        assert!(order.borrow().is_empty());
    });
}

#[test]
fn shutdown_awaits_currently_processing_item_before_resolving() {
    with_queue(Default::default(), |queue| async move {
        let completed = Rc::new(Cell::new(false));
        let flag = completed.clone();
        add(&queue, async move {
            sleep(50.0).await;
            flag.set(true);
        });
        sleep(5.0).await;
        assert!(!completed.get());
        shutdown(&queue).await;
        assert!(completed.get());
    });
}

#[test]
fn shutdown_discards_remaining_queued_items_does_not_process_them() {
    with_queue(Default::default(), |queue| async move {
        let order = Order::default();
        add(&queue, delayed("blocker", &order, 50.0));
        add(&queue, delayed("discarded-1", &order, 1.0));
        add(&queue, delayed("discarded-2", &order, 1.0));
        sleep(5.0).await;
        shutdown(&queue).await;
        assert_eq!(*order.borrow(), ["blocker"]);
    });
}

#[test]
fn processing_error_is_caught_and_logged_queue_continues_with_next_item() {
    with_queue(Default::default(), |queue| async move {
        let order = Order::default();
        queue.enqueue(
            Box::new(|| start(async { Err(AppError::new("task-1 exploded")) })),
            Default::default(),
        );
        add(&queue, delayed("task-2-ok", &order, 0.0));
        add(&queue, delayed("task-3-ok", &order, 0.0));
        drain_signal(&queue).await;
        assert_eq!(*order.borrow(), ["task-2-ok", "task-3-ok"]);
    });
}

#[test]
fn empty_queue_does_not_spin_or_consume_cpu() {
    with_queue(Default::default(), |queue| async move {
        let started = sb_rt::date_now();
        sleep(50.0).await;
        assert!(sb_rt::date_now() - started < 200.0);

        let order = Order::default();
        add(&queue, delayed("after-idle", &order, 1.0));
        drain_signal(&queue).await;
        assert_eq!(*order.borrow(), ["after-idle"]);
    });
}
