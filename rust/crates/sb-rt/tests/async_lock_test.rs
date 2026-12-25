//! `src/vault/async-lock.test.ts`, on the kernel's virtual time.

#![allow(clippy::unwrap_used)]

use std::cell::Cell;
use std::rc::Rc;

use sb_rt::vault::async_lock::{AsyncLock, Reentrancy};
use sb_rt::{Owned, Task, sleep, start};

fn in_virtual_time<F: Future<Output = ()> + 'static>(
    test: impl FnOnce(Rc<AsyncLock>) -> F + 'static,
) {
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        test(Rc::new(AsyncLock::new())).await;
    })
    .unwrap();
}

/// `lock.run(fn)` as the promise it returns.
fn run<T: Clone + 'static, F: Future<Output = T> + 'static>(
    lock: &Rc<AsyncLock>,
    work: impl FnOnce() -> F + 'static,
) -> Task<Result<T, Reentrancy>> {
    let lock = lock.clone();
    start(async move { lock.run(work).await })
}

#[test]
fn queues_a_second_concurrent_caller_instead_of_rejecting_it() {
    in_virtual_time(|lock| async move {
        let order: Owned<Vec<&str>> = Owned::new(Vec::new());
        let (one, two) = (order.clone(), order.clone());
        let a = run(&lock, || async move {
            one.with(|o| o.push("a:start"));
            sleep(40.0).await;
            one.with(|o| o.push("a:end"));
        });
        sleep(10.0).await;
        let b = run(&lock, || async move {
            two.with(|o| o.push("b:start"));
            sleep(1.0).await;
            two.with(|o| o.push("b:end"));
        });
        assert_eq!(a.await, Ok(()));
        assert_eq!(b.await, Ok(()));
        assert_eq!(
            order.with(|o| o.clone()),
            ["a:start", "a:end", "b:start", "b:end"]
        );
    });
}

#[test]
fn serializes_many_concurrent_callers_without_interleaving() {
    in_virtual_time(|lock| async move {
        let active = Rc::new(Cell::new((0, 0)));
        let all = (0..12)
            .map(|_| {
                let active = active.clone();
                run(&lock, || async move {
                    let (now, most) = active.get();
                    active.set((now + 1, most.max(now + 1)));
                    sleep(2.0).await;
                    let (now, most) = active.get();
                    active.set((now - 1, most));
                })
            })
            .collect();
        sb_rt::all(all).await;
        assert_eq!(active.get(), (0, 1));
    });
}

#[test]
fn accepts_a_caller_that_arrives_mid_hold_repeatedly() {
    in_virtual_time(|lock| async move {
        let done: Owned<Vec<u32>> = Owned::new(Vec::new());
        let first = done.clone();
        let mut all = vec![run(&lock, || async move {
            sleep(60.0).await;
            first.with(|d| d.push(0));
        })];
        for i in 1..=3 {
            sleep(10.0).await;
            let done = done.clone();
            all.push(run(&lock, move || async move { done.with(|d| d.push(i)) }));
        }
        assert!(sb_rt::all(all).await.iter().all(Result::is_ok));
        assert_eq!(done.with(|d| d.clone()), [0, 1, 2, 3]);
    });
}

#[test]
fn preserves_fifo_order_across_concurrent_callers() {
    in_virtual_time(|lock| async move {
        let seen: Owned<Vec<u32>> = Owned::new(Vec::new());
        let all = (0..6)
            .map(|i| {
                let seen = seen.clone();
                run(&lock, move || async move {
                    seen.with(|s| s.push(i));
                    sleep(1.0).await;
                })
            })
            .collect();
        sb_rt::all(all).await;
        assert_eq!(seen.with(|s| s.clone()), [0, 1, 2, 3, 4, 5]);
    });
}

fn refused<T: std::fmt::Debug>(result: Result<T, Reentrancy>) {
    let message = result.unwrap_err().to_string();
    assert!(message.contains("re-entrancy detected"), "{message}");
}

#[test]
fn still_throws_when_the_same_call_chain_re_acquires() {
    in_virtual_time(|lock| async move {
        let inner = lock.clone();
        let outer = run(&lock, || async move { run(&inner, || async {}).await });
        refused(outer.await.unwrap());
    });
}

#[test]
fn throws_on_re_entrancy_even_after_an_await_inside_the_holder() {
    in_virtual_time(|lock| async move {
        let inner = lock.clone();
        let outer = run(&lock, || async move {
            sleep(5.0).await;
            run(&inner, || async {}).await
        });
        refused(outer.await.unwrap());
    });
}

#[test]
fn releases_the_lock_after_a_re_entrancy_rejection_so_later_callers_still_work() {
    in_virtual_time(|lock| async move {
        let inner = lock.clone();
        let outer = run(&lock, || async move { run(&inner, || async {}).await });
        refused(outer.await.unwrap());
        assert_eq!(run(&lock, || async { "ok" }).await, Ok("ok"));
    });
}

#[test]
fn releases_the_lock_when_the_callback_throws() {
    in_virtual_time(|lock| async move {
        let failing = run(&lock, || async { Err::<(), &str>("boom") });
        assert_eq!(failing.await, Ok(Err("boom")));
        let next = run(&lock, || async { Ok::<&str, &str>("next") });
        assert_eq!(next.await, Ok(Ok("next")));
    });
}

#[test]
fn a_throwing_holder_does_not_block_a_queued_caller() {
    in_virtual_time(|lock| async move {
        let failing = run(&lock, || async {
            sleep(5.0).await;
            Err::<&str, &str>("boom")
        });
        let queued = run(&lock, || async { Ok::<&str, &str>("survived") });
        assert_eq!(failing.await, Ok(Err("boom")));
        assert_eq!(queued.await, Ok(Ok("survived")));
    });
}

#[test]
fn returns_the_callbacks_value() {
    in_virtual_time(|lock| async move {
        assert_eq!(run(&lock, || async { 42 }).await, Ok(42));
    });
}
