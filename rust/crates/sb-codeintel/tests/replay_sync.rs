//! The `sync` command against cases recorded from the original
//! (`fixtures/sb-codeintel/W3-CI2/sync.ts`). One test: it sets the environment and the working
//! directory.

#![allow(clippy::unwrap_used)]

mod common;
mod world;

use std::cell::RefCell;
use std::rc::Rc;

use common::{b, s};
use sb_codeintel::intelligence::strada_api_sync::*;
use sb_js::json::Value;
use sb_replay::{Outcome, TempDir, assert_replay, object, to_number};
use world::*;

#[derive(Default)]
struct Lines(RefCell<Vec<(&'static str, String)>>);

impl Console for Lines {
    fn log(&self, line: &str) {
        self.0.borrow_mut().push(("log", line.to_owned()));
    }

    fn error(&self, line: &str) {
        self.0.borrow_mut().push(("error", line.to_owned()));
    }
}

fn mask(line: &str, root: &str) -> String {
    let line = line.replace(root, "$T");
    let line = replace_all(&line, r"\.clone-\d+-\d+", ".clone-N");
    replace_all(
        &line,
        r#""validatedAt": "[^"]*""#,
        "\"validatedAt\": \"$$NOW\"",
    )
}

#[allow(unsafe_code, clippy::disallowed_methods)]
fn set_env(name: &str, value: Option<&str>) {
    // SAFETY: one test in this binary, and no other thread reads the environment here.
    unsafe {
        match value {
            Some(value) => std::env::set_var(name, value),
            None => std::env::remove_var(name),
        }
    }
}

fn options(v: &Value, root: &str) -> SyncOptions {
    let text_of = |k: &str| v.get(k).and_then(optional);
    let flag = |k: &str| v.get(k) == Some(&b(true));
    SyncOptions {
        core_path: text_of("corePath").unwrap_or_default().replace("$T", root),
        dry_run: flag("dryRun"),
        apply: flag("apply"),
        json: flag("json"),
        max_drift_score: v.get("maxDriftScore").map(to_number),
        fail_on_warnings: flag("failOnWarnings"),
        package_filter: text_of("packageFilter"),
        sync_all: flag("syncAll"),
        git_fallback: flag("gitFallback"),
    }
}

fn run_world(input: &Value) -> Value {
    let dir = TempDir::new().unwrap();
    let root = std::fs::canonicalize(dir.path())
        .unwrap()
        .to_string_lossy()
        .into_owned();
    write_tree(&root, input.get("files").unwrap());
    std::fs::create_dir_all(format!("{root}/work")).unwrap();
    set_env("FAKE_GIT_REPOS", Some(&format!("{root}/repos")));
    set_env("STRADA_HOME", Some(&format!("{root}/home")));
    set_env("HOME", Some(&format!("{root}/user")));
    for name in ["STRADA_CORE_PATH", "STRADA_MODULES_PATH", "STRADA_MCP_PATH"] {
        let value = input
            .get("env")
            .and_then(|e| e.get(name))
            .map(|v| text(v).replace("$T", &root));
        set_env(name, value.as_deref());
    }
    let before = std::env::current_dir().unwrap();
    std::env::set_current_dir(format!("{root}/work")).unwrap();

    let mut seen = Vec::new();
    for step in array(input.get("steps").unwrap()) {
        let step = array(step);
        let op = text(&step[0]);
        let a = &step[1..];
        if disk(&root, &op, a) {
            continue;
        }
        if op == "list" {
            let found = std::fs::read_dir(format!("{root}/{}", text(&a[0])));
            seen.push(found.map_or(Value::Null, |entries| {
                let mut names: Vec<String> = entries
                    .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect();
                names.sort();
                list(names.iter().map(|n| s(n)))
            }));
            continue;
        }
        let console = Rc::new(Lines::default());
        let asked = options(&a[0], &root);
        let shared: Rc<dyn Console> = console.clone();
        let result = sb_rt::run(run_sync_command(asked, shared)).unwrap();
        let lines = list(
            console
                .0
                .borrow()
                .iter()
                .map(|(stream, line)| list([s(stream), s(&mask(line, &root))])),
        );
        let (thrown, failed) = match result {
            Ok(failed) => (Value::Null, failed),
            Err(e) => (s(&mask(&e.to_string(), &root)), false),
        };
        seen.push(object([
            ("lines", lines),
            ("thrown", thrown),
            ("failed", b(failed)),
        ]));
    }
    std::env::set_current_dir(before).unwrap();
    list(seen)
}

#[test]
fn the_sync_command_replays() {
    let _git = fake_git();
    set_env("LOG_LEVEL", Some("error"));
    let logs = TempDir::new().unwrap();
    let files = ["sync.json", "check_sync.json"].map(|f| fixtures().join(f));
    // The command opens its log file in the working directory.
    std::env::set_current_dir(logs.path()).unwrap();
    for file in files {
        assert_replay(&file, |case| Outcome::ok(run_world(&case.input)));
    }
}
