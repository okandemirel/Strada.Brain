//! The sync pipeline against cases recorded from the original
//! (`fixtures/sb-codeintel/W3-CI2/pipeline.ts`). One test: it sets `PATH` for a fake git.

#![allow(clippy::unwrap_used)]

mod common;
mod world;

use std::cell::RefCell;
use std::rc::Rc;

use common::{b, j, s};
use sb_codeintel::intelligence::framework::framework_drift::drift_report_json;
use sb_codeintel::intelligence::framework::framework_knowledge_store::FrameworkKnowledgeStore;
use sb_codeintel::intelligence::framework::framework_sync_pipeline::*;
use sb_codeintel::intelligence::framework::framework_types::*;
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_js::json::Value;
use sb_log::{create_logger, get_logger};
use sb_replay::{Outcome, TempDir, object};
use sb_rt::Task;
use sb_sqlite::Db;
use world::*;

/// Nothing here starts a watcher.
struct NoWatch;

impl WatchFactory for NoWatch {
    fn watch(&self, _: &[String], _: fn(&str) -> bool, _: bool, _: bool) -> Rc<dyn PackageWatcher> {
        struct Closed;
        impl PackageWatcher for Closed {
            fn on(&self, _: &str, _: Rc<dyn Fn(&str)>) {}
            fn close(&self) -> Task<()> {
                let done = Task::pending();
                done.settle(());
                done
            }
        }
        Rc::new(Closed)
    }
}

const DAY: f64 = 86_400_000.0;

/// `"validatedAt"` and the times a run stamped, as the recorder masks them.
fn mask(v: &Value, roots: &[String]) -> Value {
    match v {
        Value::String(t) => {
            let mut t = t.to_string_lossy();
            for root in roots {
                t = common::masked(&t, root, &[]);
            }
            let t = replace_all(&t, r"\.clone-\d+-\d+", ".clone-N");
            let t = replace_all(
                &t,
                r#""extractedAt":1[5-9]\d{11}"#,
                "\"extractedAt\":\"$$NOW\"",
            );
            Value::from(replace_all(&t, "fingerprint [0-9a-f]{12}", "fingerprint F").as_str())
        }
        Value::Number(n) if *n > 1.5e12 => s("$NOW"),
        Value::Array(items) => list(items.iter().map(|i| mask(i, roots))),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| {
                    let v = if k.to_string_lossy() == "validatedAt" {
                        s("$NOW")
                    } else {
                        mask(v, roots)
                    };
                    (k.clone(), v)
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

fn dump(root: &str) -> Value {
    let c = sb_sqlite::open_existing_database(&format!("{root}/knowledge.db"), false).unwrap();
    list(TABLES.map(|t| {
        let rows = sb_sqlite::all(&c, &format!("SELECT * FROM {t} ORDER BY rowid"), &[]).unwrap();
        list([s(t), list(rows.into_iter().map(Value::Object))])
    }))
}

/// `PATH` while a world without git runs.
fn set_path(path: &str) {
    // SAFETY: one test in this binary, and no other thread reads the environment here.
    #[allow(unsafe_code, clippy::disallowed_methods)]
    unsafe {
        std::env::set_var("PATH", path);
    }
}

fn run_world(input: &Value) -> Value {
    let path = std::env::var("PATH").unwrap();
    if input.get("noGit").is_some() {
        set_path("/nothing");
    }
    let seen = run_steps(input);
    set_path(&path);
    seen
}

/// A path of a case in the world's folder. Windows has two spellings, and the store tells
/// sources apart by theirs: it is the one of `path.join`, which a clone's path has.
fn placed(path: &str, root: &str) -> String {
    let path = path.replace("$T", root);
    if cfg!(windows) {
        sb_js::path::join(&[&path])
    } else {
        path
    }
}

fn run_steps(input: &Value) -> Value {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    write_tree(&root, input.get("files").unwrap());
    std::fs::create_dir_all(format!("{root}/project")).unwrap();
    // SAFETY: one test in this binary, and no other thread reads the environment here.
    #[allow(unsafe_code, clippy::disallowed_methods)]
    unsafe {
        std::env::set_var("FAKE_GIT_REPOS", format!("{root}/repos"));
    }
    let early = |v: &Value| optional(v).map(|p| placed(&p, &root));
    let deps_in = input.get("deps").unwrap();
    let dep = |k: &str| deps_in.get(k).and_then(&early);
    let deps = StradaDepsStatus {
        core_path: dep("core").map(Into::into),
        modules_path: dep("modules").map(Into::into),
        mcp_path: dep("mcp"),
        ..StradaDepsStatus::default()
    };
    let setting = |k: &str| input.get("config").and_then(|c| c.get(k));
    let config = FrameworkSyncConfig {
        boot_sync: true,
        watch_enabled: setting("watchEnabled") != Some(&b(false)),
        watch_debounce_ms: setting("watchDebounceMs").map_or(100_000.0, sb_replay::to_number),
        git_fallback_enabled: setting("gitFallbackEnabled") == Some(&b(true)),
        git_cache_dir: format!("{root}/cache"),
        git_cache_max_age_ms: setting("gitCacheMaxAgeMs").map_or(DAY, sb_replay::to_number),
        max_drift_score: 100.0,
    };
    let steps = array(input.get("steps").unwrap()).to_vec();
    let at = {
        let root = root.clone();
        move |v: &Value| optional(v).map(|p| placed(&p, &root))
    };

    sb_rt::run(async move {
        let store = Rc::new(
            FrameworkKnowledgeStore::new(Db::spawn().unwrap(), &format!("{root}/knowledge.db"))
                .unwrap(),
        );
        store.initialize().unwrap();
        let mut deps = deps;
        let project = format!("{root}/project");
        let make = |deps: &StradaDepsStatus| {
            FrameworkSyncPipeline::new(
                Rc::clone(&store),
                config.clone(),
                deps.clone(),
                Some(&project),
                Rc::new(NoWatch),
            )
        };
        let mut pipeline = make(&deps);
        let heard: Rc<RefCell<Vec<Value>>> = Rc::default();
        let mut listeners: Vec<(String, Box<dyn Fn()>)> = Vec::new();
        let mut logged = get_logger().unwrap().ring_buffer().len();
        let mut seen = Vec::new();
        for step in &steps {
            let step = array(step);
            let op = text(&step[0]);
            let a = &step[1..];
            let arg = |i: usize| a.get(i).cloned().unwrap_or(Value::Null);
            let report = |r: &_| drift_report_json(r);
            let out = if disk(&root, &op, a) {
                Value::Null
            } else {
                match op.as_str() {
                    "boot" => match pipeline.clone().boot_sync().await {
                        Ok(result) => list(result.reports.iter().map(report)),
                        Err(e) => object([("err", s(&e.to_string()))]),
                    },
                    "sync" => match pipeline.clone().sync_package(text(&arg(0))).await {
                        Ok(found) => found.as_ref().map_or(Value::Null, report),
                        Err(e) => object([("err", s(&e.to_string()))]),
                    },
                    "watch" => {
                        pipeline.clone().start_watcher().await;
                        Value::Null
                    }
                    "event" => {
                        pipeline.handle_watch_event(&at(&arg(0)).unwrap());
                        Value::Null
                    }
                    "flush" => {
                        pipeline.clone().flush_pending_sync().await;
                        Value::Null
                    }
                    "stop" => {
                        pipeline.clone().stop().await;
                        Value::Null
                    }
                    "sleep" => {
                        sb_rt::sleep(sb_replay::to_number(&arg(0))).await;
                        Value::Null
                    }
                    "depend" => {
                        let path = at(&arg(1));
                        pipeline.clone().stop().await;
                        match text(&arg(0)).as_str() {
                            "core" => deps.core_path = path.clone().map(Into::into),
                            "modules" => deps.modules_path = path.clone().map(Into::into),
                            _ => deps.mcp_path.clone_from(&path),
                        }
                        pipeline = make(&deps);
                        path.map_or(Value::Null, |p| s(&p))
                    }
                    "listen" => {
                        let name = text(&arg(0));
                        let heard = Rc::clone(&heard);
                        let of = name.clone();
                        let unlisten = pipeline.on_snapshot_stored(Rc::new(move |package| {
                            heard.borrow_mut().push(list([s(&of), s(package)]));
                            if of == "boom" {
                                Err(format!("no {package}"))
                            } else {
                                Ok(())
                            }
                        }));
                        listeners.push((name, unlisten));
                        Value::Null
                    }
                    "unlisten" => {
                        let name = text(&arg(0));
                        listeners.iter().find(|(n, _)| *n == name).unwrap().1();
                        Value::Null
                    }
                    "dump" => dump(&root),
                    other => panic!("no op {other}"),
                }
            };
            let binding = pipeline.get_source_binding();
            let all = get_logger().unwrap().ring_buffer();
            let log = list(
                all[logged..]
                    .iter()
                    .map(|e| list([s(e.level.name()), j(&e.message)])),
            );
            logged = all.len();
            let entry = object([
                ("out", out),
                ("log", log),
                ("heard", list(heard.borrow_mut().drain(..))),
                (
                    "paths",
                    list(
                        ["core", "modules", "mcp"]
                            .map(|p| (binding.resolve)(p).map_or(Value::Null, |p| s(&p))),
                    ),
                ),
            ]);
            seen.push(mask(&entry, std::slice::from_ref(&root)));
        }
        pipeline.stop().await;
        store.close().unwrap();
        list(seen)
    })
    .unwrap()
}

#[test]
fn the_pipeline_replays() {
    let logs = TempDir::new().unwrap();
    let _git = fake_git();
    create_logger("debug", &logs.join("w3ci2p.log")).unwrap();
    for file in ["pipeline.json", "check_pipeline.json"] {
        replay_worlds(&fixtures().join(file), |case| {
            if case.op == "ignored" {
                return Outcome::ok(list(
                    array(&case.input)
                        .iter()
                        .map(|p| b(is_framework_watch_ignored(&text(p)))),
                ));
            }
            Outcome::ok(run_world(&case.input))
        });
    }
}
