//! What the kernel does that no recording shows: hooks, the drop of a future, the fatal path,
//! values that follow a chain, work from outside the spine.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_rt::{
    AbortReason, AbortSignal, Aborted, Hooks, Owned, Task, Thrown, abortable, ambient_of, detach,
    idle, set_immediate, set_timeout, sleep, start, with_ambient, without_ambient, yield_now,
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
        let signal = AbortSignal::new();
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
        signal.abort(AbortReason::Aborted);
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
