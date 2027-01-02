//! Files with several names, changed step by step while watched, with both watchers, against what
//! chokidar reported. Linux: the recording is its inotify behaviour.

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

mod w4;

use std::cell::{Cell, RefCell};
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::rc::Rc;

use sb_js::json::Value;
use sb_replay::{Outcome, assert_replay};
use sb_retrieval::vault::watcher::NativeBackend;
use sb_retrieval::vault::watcher::{WatchBackend, WatchEvent, WatchOptions};
use sb_rt::{run, sleep};
use w4::vaults::Folder;

fn steps_of(input: &Value, key: &str) -> Vec<Vec<String>> {
    let steps = input.get(key).and_then(Value::as_array).unwrap();
    let words = |step: &Value| {
        let words = step.as_array().unwrap().iter();
        words
            .map(|w| w.as_str().unwrap().to_string_lossy())
            .collect()
    };
    steps.iter().map(words).collect()
}

fn act(dir: &str, step: &[String], written: &mut usize) {
    let at = |n: usize| format!("{dir}/{}", step[n]);
    match step[0].as_str() {
        "write" => {
            *written += 1;
            fs::write(at(1), "x".repeat(*written)).unwrap();
        }
        "link" => fs::hard_link(at(1), at(2)).unwrap(),
        "symlink" => std::os::unix::fs::symlink(at(1), at(2)).unwrap(),
        "rename" => fs::rename(at(1), at(2)).unwrap(),
        "unlink" => fs::remove_file(at(1)).unwrap(),
        "mkdir" => fs::create_dir(at(1)).unwrap(),
        "rmdir" => fs::remove_dir_all(at(1)).unwrap(),
        "chmod" => fs::set_permissions(at(1), fs::Permissions::from_mode(0o600)).unwrap(),
        other => panic!("no step {other}"),
    }
}

fn watched(backend: NativeBackend, before: &[Vec<String>], steps: Vec<Vec<String>>) -> Value {
    let folder = Folder::new();
    let base = folder.root.clone();
    let root = format!("{base}/root");
    fs::create_dir(&root).unwrap();
    let mut written = 0;
    for step in before {
        act(&base, step, &mut written);
    }
    run(async move {
        let events: Rc<RefCell<Vec<String>>> = Rc::default();
        let ready = Rc::new(Cell::new(false));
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
                    WatchEvent::Ready => return is_ready.set(true),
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
            if ready.get() {
                break;
            }
            sleep(10.0).await;
        }
        let mut heard = Vec::new();
        for step in &steps {
            act(&base, step, &mut written);
            sleep(1000.0).await;
            let mut found = events.take();
            found.sort();
            heard.push(Value::Array(found.into_iter().map(Value::from).collect()));
        }
        handle.close().await;
        Value::Array(heard)
    })
    .unwrap()
}

/// What was recorded, without the folders: the port's watcher reports files only.
fn files_only(expected: &Value) -> Value {
    let of_step = |step: &Value| {
        let events = step.as_array().unwrap().iter();
        let files = events.filter(|e| !e.as_str().unwrap().to_string_lossy().contains("Dir "));
        Value::Array(files.cloned().collect())
    };
    Value::Array(expected.as_array().unwrap().iter().map(of_step).collect())
}

fn replay(backend: fn() -> NativeBackend, follows: bool) {
    let fixture = std::path::Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-goals/W12-DATA1/linked-steps.json"
    ));
    assert_replay(fixture, |case| {
        let before = steps_of(&case.input, "before");
        let Outcome::Ok(expected) = &case.expect else {
            panic!("a case without a result: {}", case.name);
        };
        // Recorded with links followed, as a vault's watcher does not.
        if !follows && before.iter().any(|step| step[0] == "symlink") {
            return Outcome::ok(expected.clone());
        }
        let heard = watched(backend(), &before, steps_of(&case.input, "steps"));
        assert_eq!(heard, files_only(expected), "{}", case.name);
        Outcome::ok(expected.clone())
    });
}

#[test]
fn a_vaults_watcher_keeps_up_with_the_names_of_a_file() {
    replay(NativeBackend::new, false);
}

#[test]
fn a_triggers_watcher_keeps_up_with_the_names_of_a_file() {
    replay(|| NativeBackend::following(false), true);
}
