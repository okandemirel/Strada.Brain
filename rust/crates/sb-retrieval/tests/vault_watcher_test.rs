//! `src/vault/watcher.test.ts` and `watcher-scope.test.ts`, on the real file system.

#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use sb_replay::TempDir;
use sb_retrieval::vault::watcher::{
    BatchRun, EventSink, NativeBackend, OnBatch, VaultWatcher, VaultWatcherOptions, WatchBackend,
    WatchEvent, WatchHandle, WatchOptions,
};
use sb_rt::{Task, race, sleep, start};

type Batches = Rc<RefCell<Vec<Vec<String>>>>;

fn options(root: &str, debounce_ms: f64, on_batch: OnBatch) -> VaultWatcherOptions {
    VaultWatcherOptions {
        root: root.to_owned(),
        debounce_ms,
        on_batch,
        poll_interval_ms: None,
        max_wait_ms: None,
        ready_timeout_ms: None,
    }
}

fn recording() -> (Batches, OnBatch) {
    let batches = Batches::default();
    let log = batches.clone();
    let on_batch: OnBatch = Rc::new(move |paths| {
        log.borrow_mut().push(paths);
        let done: BatchRun = Box::pin(async { Ok(()) });
        done
    });
    (batches, on_batch)
}

/// `'resolved'` when the work ends within the limit, else `'hung'`.
async fn within(ms: f64, work: impl Future<Output = ()> + 'static) -> &'static str {
    let work = start(async move {
        work.await;
        "resolved"
    });
    let limit = start(async move {
        sleep(ms).await;
        "hung"
    });
    race(vec![work, limit]).await.value
}

fn run(test: impl Future<Output = ()> + 'static) {
    sb_rt::run(test).unwrap();
}

// -- drain scheduling ---------------------------------------------------------------------------

#[test]
fn never_runs_on_batch_concurrently_and_loses_no_events() {
    run(async {
        let active = Rc::new(Cell::new(0));
        let max_active = Rc::new(Cell::new(0));
        let seen: Rc<RefCell<Vec<String>>> = Rc::default();
        let (running, most, log) = (active.clone(), max_active.clone(), seen.clone());
        let on_batch: OnBatch = Rc::new(move |paths| {
            let (running, most, log) = (running.clone(), most.clone(), log.clone());
            let done: BatchRun = Box::pin(async move {
                running.set(running.get() + 1);
                most.set(most.get().max(running.get()));
                log.borrow_mut().extend(paths);
                sleep(40.0).await;
                running.set(running.get() - 1);
                Ok(())
            });
            done
        });
        let watcher = VaultWatcher::new(VaultWatcherOptions {
            max_wait_ms: Some(100.0),
            ..options("/tmp/vault-watcher-test", 10.0, on_batch)
        });

        watcher.add_dirty("a");
        watcher.schedule_drain();
        sleep(20.0).await; // drain #1 has fired; onBatch("a") is mid-flight

        watcher.add_dirty("b");
        watcher.schedule_drain(); // fires while onBatch #1 still runs, so it is deferred

        sleep(140.0).await;

        assert_eq!(max_active.get(), 1);
        assert!(seen.borrow().iter().any(|p| p == "a"));
        assert!(seen.borrow().iter().any(|p| p == "b"));
    });
}

#[test]
fn force_drains_under_continuous_edits_via_the_max_wait_cap() {
    run(async {
        let (batches, on_batch) = recording();
        let watcher = VaultWatcher::new(VaultWatcherOptions {
            max_wait_ms: Some(60.0),
            ..options("/tmp/vault-watcher-test-2", 30.0, on_batch)
        });

        // An edit every 12ms, under the debounce: only the 60ms cap can force a drain.
        for i in 0..10 {
            watcher.add_dirty(&format!("f{i}"));
            watcher.schedule_drain();
            sleep(12.0).await;
        }

        assert!(!batches.borrow().is_empty());
    });
}

// -- an error from the event source -------------------------------------------------------------

/// The product's backend, keeping the sink so that an error can be reported through it.
struct Tapped {
    native: NativeBackend,
    sink: Rc<RefCell<Option<EventSink>>>,
}

impl WatchBackend for Tapped {
    fn watch(&self, root: &str, options: WatchOptions, sink: EventSink) -> Rc<dyn WatchHandle> {
        *self.sink.borrow_mut() = Some(sink.clone());
        self.native.watch(root, options, sink)
    }
}

#[test]
fn keeps_indexing_after_an_emfile_error() {
    run(async {
        let root = TempDir::new().unwrap();
        let (batches, on_batch) = recording();
        let sink: Rc<RefCell<Option<EventSink>>> = Rc::default();
        let watcher = VaultWatcher::with_backend(
            VaultWatcherOptions {
                max_wait_ms: Some(50.0),
                ..options(&root.path(), 10.0, on_batch)
            },
            Rc::new(Tapped {
                native: NativeBackend::new(),
                sink: sink.clone(),
            }),
        );

        watcher.start().await;
        let inner = sink.borrow().clone().unwrap();

        let escaped = catch_unwind(AssertUnwindSafe(|| {
            inner(WatchEvent::Error {
                code: Some("EMFILE".to_owned()),
                message: "EMFILE: too many open files, watch".to_owned(),
            });
        }));
        assert!(escaped.is_ok());

        // The watcher is still watching.
        fs::write(root.join("After.cs"), "public class After { }").unwrap();
        for _ in 0..200 {
            if !batches.borrow().is_empty() {
                break;
            }
            sleep(25.0).await;
        }
        assert!(batches.borrow().iter().flatten().any(|p| p == "After.cs"));
        watcher.stop().await;
    });
}

// -- the watch limit and a source that is never ready -------------------------------------------

#[test]
fn start_resolves_at_the_watch_limit_and_nothing_is_left_unhandled() {
    // `sb_rt::run` panics on an unhandled rejection.
    run(async {
        let root = TempDir::new().unwrap();
        for dir in ["a", "b", "c", "d"] {
            fs::create_dir(root.join(dir)).unwrap();
        }
        let (_, on_batch) = recording();
        let watcher = VaultWatcher::with_backend(
            VaultWatcherOptions {
                poll_interval_ms: Some(0.0),
                ..options(&root.path(), 10.0, on_batch)
            },
            Rc::new(NativeBackend::refusing(
                "ENOSPC",
                "ENOSPC: System limit for number of file watchers reached",
            )),
        );
        let starting = watcher.clone();
        let outcome = within(3000.0, async move { starting.start().await }).await;
        sleep(50.0).await; // let any stray rejection surface
        assert_eq!(outcome, "resolved");
        watcher.stop().await;
    });
}

struct Silent;

impl WatchHandle for Silent {
    fn close(&self) -> Task<()> {
        let done = Task::pending();
        done.settle(());
        done
    }

    fn watched(&self) -> Vec<(String, Vec<String>)> {
        Vec::new()
    }
}

/// Never reports `ready`.
impl WatchBackend for Silent {
    fn watch(&self, _: &str, _: WatchOptions, _: EventSink) -> Rc<dyn WatchHandle> {
        Rc::new(Silent)
    }
}

#[test]
fn stops_waiting_for_ready_after_the_ready_timeout() {
    run(async {
        let root = TempDir::new().unwrap();
        let (_, on_batch) = recording();
        let watcher = VaultWatcher::with_backend(
            VaultWatcherOptions {
                ready_timeout_ms: Some(100.0),
                ..options(&root.path(), 10.0, on_batch)
            },
            Rc::new(Silent),
        );
        let outcome = within(2000.0, async move { watcher.start().await }).await;
        assert_eq!(outcome, "resolved");
    });
}

// -- watch scope --------------------------------------------------------------------------------

#[test]
fn watches_indexable_files_only() {
    run(async {
        let root = TempDir::new().unwrap();
        fs::create_dir(root.join("src")).unwrap();
        fs::create_dir(root.join("Recordings")).unwrap();
        fs::write(root.join("src/index.ts"), "export const a = 1;\n").unwrap();
        fs::write(root.join("Recordings/frame_0001.png"), "png-bytes").unwrap();
        fs::write(root.join("Recordings/frame_0002.png"), "png-bytes").unwrap();

        let (_, on_batch) = recording();
        let watcher = VaultWatcher::new(options(&root.path(), 10.0, on_batch));
        watcher.start().await;

        // `ready` fired inside `start`; the watch set is populated by now.
        let watched = watcher.watched();
        let files: Vec<String> = watched
            .iter()
            .flat_map(|(dir, names)| names.iter().map(move |n| format!("{dir}/{n}")))
            .collect();

        assert!(files.iter().any(|f| f.ends_with("src/index.ts")));
        assert!(!files.iter().any(|f| f.ends_with(".png")));
        // The directory stays watched, but none of its artifacts are in the watch set.
        let recordings: Vec<&String> = watched
            .iter()
            .filter(|(dir, _)| dir.ends_with("Recordings"))
            .flat_map(|(_, names)| names)
            .collect();
        assert!(recordings.is_empty(), "{recordings:?}");
        watcher.stop().await;
    });
}
