//! The product's file-watch backend and symbolic links, against what the original's trigger
//! reported (`fixtures/sb-app/W10-BOOT1/record-check.ts`).

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::rc::Rc;

use sb_app::core::file_watch_backend::NativeFileWatchBackend;
use sb_contracts::daemon::daemon_types::{BaseTriggerDef, FileWatchTriggerDef, ITrigger};
use sb_daemon::daemon::triggers::file_watch_trigger::{
    EventSink, FileWatch, FileWatchBackend, FileWatchTrigger, WatchEvent, WatchOptions,
};
use sb_js::json::Value;
use sb_replay::TempDir;
use sb_rt::{Task, date_now, sleep};

/// The product's backend, telling when it is ready and what went wrong last.
struct Announced(Task<()>, Rc<RefCell<Option<String>>>);

impl FileWatchBackend for Announced {
    fn watch(&self, root: &str, options: WatchOptions, sink: EventSink) -> Rc<dyn FileWatch> {
        let (ready, failed) = (self.0.clone(), self.1.clone());
        let sink: EventSink = Rc::new(move |event| {
            match &event {
                WatchEvent::Ready => ready.settle(()),
                WatchEvent::Error(message) => *failed.borrow_mut() = Some(message.clone()),
                _ => {}
            }
            sink(event);
        });
        NativeFileWatchBackend.watch(root, options, sink)
    }
}

fn text(value: &Value) -> String {
    value.as_str().unwrap().to_string_lossy()
}

fn list(value: &Value) -> &[Value] {
    value.as_array().unwrap()
}

fn run(base: &str, op: &[Value]) {
    let path = sb_js::path::join(&[base, &text(&op[1])]);
    let second = || sb_js::path::join(&[base, &text(&op[2])]);
    match text(&op[0]).as_str() {
        "mkdir" => fs::create_dir_all(path).unwrap(),
        "rm" if fs::symlink_metadata(&path).unwrap().is_dir() => {
            fs::remove_dir_all(path).unwrap();
        }
        // A link to a folder is a folder to remove on Windows.
        "rm" => fs::remove_file(&path)
            .or_else(|e| {
                if cfg!(windows) {
                    fs::remove_dir(&path)
                } else {
                    Err(e)
                }
            })
            .unwrap(),
        "append" => {
            let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
            file.write_all(b"more").unwrap();
        }
        "link" => sb_log::node_fs::symlink(&path, &second()).unwrap(),
        "rename" => fs::rename(path, second()).unwrap(),
        "write" => {
            fs::create_dir_all(sb_js::path::dirname(&path)).unwrap();
            fs::write(path, "x").unwrap();
        }
        other => panic!("{other}"),
    }
}

/// What was reported from `from` on; a new file's own writing may or may not be told apart from
/// its making.
fn seen(trigger: &FileWatchTrigger, base: &str, from: usize) -> BTreeSet<String> {
    let all: BTreeSet<String> = trigger.get_pending_events()[from..]
        .iter()
        .filter(|event| !event.path.contains(SETTLED))
        .map(|event| {
            let path = event
                .path
                .strip_prefix(base)
                .unwrap()
                .trim_start_matches(std::path::MAIN_SEPARATOR);
            format!("{} {path}", event.event.as_str())
        })
        .collect();
    let made = |e: &str| {
        e.strip_prefix("change ")
            .is_some_and(|path| all.contains(&format!("add {path}")))
    };
    all.iter().filter(|e| !made(e)).cloned().collect()
}

const SETTLED: &str = "settled-";

/// Files of the test's own, each written once the last was reported: what was still on its way,
/// a held `unlink` included, is reported before the last of them. A root that is a file has
/// nowhere to write to, and one that holds a link to itself reports each file so often that the
/// trigger's buffer would fill.
async fn settle(trigger: &FileWatchTrigger, base: &str) {
    let root = sb_js::path::join(&[base, "root"]);
    if !Path::new(&root).is_dir() || Path::new(&format!("{root}/loop")).exists() {
        return;
    }
    for at in 0..5 {
        let name = format!("{SETTLED}{}-{at}.cs", trigger.get_pending_events().len());
        let path = sb_js::path::join(&[&root, &name]);
        fs::write(&path, "x").unwrap();
        let deadline = date_now() + 60_000.0;
        let mut waited = 0;
        while !trigger.get_pending_events().iter().any(|e| e.path == path) {
            assert!(date_now() < deadline, "{path} was not reported");
            sleep(20.0).await;
            // A poller that has not yet taken its first look counts the file as already there,
            // until the folder changes again.
            waited += 1;
            if waited % 100 == 0 {
                fs::write(format!("{path}.{SETTLED}{waited}"), "x").unwrap();
            }
        }
    }
}

async fn replay(name: &str, input: &Value, expected: &Value) {
    let temp = TempDir::new().unwrap();
    let base = temp.path();
    // The system reports what changed under the long names of the folders.
    #[cfg(windows)]
    let base = sb_log::node_fs::canonicalize(&base)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    for op in list(input.get("setup").unwrap()) {
        run(&base, list(op));
    }
    let def = FileWatchTriggerDef {
        base: BaseTriggerDef {
            name: "watch".into(),
            action: "look".into(),
            timeout: None,
            enabled: None,
            cooldown: None,
        },
        path: sb_js::path::join(&[&base, "root"]),
        pattern: None,
        debounce: Some(50.0),
        ignore: None,
        recursive: input.get("recursive").unwrap().as_bool(),
    };
    let ready = Task::pending();
    let failed = Rc::new(RefCell::new(None));
    let backend = Announced(ready.clone(), failed.clone());
    let trigger = FileWatchTrigger::new(&def, &backend).unwrap();
    ready.await;
    // The system may still tell of the setup's own writes; those are no step's.
    settle(&trigger, &base).await;
    let error = failed
        .take()
        .map(|message| message.replace(&base, "<base>"));
    let at_start = expected.get("atStart").unwrap().as_str();
    assert_eq!(error, at_start.map(|m| m.to_string_lossy()), "{name}");
    let steps = list(input.get("steps").unwrap());
    for (at, step) in steps.iter().enumerate() {
        let from = trigger.get_pending_events().len();
        for op in list(step) {
            run(&base, list(op));
        }
        let expected: BTreeSet<String> = list(&list(expected.get("seen").unwrap())[at])
            .iter()
            .map(text)
            // Recorded with `/`; a trigger writes the system's own separator.
            .map(|said| match said.split_once(' ') {
                Some((event, path)) => format!("{event} {}", sb_js::path::join(&[path])),
                None => said,
            })
            .collect();
        let fence = sb_js::path::join(&["root", &format!("fence-{at}.cs")]);
        if expected.contains(&format!("add {fence}")) {
            fs::write(format!("{base}/{fence}"), "x").unwrap();
        }
        let deadline = date_now() + 60_000.0;
        while !seen(&trigger, &base, from).is_superset(&expected) && date_now() < deadline {
            sleep(20.0).await;
        }
        settle(&trigger, &base).await;
        assert_eq!(seen(&trigger, &base, from), expected, "{name}, step {at}");
    }
    let state = expected.get("state").unwrap();
    assert_eq!(trigger.get_state().as_str(), text(state), "{name}");
    trigger.dispose().unwrap().await.unwrap();
}

fn replay_all(op: &str) {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-app/W10-BOOT1/check.json"
    );
    let mut replayed = 0;
    for case in sb_replay::load_here(Path::new(path)).unwrap() {
        // How deep a link to its own folder is followed is the system's.
        let own = case.name.ends_with("a link to the folder it is in");
        if case.op != op || (own && !cfg!(target_os = "linux")) {
            continue;
        }
        let sb_replay::Outcome::Ok(expected) = &case.expect else {
            panic!("{} threw", case.name);
        };
        let (name, input, expected) = (case.name.clone(), case.input.clone(), expected.clone());
        // Names the case a run ends in: a step that never settles says no more than its file.
        eprintln!("case {name}");
        sb_rt::run(async move { replay(&name, &input, &expected).await }).unwrap();
        replayed += 1;
    }
    assert!(replayed >= 13);
}

#[test]
fn links_are_followed_as_the_original_s_trigger_follows_them() {
    replay_all("links");
}

const POLLING: &str = "SB_CHECK_POLLING_CHILD";

/// Runs `test` of this binary again with `CHOKIDAR_USEPOLLING` set, which is read off the
/// process. Says whether this is that process.
fn in_a_polling_process(test: &str) -> bool {
    if std::env::var_os(POLLING).is_some() {
        return true;
    }
    let run = std::process::Command::new(std::env::current_exe().unwrap())
        .args([test, "--exact", "--nocapture"])
        .envs([(POLLING, "1"), ("CHOKIDAR_USEPOLLING", "1")])
        .env_remove("CHOKIDAR_INTERVAL")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&run.stdout) + String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "{said}");
    assert!(said.contains("1 passed"), "{said}");
    false
}

/// At `fs.watchFile`'s own 5007 ms each of these steps would wait for its round, 40 of them well
/// over three minutes; at `chokidar`'s 100 ms they are done in one.
#[test]
fn polling_follows_links_too_at_the_interval_chokidar_has_by_default() {
    if !in_a_polling_process("polling_follows_links_too_at_the_interval_chokidar_has_by_default") {
        return;
    }
    let from = date_now();
    replay_all("polling");
    assert!(date_now() - from < 150_000.0);
}
