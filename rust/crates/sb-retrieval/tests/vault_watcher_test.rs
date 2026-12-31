//! `src/vault/watcher.test.ts` and `watcher-scope.test.ts`, on the real file system.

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

// -- the event source, compared with the original on a real file system --------------------------

type Events = Rc<RefCell<Vec<String>>>;

struct Watched {
    root: TempDir,
    events: Events,
    handle: Rc<dyn WatchHandle>,
}

impl Watched {
    /// Watches a tree that `build` made, until the source is ready.
    async fn new(poll: Option<f64>, build: impl FnOnce(&TempDir)) -> Self {
        let root = TempDir::new().unwrap();
        build(&root);
        let events = Events::default();
        let (log, prefix) = (
            events.clone(),
            format!("{}{}", root.path(), sb_js::path::SEP),
        );
        let sink: EventSink = Rc::new(move |event| {
            let (kind, path) = match event {
                WatchEvent::Add(path) => ("add", path),
                WatchEvent::Change(path) => ("change", path),
                WatchEvent::Unlink(path) => ("unlink", path),
                WatchEvent::Ready => ("ready", String::new()),
                WatchEvent::Error { message, .. } => ("error", message),
            };
            let mut below = path.replace(&prefix, "");
            if cfg!(windows) {
                below = below.replace('\\', "/");
            }
            let line = format!("{kind} {below}");
            log.borrow_mut().push(line.trim_end().to_owned());
        });
        let options = WatchOptions {
            use_polling: poll.is_some(),
            interval: poll,
            ignored: Rc::new(|_, _| false),
        };
        let handle = NativeBackend::new().watch(&root.path(), options, sink);
        while !events.borrow().iter().any(|e| e == "ready") {
            sleep(5.0).await;
        }
        Watched {
            root,
            events,
            handle,
        }
    }

    /// The events since the last call, once they have settled.
    async fn settled(&self) -> Vec<String> {
        sleep(300.0).await;
        let mut events = self.events.take();
        events.sort();
        events.dedup();
        events
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.root.join(name), text).unwrap();
    }
}

impl Drop for Watched {
    fn drop(&mut self) {
        drop(self.handle.close());
    }
}

const POLL_MS: f64 = 30.0;

/// Sets a file's time of change, in seconds.
fn set_mtime(path: &str, seconds: u64) {
    let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(at).unwrap();
}

fn mode(path: &str, mode: u32) {
    sb_log::node_fs::set_mode(path, mode).unwrap();
}

#[test]
fn links_are_reported_before_ready_and_a_lost_target_is_no_unlink() {
    run(async {
        for poll in [None, Some(POLL_MS)] {
            let watched = Watched::new(poll, |root| {
                fs::write(root.join("a.md"), "a").unwrap();
                fs::write(root.join("t.txt"), "t").unwrap();
                sb_log::node_fs::symlink("t.txt", &root.join("l.md")).unwrap();
                sb_log::node_fs::symlink("none", &root.join("dangling.md")).unwrap();
            })
            .await;
            assert_eq!(*watched.events.borrow(), ["add l.md", "ready"]);
            watched.settled().await;
            fs::remove_file(watched.root.join("t.txt")).unwrap();
            assert_eq!(watched.settled().await, ["unlink t.txt"]);
        }
    });
}

#[test]
fn a_name_keeps_its_kind_while_every_reading_finds_it() {
    run(async {
        let watched = Watched::new(Some(POLL_MS), |root| {
            fs::write(root.join("a.md"), "a").unwrap();
            fs::write(root.join("t.md"), "t").unwrap();
            sb_log::node_fs::symlink("t.md", &root.join("l.md")).unwrap();
        })
        .await;
        watched.settled().await;
        // Both within one turn, so no reading sees the name missing.
        fs::remove_file(watched.root.join("l.md")).unwrap();
        watched.write("l.md", "a file now");
        assert!(watched.settled().await.is_empty());
        fs::remove_file(watched.root.join("a.md")).unwrap();
        fs::create_dir(watched.root.join("a.md")).unwrap();
        watched.write("a.md/i.md", "i");
        assert_eq!(watched.settled().await, ["change a.md"]);
        fs::remove_dir_all(watched.root.join("a.md")).unwrap();
        assert_eq!(watched.settled().await, ["unlink a.md"]);
    });
}

#[cfg(unix)] // needs mode 000.
#[test]
fn a_touched_file_that_became_unreadable_changes_and_goes() {
    run(async {
        let watched = Watched::new(None, |root| fs::write(root.join("a.md"), "a").unwrap()).await;
        mode(&watched.root.join("a.md"), 0o000);
        let denied = watched.settled().await;
        mode(&watched.root.join("a.md"), 0o644);
        let allowed = watched.settled().await;
        // macOS: the file's own watch reports each change and the folder is not read again, so
        // the file stays tracked. The original: the same in 8 runs of 25 seconds a step; 1 of
        // 4 shorter runs added `unlink a.md` to the first set.
        if cfg!(target_os = "macos") {
            assert_eq!(denied, ["change a.md", "ready"]);
            assert_eq!(allowed, ["change a.md"]);
        } else {
            assert_eq!(denied, ["change a.md", "ready", "unlink a.md"]);
            assert_eq!(allowed, ["add a.md"]);
        }
    });
}

#[test]
fn polling_leaves_out_scratch_files() {
    run(async {
        let watched = Watched::new(Some(POLL_MS), |_| {}).await;
        watched.settled().await;
        for name in ["b.md~", ".x.swp", "c.subl.tmp.md", "ok.md"] {
            watched.write(name, "x");
        }
        assert_eq!(watched.settled().await, ["add ok.md"]);
    });
}

#[test]
fn polling_holds_an_unlink_back() {
    run(async {
        let watched = Watched::new(Some(POLL_MS), |root| {
            fs::write(root.join("a.md"), "a").unwrap();
        })
        .await;
        watched.settled().await;
        fs::rename(watched.root.join("a.md"), watched.root.join("b.md")).unwrap();
        while watched.events.borrow().is_empty() {
            sleep(5.0).await;
        }
        assert_eq!(*watched.events.borrow(), ["add b.md"]);
        assert_eq!(watched.settled().await, ["add b.md", "unlink a.md"]);
    });
}

#[test]
fn polling_reports_a_new_size_or_a_later_time_only() {
    run(async {
        let watched = Watched::new(Some(POLL_MS), |root| {
            fs::write(root.join("a.md"), "a").unwrap();
            set_mtime(&root.join("a.md"), 2_000_000_000);
        })
        .await;
        watched.settled().await;
        let path = watched.root.join("a.md");
        set_mtime(&path, 1_900_000_000);
        assert!(watched.settled().await.is_empty());
        mode(&path, 0o000);
        assert!(watched.settled().await.is_empty());
        mode(&path, 0o644);
        set_mtime(&path, 1_950_000_000);
        assert_eq!(watched.settled().await, ["change a.md"]);
        watched.write("a.md", "longer");
        set_mtime(&path, 1_000_000_000);
        assert_eq!(watched.settled().await, ["change a.md"]);
    });
}

#[test]
fn polling_does_not_wait_for_a_root_that_went_with_its_files() {
    run(async {
        let watched = Watched::new(Some(POLL_MS), |root| {
            fs::create_dir(root.join("src")).unwrap();
            fs::write(root.join("src/a.md"), "a").unwrap();
        })
        .await;
        watched.settled().await;
        fs::remove_dir_all(watched.root.path()).unwrap();
        assert_eq!(watched.settled().await, ["unlink src/a.md"]);
        fs::create_dir(watched.root.path()).unwrap();
        watched.write("b.md", "b");
        assert!(watched.settled().await.is_empty());
    });
}

// -- macOS --------------------------------------------------------------------------------------

/// The tree of the macOS cases, watched and past its first events.
#[cfg(target_os = "macos")]
async fn settled_tree(poll: Option<f64>) -> Watched {
    let watched = Watched::new(poll, |root| {
        fs::write(root.join("a.md"), "a").unwrap();
        fs::create_dir(root.join("dir")).unwrap();
        fs::write(root.join("dir/b.md"), "b").unwrap();
    })
    .await;
    watched.settled().await;
    watched
}

/// macOS: a folder that is read again, here for a new file, drops the unreadable one.
#[cfg(target_os = "macos")]
#[test]
fn an_unreadable_file_goes_when_its_folder_is_read_again() {
    run(async {
        let watched = Watched::new(None, |root| fs::write(root.join("a.md"), "a").unwrap()).await;
        watched.settled().await;
        mode(&watched.root.join("a.md"), 0o000);
        assert_eq!(watched.settled().await, ["change a.md"]);
        watched.write("b.md", "b");
        assert_eq!(watched.settled().await, ["add b.md", "unlink a.md"]);
    });
}

#[cfg(target_os = "macos")]
#[test]
fn a_write_right_after_ready_is_reported() {
    run(async {
        for poll in [None, Some(POLL_MS)] {
            for _ in 0..10 {
                let watched = Watched::new(poll, |_| {}).await;
                watched.write("n.md", "n");
                assert_eq!(watched.settled().await, ["add n.md", "ready"]);
            }
        }
    });
}

#[cfg(target_os = "macos")]
#[test]
fn a_replaced_file_and_a_folder_filled_at_once() {
    run(async {
        for poll in [None, Some(POLL_MS)] {
            let watched = settled_tree(poll).await;
            watched.write("a.tmp", "new");
            fs::rename(watched.root.join("a.tmp"), watched.root.join("a.md")).unwrap();
            assert_eq!(watched.settled().await, ["change a.md"]);
            // The new file under the old name is the one followed.
            watched.write("a.md", "written again");
            assert_eq!(watched.settled().await, ["change a.md"]);

            fs::create_dir_all(watched.root.join("d/e")).unwrap();
            watched.write("d/1.md", "1");
            watched.write("d/e/2.md", "2");
            assert_eq!(watched.settled().await, ["add d/1.md", "add d/e/2.md"]);
            watched.write("d/e/2.md", "longer");
            assert_eq!(watched.settled().await, ["change d/e/2.md"]);
            fs::remove_dir_all(watched.root.join("d")).unwrap();
            assert_eq!(
                watched.settled().await,
                ["unlink d/1.md", "unlink d/e/2.md"]
            );
        }
    });
}

#[cfg(target_os = "macos")]
#[test]
fn a_name_whose_case_changes_and_a_deleted_root() {
    run(async {
        for poll in [None, Some(POLL_MS)] {
            let watched = settled_tree(poll).await;
            fs::rename(watched.root.join("a.md"), watched.root.join("A.md")).unwrap();
            // The old name still leads to the file, so its own watch reports a change too.
            let renamed = watched.settled().await;
            if poll.is_none() {
                assert_eq!(renamed, ["add A.md", "change a.md", "unlink a.md"]);
            } else {
                assert_eq!(renamed, ["add A.md", "unlink a.md"]);
            }
            watched.write("A.md", "longer");
            assert_eq!(watched.settled().await, ["change A.md"]);
            fs::rename(watched.root.join("dir"), watched.root.join("Dir")).unwrap();
            assert_eq!(watched.settled().await, ["add Dir/b.md", "unlink dir/b.md"]);
            watched.write("Dir/b.md", "longer");
            assert_eq!(watched.settled().await, ["change Dir/b.md"]);

            fs::remove_dir_all(watched.root.path()).unwrap();
            assert_eq!(watched.settled().await, ["unlink A.md", "unlink Dir/b.md"]);
            // A root that comes back is not watched again.
            fs::create_dir(watched.root.path()).unwrap();
            watched.write("c.md", "c");
            assert!(watched.settled().await.is_empty());
        }
    });
}

/// `chokidar` watches a root that is a link through the folder of the link: what takes the link's
/// place is not read.
#[test]
fn what_takes_the_place_of_a_linked_root_is_not_read() {
    run(async {
        for poll in [None, Some(POLL_MS)] {
            for to in ["d", "."] {
                let base = TempDir::new().unwrap();
                let dir = sb_log::node_fs::canonicalize(base.path()).unwrap();
                let dir = dir.to_str().unwrap();
                fs::create_dir(format!("{dir}/d")).unwrap();
                let root = format!("{dir}/l");
                sb_log::node_fs::symlink(to, &root).unwrap();
                let (batches, on_batch) = recording();
                let mut opts = options(&root, 100.0, on_batch);
                opts.poll_interval_ms = poll;
                let watcher = VaultWatcher::new(opts);
                watcher.start().await;
                sleep(300.0).await;
                // A link to a folder is itself a folder to Windows.
                if cfg!(windows) {
                    fs::remove_dir(&root).unwrap();
                } else {
                    fs::remove_file(&root).unwrap();
                }
                fs::create_dir(&root).unwrap();
                fs::write(format!("{root}/q.md"), "q").unwrap();
                sleep(700.0).await;
                assert!(
                    batches.borrow().is_empty(),
                    "{to} {poll:?}: {:?}",
                    batches.borrow()
                );
                watcher.stop().await;
            }
        }
    });
}
