//! `channels/message-queue.test.ts`.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use common::{advance, error, run_virtual};
use sb_channels::channels::message_queue::{MessageQueue, MessageQueueOptions, QueueOrdering};
use sb_contracts::{AppError, LocalFuture};
use sb_rt::{date_now, sleep, start};

type Queue = MessageQueue<String, ()>;
type Process = Rc<dyn Fn(String) -> LocalFuture<'static, Result<(), AppError>>>;
type Log = Rc<RefCell<Vec<String>>>;

/// `processItem`: `act` answers at once.
fn process(act: impl Fn(&str) -> Result<(), AppError> + 'static) -> Process {
    let act = Rc::new(act);
    Rc::new(move |item: String| {
        let act = act.clone();
        Box::pin(async move { act(&item) })
    })
}

fn failing(message: &'static str) -> Process {
    process(move |_| Err(error(message)))
}

/// `makeOpts()`.
fn options() -> MessageQueueOptions<String, ()> {
    MessageQueueOptions {
        max_retries: 3.0,
        base_delay_ms: 100.0,
        max_delay_ms: None,
        batch_size: 5.0,
        timeout_ms: None,
        ordering: QueueOrdering::Fifo,
        jitter: false,
        skip_backed_off: false,
        rate_limit_backoff_ms: 500.0,
        process_item: process(|_| Ok(())),
        is_rate_limit_error: Rc::new(|_| false),
        extract_retry_after: Rc::new(|_| None),
        is_connected: None,
        random: Rc::new(sb_channels::channels::message_queue::math_random),
    }
}

fn queue(process_item: Process) -> Queue {
    MessageQueue::new(MessageQueueOptions {
        process_item,
        ..options()
    })
}

/// Keeps what was processed.
fn keeping(log: &Log) -> Process {
    let log = log.clone();
    process(move |item| {
        log.borrow_mut().push(item.to_owned());
        Ok(())
    })
}

fn items(q: &Queue) -> Vec<String> {
    q.entries().iter().map(|e| e.item.clone()).collect()
}

fn add(q: &Queue, item: &str, priority: f64) -> sb_rt::Task<Result<(), AppError>> {
    q.enqueue(item.to_owned(), priority)
}

async fn run_all_timers() {
    advance(600_000.0).await;
}

async fn rejects(promise: sb_rt::Task<Result<(), AppError>>, with: &str) {
    let message = promise.await.unwrap_err().message;
    assert!(message.contains(with), "{message}");
}

#[test]
fn processes_items_in_enqueue_order() {
    run_virtual(async {
        let order = Log::default();
        let q = queue(keeping(&order));
        for item in ["A", "B", "C"] {
            let _ = add(&q, item, 0.0);
        }
        q.process_queue().await;
        assert_eq!(*order.borrow(), ["A", "B", "C"]);
    });
}

/// A `processItem` that puts "A-retry" at the head while "B" is being sent.
fn requeue_during_b(max_retries: f64, fails: bool) -> (Queue, Log, Rc<Cell<u64>>) {
    let sent = Log::default();
    let requeued = Rc::new(Cell::new(0));
    let held: Rc<RefCell<Option<Queue>>> = Rc::default();
    let (kept, id, inner) = (sent.clone(), requeued.clone(), held.clone());
    let q = MessageQueue::new(MessageQueueOptions {
        max_retries,
        process_item: process(move |item| {
            kept.borrow_mut().push(item.to_owned());
            if item == "B" {
                let q = inner.borrow().clone().unwrap();
                id.set(q.unshift("A-retry".to_owned(), 1.0));
                if fails {
                    return Err(error("send failed"));
                }
            }
            Ok(())
        }),
        ..options()
    });
    held.replace(Some(q.clone()));
    (q, sent, requeued)
}

#[test]
fn removes_the_entry_it_actually_sent_not_whatever_is_at_the_head() {
    run_virtual(async {
        let (q, sent, requeued) = requeue_during_b(3.0, false);
        let _ = add(&q, "B", 0.0);
        q.process_queue().await;
        // The re-queued entry was never sent, so it survives.
        assert!(q.entries().iter().any(|e| e.id == requeued.get()));
        assert!(!items(&q).contains(&"B".to_owned()));
        assert_eq!(sent.borrow().iter().filter(|s| *s == "B").count(), 1);
    });
}

#[test]
fn removes_the_correct_entry_when_the_send_fails_and_exhausts_retries() {
    run_virtual(async {
        let (q, _sent, requeued) = requeue_during_b(1.0, true);
        let _ = add(&q, "B", 0.0);
        q.process_queue().await;
        assert!(q.entries().iter().any(|e| e.id == requeued.get()));
        assert!(!items(&q).contains(&"B".to_owned()));
    });
}

#[test]
fn sorts_lower_priority_number_items_before_higher() {
    run_virtual(async {
        let order = Log::default();
        let q = MessageQueue::new(MessageQueueOptions {
            ordering: QueueOrdering::Priority,
            skip_backed_off: true,
            process_item: keeping(&order),
            ..options()
        });
        let _ = add(&q, "10", 10.0);
        let _ = add(&q, "1", 1.0);
        let _ = add(&q, "5", 5.0);
        q.process_queue().await;
        assert_eq!(*order.borrow(), ["1", "5", "10"]);
    });
}

#[test]
fn rejects_items_whose_enqueued_at_exceeds_timeout_ms() {
    run_virtual(async {
        let q = MessageQueue::new(MessageQueueOptions {
            timeout_ms: Some(30_000.0),
            ..options()
        });
        let p = add(&q, "stale", 0.0);
        q.entries()[0].enqueued_at.set(date_now() - 31_000.0);
        q.process_queue().await;
        rejects(p, "timed out").await;
        assert_eq!(q.size(), 0);
    });
}

#[test]
fn keeps_items_whose_enqueued_at_is_within_timeout_ms() {
    run_virtual(async {
        let processed = Log::default();
        let q = MessageQueue::new(MessageQueueOptions {
            timeout_ms: Some(30_000.0),
            process_item: keeping(&processed),
            ..options()
        });
        let _ = add(&q, "fresh", 0.0);
        q.process_queue().await;
        assert_eq!(*processed.borrow(), ["fresh"]);
    });
}

/// A `processItem` that always fails, and the count of its calls.
fn counted_failure(message: &'static str) -> (Rc<Cell<u32>>, Process) {
    let calls = Rc::new(Cell::new(0));
    let count = calls.clone();
    let fail = process(move |_| {
        count.set(count.get() + 1);
        Err(error(message))
    });
    (calls, fail)
}

#[test]
fn increments_retries_and_re_enqueues_via_timer_on_transient_failure() {
    run_virtual(async {
        let (calls, fail) = counted_failure("transient");
        let q = MessageQueue::new(MessageQueueOptions {
            base_delay_ms: 1000.0,
            process_item: fail,
            ..options()
        });
        let _ = add(&q, "item", 0.0);
        q.process_queue().await;
        assert_eq!(calls.get(), 1);
        assert_eq!(q.retry_timer_count(), 1);
        assert_eq!(q.size(), 1);
        assert_eq!(q.entries()[0].retries.get(), 1.0);
        assert!(q.entries()[0].retry_after.get().unwrap() > date_now());
        sleep(1000.0).await;
        common::drain().await;
        assert_eq!(calls.get(), 2);
    });
}

/// Fails "A" once and keeps what it sent.
fn failing_a_once(sent: &Log) -> Process {
    let fail = Cell::new(true);
    let sent = sent.clone();
    process(move |item| {
        if item == "A" && fail.replace(false) {
            return Err(error("transient"));
        }
        sent.borrow_mut().push(item.to_owned());
        Ok(())
    })
}

#[test]
fn a_transient_failure_at_the_head_ends_the_pass_b_does_not_overtake_a_audit_12f5_d62() {
    run_virtual(async {
        let sent = Log::default();
        let q = MessageQueue::new(MessageQueueOptions {
            base_delay_ms: 1000.0,
            process_item: failing_a_once(&sent),
            ..options()
        });
        let _ = add(&q, "A", 0.0);
        let _ = add(&q, "B", 0.0);
        q.process_queue().await;
        assert!(sent.borrow().is_empty());
        assert_eq!(items(&q), ["A", "B"]);
        q.process_queue().await;
        assert!(sent.borrow().is_empty());
        run_all_timers().await;
        assert_eq!(*sent.borrow(), ["A", "B"]);
    });
}

#[test]
fn an_early_retry_of_a_parked_head_cancels_its_old_timer_so_a_newer_backoff_is_honoured_codex_2026_09_17()
 {
    run_virtual(async {
        let (calls, fail) = counted_failure("transient");
        let q = MessageQueue::new(MessageQueueOptions {
            base_delay_ms: 1000.0,
            max_retries: 5.0,
            process_item: fail,
            ..options()
        });
        let _ = add(&q, "A", 0.0);
        // `vi.setSystemTime(now + 1000)` with the retry timer not yet fired: a wait of the same
        // length armed before that timer ends first, at the same instant.
        let reached = start(sleep(1000.0));
        q.process_queue().await;
        assert_eq!(calls.get(), 1);
        let armed_at = date_now();
        reached.await;
        assert_eq!(date_now() - armed_at, 1000.0);
        assert_eq!(
            calls.get(),
            1,
            "the queue's own timer must not have fired yet"
        );
        q.process_queue().await;
        assert_eq!(calls.get(), 2);
        assert_eq!(q.entries()[0].retry_after.get(), Some(date_now() + 2000.0));
        // The old timer would fire now; it must be gone.
        advance(1.0).await;
        assert_eq!(calls.get(), 2);
        assert_eq!(q.retry_timer_count(), 1);
        advance(2000.0).await;
        assert_eq!(calls.get(), 3);
    });
}

#[test]
fn re_inserts_a_transiently_failed_entry_at_the_head_to_preserve_fifo_order() {
    run_virtual(async {
        let sent = Log::default();
        let q = MessageQueue::new(MessageQueueOptions {
            base_delay_ms: 1000.0,
            process_item: failing_a_once(&sent),
            ..options()
        });
        let _a = add(&q, "A", 0.0);
        q.process_queue().await;
        assert_eq!(items(&q), ["A"]);
        assert_eq!(q.retry_timer_count(), 1);
        let _ = add(&q, "B", 0.0);
        assert_eq!(items(&q), ["A", "B"]);
        assert!(sent.borrow().is_empty());
        run_all_timers().await;
        assert_eq!(*sent.borrow(), ["A", "B"]);
    });
}

#[test]
fn rejects_the_item_after_max_retries_exceeded() {
    run_virtual(async {
        let q = MessageQueue::new(MessageQueueOptions {
            max_retries: 2.0,
            process_item: failing("permanent"),
            ..options()
        });
        let p = add(&q, "item", 0.0);
        q.entries()[0].retries.set(2.0);
        q.process_queue().await;
        rejects(p, "permanent").await;
        assert_eq!(q.size(), 0);
    });
}

#[test]
fn skips_backed_off_items_and_processes_the_next_ready_item() {
    run_virtual(async {
        let processed = Log::default();
        let q = MessageQueue::new(MessageQueueOptions {
            ordering: QueueOrdering::Priority,
            skip_backed_off: true,
            process_item: keeping(&processed),
            ..options()
        });
        let _ = add(&q, "A", 1.0);
        let _ = add(&q, "B", 2.0);
        q.entries()[0].retry_after.set(Some(date_now() + 60_000.0));
        q.process_queue().await;
        assert_eq!(*processed.borrow(), ["B"]);
    });
}

#[test]
fn sets_retry_after_now_on_transient_failure_with_jitter() {
    run_virtual(async {
        let now = date_now();
        let q = MessageQueue::new(MessageQueueOptions {
            ordering: QueueOrdering::Priority,
            skip_backed_off: true,
            jitter: true,
            base_delay_ms: 1000.0,
            process_item: failing("transient"),
            ..options()
        });
        let _ = add(&q, "item", 1.0);
        q.process_queue().await;
        assert_eq!(q.size(), 1);
        let entry = q.entries()[0].clone();
        assert!(entry.retry_after.get().unwrap() > now);
        assert_eq!(entry.retries.get(), 1.0);
    });
}

#[test]
fn drains_the_queue_and_rejects_all_entries() {
    run_virtual(async {
        let q = MessageQueue::new(options());
        let a = add(&q, "A", 0.0);
        let b = add(&q, "B", 0.0);
        q.reject_all("Channel disconnected");
        rejects(a, "Channel disconnected").await;
        rejects(b, "Channel disconnected").await;
        assert_eq!(q.size(), 0);
    });
}

#[test]
fn clears_timers_and_rejects_their_entries() {
    run_virtual(async {
        let q = queue(failing("err"));
        let p = add(&q, "item", 0.0);
        q.process_queue().await;
        assert_eq!(q.retry_timer_count(), 1);
        q.reject_retry_timers("Shutdown");
        rejects(p, "Shutdown").await;
        assert_eq!(q.retry_timer_count(), 0);
    });
}

#[test]
fn does_not_fire_the_rejected_timer() {
    run_virtual(async {
        let (calls, fail) = counted_failure("err");
        let q = queue(fail);
        let p = add(&q, "item", 0.0);
        q.process_queue().await;
        q.reject_retry_timers("Shutdown");
        rejects(p, "Shutdown").await;
        run_all_timers().await;
        assert_eq!(q.size(), 0);
        assert_eq!(calls.get(), 1);
    });
}

#[test]
fn stops_processing_and_sets_rate_limited_when_is_rate_limit_error_returns_true() {
    run_virtual(async {
        let (calls, fail) = counted_failure("rate limit");
        let q = MessageQueue::new(MessageQueueOptions {
            is_rate_limit_error: Rc::new(|_| true),
            extract_retry_after: Rc::new(|_| Some(5000.0)),
            process_item: fail,
            ..options()
        });
        let _ = add(&q, "A", 0.0);
        let _ = add(&q, "B", 0.0);
        q.process_queue().await;
        assert_eq!(calls.get(), 1);
    });
}

#[test]
fn rejects_the_retry_entry_when_is_connected_returns_false_at_timer_fire() {
    run_virtual(async {
        let connected = Rc::new(Cell::new(true));
        let asked = connected.clone();
        let q = MessageQueue::new(MessageQueueOptions {
            is_connected: Some(Rc::new(move || asked.get())),
            process_item: failing("transient"),
            ..options()
        });
        let p = add(&q, "item", 0.0);
        q.process_queue().await;
        connected.set(false);
        run_all_timers().await;
        assert_eq!(p.await.unwrap_err().message, "Discord channel disconnected");
    });
}
