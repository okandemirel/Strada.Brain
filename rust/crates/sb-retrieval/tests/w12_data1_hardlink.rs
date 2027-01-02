//! A watched file written through another name of it, outside the watched folder, with both
//! watchers, against what chokidar reported. Linux: the recording is its inotify behaviour.

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

mod w4;

use std::cell::RefCell;
use std::fs;
use std::rc::Rc;

use sb_js::json::Value;
use sb_replay::{Outcome, assert_replay, object};
use sb_retrieval::vault::watcher::NativeBackend;
use sb_retrieval::vault::watcher::{WatchBackend, WatchEvent, WatchOptions};
use sb_rt::{run, sleep};
use w4::vaults::Folder;

type Events = Rc<RefCell<Vec<String>>>;

async fn until(events: &Events) {
    for _ in 0..6000 {
        if !events.borrow().is_empty() {
            return;
        }
        sleep(10.0).await;
    }
}

fn write_through(backend: NativeBackend, linked_at_start: bool) -> Value {
    let folder = Folder::new();
    let base = folder.root.clone();
    let root = format!("{base}/root");
    let outer = format!("{base}/outer.cs");
    let inner = format!("{root}/inner.cs");
    fs::create_dir(&root).unwrap();
    fs::write(&outer, "one").unwrap();
    if linked_at_start {
        fs::hard_link(&outer, &inner).unwrap();
    }
    run(async move {
        let events = Events::default();
        let ready = Rc::new(RefCell::new(false));
        let (log, is_ready, from) = (events.clone(), ready.clone(), format!("{root}/"));
        let handle = backend.watch(
            &root,
            WatchOptions {
                use_polling: false,
                interval: None,
                ignored: Rc::new(|_, _| false),
            },
            Rc::new(move |event| {
                let (kind, path) = match event {
                    WatchEvent::Ready => return *is_ready.borrow_mut() = true,
                    WatchEvent::Add(path) => ("add", path),
                    WatchEvent::Change(path) => ("change", path),
                    WatchEvent::Unlink(path) => ("unlink", path),
                    WatchEvent::Error { message, .. } => ("error", message),
                };
                let path = path.strip_prefix(&from).unwrap_or(&path);
                log.borrow_mut().push(format!("{kind} {path}"));
            }),
        );
        for _ in 0..6000 {
            if *ready.borrow() {
                break;
            }
            sleep(10.0).await;
        }
        if !linked_at_start {
            fs::hard_link(&outer, &inner).unwrap();
            until(&events).await;
        }
        sleep(300.0).await;
        let before = events.take();
        fs::write(&outer, "two, and longer").unwrap();
        until(&events).await;
        sleep(500.0).await;
        let after = events.take();
        handle.close().await;
        let list = |all: Vec<String>| Value::Array(all.into_iter().map(Value::from).collect());
        object([("before", list(before)), ("after", list(after))])
    })
    .unwrap()
}

fn replay(backend: fn() -> NativeBackend) {
    let fixture = std::path::Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-goals/W12-DATA1/hardlink.json"
    ));
    assert_replay(fixture, |case| {
        let linked = case.input.get("linkedAtStart") == Some(&Value::Bool(true));
        Outcome::ok(write_through(backend(), linked))
    });
}

#[test]
fn a_vaults_watcher_sees_a_write_through_another_name() {
    replay(NativeBackend::new);
}

#[test]
fn a_triggers_watcher_sees_a_write_through_another_name() {
    replay(|| NativeBackend::following(false));
}
