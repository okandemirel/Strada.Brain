//! What the kernel does that no recording shows: hooks, the drop of a future, the fatal path,
//! values that follow a chain, work from outside the spine.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

use sb_rt::{
    AbortController, AbortReason, AbortSignal, Aborted, Bus, BusListener, CancelReason,
    CancelToken, Event, Handled, Hooks, NodeEmitter, Owned, Task, Thrown, abortable, ambient_of,
    detach, idle, set_immediate, set_timeout, sleep, start, with_ambient, without_ambient,
    yield_now,
};

type Log = Owned<Vec<String>>;

fn log() -> Log {
    Owned::new(Vec::new())
}

fn push(log: &Log, line: &str) {
    log.with(|lines| lines.push(line.to_owned()));
}

struct Dropped(Rc<Cell<bool>>);

impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.set(true);
    }
}

#[test]
fn a_detached_failure_reaches_the_rejection_hook_and_a_success_does_not() {
    let seen = log();
    let heard = seen.clone();
    let hooks = Hooks {
        rejection: Box::new(move |name, thrown| push(&heard, &format!("{name}: {}", thrown.0))),
        ..Hooks::default()
    };
    sb_rt::run_with(hooks, async {
        detach("fine", async { Ok(()) });
        detach("broken", async {
            yield_now().await;
            Err(Thrown("no".to_owned()))
        });
        idle().await;
    })
    .unwrap();
    assert_eq!(seen.with(|lines| lines.clone()), ["broken: no"]);
}

#[test]
#[should_panic(expected = "task blew up")]
fn a_panic_in_a_task_nobody_awaits_ends_the_run() {
    let _ = sb_rt::run(async {
        detach("boom", async {
            yield_now().await;
            panic!("task blew up");
        });
        sleep(1_000.0).await;
    });
}

#[test]
fn abortable_drops_the_future_when_the_signal_aborts_and_not_otherwise() {
    sb_rt::run(async {
        let controller = AbortController::new();
        let signal = controller.signal().clone();
        let done = abortable(async { 7 }, &signal).await;
        assert_eq!(done, Ok(7));

        let dropped = Rc::new(Cell::new(false));
        let guard = Dropped(dropped.clone());
        let waiting = signal.clone();
        let task = start(async move {
            abortable(
                async move {
                    let _guard = guard;
                    Task::<()>::pending().await;
                },
                &waiting,
            )
            .await
        });
        assert!(!dropped.get());
        controller.abort(AbortReason::Aborted);
        assert_eq!(task.await, Err(Aborted(AbortReason::Aborted)));
        assert!(dropped.get());

        // Already aborted: the future is never polled.
        let polled = Rc::new(Cell::new(false));
        let seen = polled.clone();
        let refused = abortable(async move { seen.set(true) }, &signal).await;
        assert!(refused.is_err());
        assert!(!polled.get());
    })
    .unwrap();
}

#[test]
fn a_cleared_timer_does_not_fire_and_does_not_hold_idle() {
    let fired = Rc::new(Cell::new(0));
    let count = fired.clone();
    let started = std::time::Instant::now();
    sb_rt::run(async move {
        let early = count.clone();
        set_timeout(1.0, move || early.set(early.get() + 1));
        let late = set_timeout(60_000.0, move || count.set(count.get() + 100));
        late.clear();
        late.clear();
        idle().await;
    })
    .unwrap();
    assert_eq!(fired.get(), 1);
    assert!(started.elapsed().as_secs() < 30);
}

struct Scope(&'static str);

fn scope() -> &'static str {
    ambient_of::<Scope>().map_or("none", |scope| scope.0)
}

#[test]
fn ambient_values_follow_awaits_timers_and_detached_work() {
    let seen = log();
    let out = seen.clone();
    sb_rt::run(async move {
        let inner = out.clone();
        with_ambient(Scope("run"), async move {
            let detached = inner.clone();
            detach("child", async move {
                sleep(1.0).await;
                push(&detached, &format!("detached {}", scope()));
                Ok(())
            });
            let timed = inner.clone();
            set_timeout(1.0, move || push(&timed, &format!("timer {}", scope())));
            without_ambient::<Scope, _>(async {
                yield_now().await;
                push(&inner, &format!("masked {}", scope()));
            })
            .await;
            push(&inner, &format!("awaited {}", scope()));
        })
        .await;
        push(&out, &format!("outside {}", scope()));
        idle().await;
    })
    .unwrap();
    assert_eq!(
        seen.with(|lines| lines.clone()),
        [
            "masked none",
            "awaited run",
            "outside none",
            "detached run",
            "timer run"
        ]
    );
}

#[test]
fn two_chains_keep_their_own_ambient_values() {
    sb_rt::run(async {
        let one = start(with_ambient(Scope("one"), async {
            yield_now().await;
            scope()
        }));
        let two = start(with_ambient(Scope("two"), async {
            yield_now().await;
            scope()
        }));
        assert_eq!((one.await, two.await), ("one", "two"));
    })
    .unwrap();
}

/// A task a library spawns on tokio, and another thread, wake as sockets do: as macrotasks.
#[test]
fn a_wake_from_outside_waits_for_the_microtasks() {
    let order = log();
    let out = order.clone();
    sb_rt::run(async move {
        let (sender, receiver) = tokio::sync::oneshot::channel::<()>();
        let (threaded, from_thread) = tokio::sync::oneshot::channel::<()>();
        std::thread::spawn(move || threaded.send(()));
        #[allow(clippy::disallowed_methods)]
        let library = tokio::spawn(async move {
            let _ = sender.send(());
        });
        let spawned = out.clone();
        let first = start(async move {
            receiver.await.unwrap();
            push(&spawned, "library");
        });
        from_thread.await.unwrap();
        library.await.unwrap();
        first.await;
        push(&out, "done");
    })
    .unwrap();
    assert_eq!(order.with(|lines| lines.clone()), ["library", "done"]);
}

/// Why the kernel has its own queue: under tokio's `LocalSet` two tasks resume in the order they
/// were spawned, where Node (and the recording) resumes them in the order their promises were
/// resolved.
#[test]
#[allow(clippy::disallowed_methods, clippy::disallowed_types)]
fn a_local_set_resumes_in_spawn_order_where_node_does_not() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let order = Rc::new(RefCell::new(Vec::new()));
    let set = tokio::task::LocalSet::new();
    set.block_on(&runtime, async {
        let (x, got_x) = tokio::sync::oneshot::channel::<()>();
        let (y, got_y) = tokio::sync::oneshot::channel::<()>();
        let (a_order, b_order) = (order.clone(), order.clone());
        let a = tokio::task::spawn_local(async move {
            got_x.await.unwrap();
            a_order.borrow_mut().push("a");
        });
        let b = tokio::task::spawn_local(async move {
            got_y.await.unwrap();
            b_order.borrow_mut().push("b");
        });
        y.send(()).unwrap();
        x.send(()).unwrap();
        a.await.unwrap();
        b.await.unwrap();
    });
    assert_eq!(*order.borrow(), ["a", "b"]);
}

/// A library's callback runs in a task of the set, not of the kernel: what it starts and the
/// timers it sets still have to run, with the kernel asleep.
#[test]
#[allow(clippy::disallowed_methods)]
fn start_and_timers_work_from_a_librarys_task() {
    let order = log();
    let out = order.clone();
    sb_rt::run(async move {
        let done: Task<()> = Task::pending();
        let (finished, library) = (done.clone(), out.clone());
        tokio::task::spawn_local(async move {
            // After the kernel has gone to sleep.
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            let started = library.clone();
            start(async move {
                yield_now().await;
                push(&started, "started");
            })
            .await;
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            sleep(1.0).await;
            push(&library, "slept");
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            set_immediate().await;
            push(&library, "immediate");
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            let timed = library.clone();
            set_timeout(1.0, move || {
                push(&timed, "timed out");
                finished.settle(());
            });
        });
        done.await;
    })
    .unwrap();
    assert_eq!(
        order.with(|lines| lines.clone()),
        ["started", "slept", "immediate", "timed out"]
    );
}

// What an independent check found that no recording can hold: a crash, a hang, a borrow taken
// twice, an order that was random.

struct Named(&'static str);

impl Event for Named {
    fn name(&self) -> &'static str {
        self.0
    }
}

/// Fails the test instead of hanging it.
fn within_seconds<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let (done, finished) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let _ = done.send(work());
    });
    match finished.recv_timeout(std::time::Duration::from_secs(60)) {
        Ok(value) => value,
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            std::panic::resume_unwind(worker.join().unwrap_err())
        }
        Err(timeout) => panic!("still running: {timeout}"),
    }
}

#[test]
#[should_panic(expected = "started by a library")]
#[allow(clippy::disallowed_methods)]
fn a_panic_in_what_a_librarys_task_starts_ends_the_run() {
    within_seconds(|| {
        let _ = sb_rt::run(async {
            tokio::task::spawn_local(async {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                start(async { panic!("started by a library") });
            });
            Task::<()>::pending().await;
        });
    });
}

#[test]
#[should_panic(expected = "unhandled rejection in lost: nobody heard")]
fn without_a_hook_an_unhandled_failure_ends_the_run() {
    let _ = sb_rt::run(async {
        detach("lost", async { Err(Thrown("nobody heard".to_owned())) });
        sleep(5.0).await;
    });
}

#[test]
#[should_panic(expected = "uncaught exception: from a listener")]
fn without_a_hook_a_thrown_listener_ends_the_run() {
    let _ = sb_rt::run(async {
        let controller = AbortController::new();
        controller
            .signal()
            .add_listener(|_| Err(Thrown("from a listener".to_owned())));
        controller.abort(AbortReason::Aborted);
        sleep(5.0).await;
    });
}

#[test]
fn a_listener_whose_drop_comes_back_to_its_emitter_does_not_borrow_twice() {
    struct OffOnDrop(std::rc::Weak<NodeEmitter<Named>>);
    impl Drop for OffOnDrop {
        fn drop(&mut self) {
            if let Some(emitter) = self.0.upgrade() {
                emitter.off("e", u64::MAX);
            }
        }
    }
    let emitter: Rc<NodeEmitter<Named>> = Rc::new(NodeEmitter::new());
    let guard = OffOnDrop(Rc::downgrade(&emitter));
    let id = emitter.on("e", move |_| {
        let _held = &guard;
        Ok(())
    });
    emitter.off("e", id);
    assert_eq!(emitter.listener_count("e"), 0);

    let bus: Bus<Named> = Bus::new(|_| {}, || 0.0);
    struct OffBus(Bus<Named>);
    impl Drop for OffBus {
        fn drop(&mut self) {
            let other: BusListener<Named> = Rc::new(|_: &Named| Handled::Done(Ok(())));
            self.0.off("e", &other);
        }
    }
    let guard = OffBus(bus.clone());
    let listener: BusListener<Named> = Rc::new(move |_: &Named| {
        let _held = &guard;
        Handled::Done(Ok(()))
    });
    bus.on("e", &listener);
    let handle = Rc::downgrade(&listener);
    drop(listener);
    // The bus holds the last one: `off` drops it.
    if let Some(listener) = handle.upgrade() {
        bus.off("e", &listener);
    }
    assert_eq!(bus.listener_count("e"), 0);
}

#[test]
fn a_listener_refused_by_an_aborted_signal_may_come_back_to_it_as_it_is_dropped() {
    struct RemoveOnDrop(AbortSignal);
    impl Drop for RemoveOnDrop {
        fn drop(&mut self) {
            self.0.remove_listener(u64::MAX);
        }
    }
    let controller = AbortController::new();
    controller.abort(AbortReason::Aborted);
    let dropped = Rc::new(Cell::new(false));
    let guard = (
        RemoveOnDrop(controller.signal().clone()),
        Dropped(dropped.clone()),
    );
    controller.signal().add_listener(move |_| {
        let _held = &guard;
        Ok(())
    });
    assert!(dropped.get());
}

#[test]
fn what_is_left_at_the_end_is_dropped_oldest_first() {
    struct Says(u32, Log);
    impl Drop for Says {
        fn drop(&mut self) {
            push(&self.1, &self.0.to_string());
        }
    }
    let order = log();
    let out = order.clone();
    sb_rt::run(async move {
        for number in 0..6 {
            let guard = Says(number, out.clone());
            start(async move {
                let _held = guard;
                Task::<()>::pending().await;
            });
        }
    })
    .unwrap();
    assert_eq!(
        order.with(|lines| lines.clone()),
        ["0", "1", "2", "3", "4", "5"]
    );
}

#[test]
fn a_chain_that_restarts_itself_does_not_grow_its_ambient_values() {
    struct Hop(u32);
    fn hop(left: u32, done: Task<u32>) -> Pin<Box<dyn Future<Output = Result<(), Thrown>>>> {
        Box::pin(async move {
            yield_now().await;
            if left == 0 {
                done.settle(ambient_of::<Hop>().map_or(0, |hop| hop.0));
            } else {
                detach("hop", with_ambient(Hop(left), hop(left - 1, done)));
            }
            Ok(())
        })
    }
    let seen = sb_rt::run(async {
        let done = Task::pending();
        detach("hop", hop(200_000, done.clone()));
        done.await
    })
    .unwrap();
    assert_eq!(seen, 1);
}

/// Node throws a catchable `RangeError` some thousands of calls down; here the calls go on.
#[test]
fn a_deep_chain_of_starts_does_not_end_the_process() {
    fn down(left: u32) -> Pin<Box<dyn Future<Output = u32>>> {
        Box::pin(async move {
            if left == 0 {
                return 0;
            }
            start(down(left - 1)).await + 1
        })
    }
    assert_eq!(
        sb_rt::run(async { start(down(20_000)).await }).unwrap(),
        20_000
    );
}

#[test]
fn a_deep_tree_of_tokens_is_cancelled_to_the_bottom_and_dropped() {
    let root = CancelToken::new();
    let mut leaf = root.clone();
    for _ in 0..50_000 {
        leaf = leaf.child();
    }
    root.cancel(CancelReason::UserCancel);
    assert!(leaf.aborted());
    assert!(leaf.is_benign());
    let reason = leaf.reason().unwrap();
    assert_eq!(
        reason.describe().matches("parent-cancelled(").count(),
        50_000
    );
    drop((root, leaf, reason));

    // And one nobody cancelled.
    let root = CancelToken::new();
    let mut leaf = root.clone();
    for _ in 0..200_000 {
        leaf = leaf.child();
    }
    drop(leaf);
    drop(root);
}

/// Wakes that other threads send, many at once, while the spine sleeps and while it works.
#[test]
fn wakes_from_other_threads_are_all_delivered() {
    within_seconds(|| {
        for round in 0..50 {
            let finished = sb_rt::run(async move {
                let count = Rc::new(Cell::new(0_usize));
                let mut senders = Vec::new();
                let mut tasks = Vec::new();
                for _ in 0..64 {
                    let (sender, receiver) = tokio::sync::oneshot::channel::<()>();
                    senders.push(sender);
                    let count = count.clone();
                    tasks.push(start(async move {
                        receiver.await.unwrap();
                        set_immediate().await;
                        yield_now().await;
                        sleep(1.0).await;
                        count.set(count.get() + 1);
                    }));
                }
                let mut threads = Vec::new();
                while !senders.is_empty() {
                    let some = senders.split_off(senders.len().saturating_sub(8));
                    threads.push(std::thread::spawn(move || {
                        for sender in some {
                            if round % 2 == 0 {
                                std::thread::yield_now();
                            }
                            sender.send(()).unwrap();
                        }
                    }));
                }
                for task in tasks {
                    task.await;
                }
                for thread in threads {
                    thread.join().unwrap();
                }
                count.get()
            })
            .unwrap();
            assert_eq!(finished, 64);
        }
    });
}

#[test]
fn a_signal_with_a_delay_node_refuses_is_an_error() {
    sb_rt::run(async {
        let refused = AbortSignal::timeout(1.5).map(|_| ()).unwrap_err();
        assert_eq!(refused.kind, sb_js::ErrorKind::RangeError);
    })
    .unwrap();
}

/// Armed early or late, a sleep is at least as long as it says.
#[test]
fn work_done_before_a_sleep_does_not_shorten_it() {
    sb_rt::run(async {
        set_immediate().await;
        let work = std::time::Instant::now();
        while work.elapsed().as_millis() < 60 {}
        let armed = std::time::Instant::now();
        sleep(40.0).await;
        // Whole milliseconds: up to one of them had passed as the timer was armed.
        assert!(armed.elapsed().as_millis() >= 39, "{:?}", armed.elapsed());
    })
    .unwrap();
}
