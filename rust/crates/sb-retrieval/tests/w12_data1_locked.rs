//! A folder that may be entered and written but not read, beside one that can, against what
//! chokidar reported. Root reads every folder, so run as a user that is not root. Linux: the
//! recording is its inotify behaviour.

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::rc::Rc;

use sb_js::json::Value;
use sb_replay::{Outcome, TempDir, assert_replay, object};
use sb_retrieval::vault::watcher::{NativeBackend, WatchBackend, WatchEvent, WatchOptions};
use sb_rt::{run, sleep};

fn mode(path: &str, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn list(all: Vec<String>) -> Value {
    Value::Array(all.into_iter().map(Value::from).collect())
}

fn watch_beside_a_locked_folder() -> Value {
    let folder = TempDir::new().unwrap();
    let root = folder.path();
    let (readable, locked) = (format!("{root}/readable"), format!("{root}/locked"));
    fs::create_dir(&readable).unwrap();
    fs::create_dir(&locked).unwrap();
    fs::write(format!("{locked}/inside.md"), "one").unwrap();
    mode(&locked, 0o300);
    run(async move {
        let events: Rc<RefCell<Vec<String>>> = Rc::default();
        let errors: Rc<RefCell<Vec<Value>>> = Rc::default();
        let ready = Rc::new(RefCell::new(false));
        let (log, refused, is_ready) = (events.clone(), errors.clone(), ready.clone());
        let from = root.clone();
        let handle = NativeBackend::new().watch(
            &root,
            WatchOptions {
                use_polling: false,
                interval: None,
                ignored: Rc::new(|_, _| false),
            },
            Rc::new(move |event| {
                let (kind, path) = match event {
                    WatchEvent::Ready => return *is_ready.borrow_mut() = true,
                    WatchEvent::Error { code, message } => {
                        return refused.borrow_mut().push(object([
                            ("code", code.map_or(Value::Undefined, Value::from)),
                            ("message", message.replace(&from, "$ROOT").into()),
                        ]));
                    }
                    WatchEvent::Add(path) => ("add", path),
                    WatchEvent::Change(path) => ("change", path),
                    WatchEvent::Unlink(path) => ("unlink", path),
                };
                let path = path.replace(&format!("{from}/"), "");
                log.borrow_mut().push(format!("{kind} {path}"));
            }),
        );
        for _ in 0..6000 {
            if *ready.borrow() {
                break;
            }
            sleep(10.0).await;
        }
        let settled = async || {
            sleep(700.0).await;
            let mut seen = events.take();
            seen.sort();
            list(seen)
        };
        let at_start = settled().await;
        fs::write(format!("{readable}/a.md"), "a").unwrap();
        fs::write(format!("{locked}/b.md"), "b").unwrap();
        fs::write(format!("{locked}/inside.md"), "two, and longer").unwrap();
        let written = settled().await;
        mode(&locked, 0o755);
        let opened = settled().await;
        fs::write(format!("{locked}/c.md"), "c").unwrap();
        fs::write(format!("{readable}/d.md"), "d").unwrap();
        let after = settled().await;
        handle.close().await;
        object([
            ("errors", Value::Array(errors.take())),
            ("atStart", at_start),
            ("written", written),
            ("opened", opened),
            ("after", after),
        ])
    })
    .unwrap()
}

#[test]
fn a_folder_that_cannot_be_read_costs_one_error_and_nothing_else() {
    let probe = TempDir::new().unwrap();
    if fs::metadata(probe.path()).unwrap().uid() == 0 {
        eprintln!("skipped: root reads a folder without read permission");
        return;
    }
    let fixture = std::path::Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-goals/W12-DATA1/locked.json"
    ));
    assert_replay(fixture, |_| Outcome::ok(watch_beside_a_locked_folder()));
}
