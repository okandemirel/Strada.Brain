//! `src/memory/unified/hnsw-write-mutex.test.ts`, on the kernel's virtual time.

#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_rt::memory::unified::hnsw_write_mutex::HnswWriteMutex;
use sb_rt::{Owned, Task, sleep, start};

type Order = Owned<Vec<String>>;

fn push(order: &Order, line: &str) {
    order.with(|lines| lines.push(line.to_owned()));
}

fn held(mutex: &Rc<HnswWriteMutex>, order: &Order, name: &'static str, ms: f64) -> Task<()> {
    let (mutex, order) = (mutex.clone(), order.clone());
    start(async move {
        mutex
            .with_lock(|| async move {
                push(&order, &format!("{name}-start"));
                sleep(ms).await;
                push(&order, &format!("{name}-end"));
            })
            .await;
    })
}

fn in_virtual_time<F: Future<Output = ()> + 'static>(
    test: impl FnOnce(Rc<HnswWriteMutex>, Order) -> F + 'static,
) -> Vec<String> {
    let order: Order = Owned::new(Vec::new());
    let seen = order.clone();
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        test(Rc::new(HnswWriteMutex::new()), order).await;
    })
    .unwrap();
    seen.with(|lines| lines.clone())
}

#[test]
fn serializes_two_concurrent_with_lock_calls_second_waits_for_first() {
    let order = in_virtual_time(|mutex, order| async move {
        let first = held(&mutex, &order, "1", 50.0);
        let second = held(&mutex, &order, "2", 10.0);
        first.await;
        second.await;
    });
    assert_eq!(order, ["1-start", "1-end", "2-start", "2-end"]);
}

#[test]
fn executes_three_queued_operations_in_fifo_order() {
    let order = in_virtual_time(|mutex, order| async move {
        let all = [("a", 30.0), ("b", 20.0), ("c", 10.0)]
            .map(|(name, ms)| held(&mutex, &order, name, ms));
        sb_rt::all(all.to_vec()).await;
    });
    assert_eq!(
        order,
        ["a-start", "a-end", "b-start", "b-end", "c-start", "c-end"]
    );
}

#[test]
fn propagates_errors_from_the_locked_operation_and_continues_the_queue() {
    let order = in_virtual_time(|mutex, order| async move {
        let (first, inner, seen) = (mutex.clone(), order.clone(), order.clone());
        let failing = start(async move {
            first
                .with_lock(|| async move {
                    push(&inner, "throwing");
                    Err::<String, String>("boom".to_owned())
                })
                .await
        });
        let next = start(async move {
            mutex
                .with_lock(|| async move {
                    push(&seen, "after-throw");
                    Ok::<String, String>("ok".to_owned())
                })
                .await
        });
        assert_eq!(failing.await, Err("boom".to_owned()));
        assert_eq!(next.await, Ok("ok".to_owned()));
    });
    assert_eq!(order, ["throwing", "after-throw"]);
}

#[test]
fn returns_the_value_from_the_callback() {
    in_virtual_time(|mutex, _| async move {
        let value = mutex
            .with_lock(|| async {
                sleep(5.0).await;
                42
            })
            .await;
        assert_eq!(value, 42);
    });
}

#[test]
fn serializes_remove_queued_during_an_active_upsert_no_interleaving() {
    let order = in_virtual_time(|mutex, order| async move {
        let upsert = held(&mutex, &order, "upsert", 60.0);
        let remove = held(&mutex, &order, "remove", 10.0);
        upsert.await;
        remove.await;
    });
    assert_eq!(
        order,
        ["upsert-start", "upsert-end", "remove-start", "remove-end"]
    );
}

#[test]
fn does_not_block_operations_outside_with_lock_while_a_write_lock_is_held() {
    let order = in_virtual_time(|mutex, order| async move {
        let lock = held(&mutex, &order, "lock", 80.0);
        sleep(10.0).await;
        push(&order, "read-during-lock");
        lock.await;
    });
    assert_eq!(order, ["lock-start", "read-during-lock", "lock-end"]);
}
