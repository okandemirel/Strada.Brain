//! `daemon/triggers/file-watch-trigger.real-watcher.test.ts`: real files under a real
//! watcher, the vault's native one standing in for `chokidar`. Recorded on Linux; macOS and
//! Windows watch by other means and run these there.

#![allow(clippy::unwrap_used)]

use std::fs;
use std::rc::Rc;

use sb_contracts::daemon::daemon_types::{
    BaseTriggerDef, FileWatchTriggerDef, HeartbeatTriggerDef, ITrigger,
};
use sb_daemon::daemon::heartbeat_parser::parse_heartbeat_file;
use sb_daemon::daemon::triggers::file_watch_trigger::{
    EventSink, FileWatch, FileWatchBackend, FileWatchTrigger, WatchEvent, WatchOptions,
};
use sb_replay::TempDir;
use sb_retrieval::vault::watcher as native;
use sb_retrieval::vault::watcher::WatchBackend;
use sb_rt::{Task, date_now, sleep};

struct Adapter;

struct Handle(Rc<dyn native::WatchHandle>);

impl FileWatch for Handle {
    fn close(&self) -> Task<()> {
        self.0.close()
    }
}

impl FileWatchBackend for Adapter {
    fn watch(&self, root: &str, options: WatchOptions, sink: EventSink) -> Rc<dyn FileWatch> {
        let ignored = options.ignored;
        let watching = native::NativeBackend::new().watch(
            root,
            native::WatchOptions {
                use_polling: false,
                interval: None,
                ignored: Rc::new(move |path, _| ignored(path)),
            },
            Rc::new(move |event| {
                sink(match event {
                    native::WatchEvent::Add(path) => WatchEvent::Add(path),
                    native::WatchEvent::Change(path) => WatchEvent::Change(path),
                    native::WatchEvent::Unlink(path) => WatchEvent::Unlink(path),
                    native::WatchEvent::Error { message, .. } => WatchEvent::Error(message),
                    native::WatchEvent::Ready => WatchEvent::Ready,
                });
            }),
        );
        Rc::new(Handle(watching))
    }
}

/// Long enough for a stray event written before the sentinel to be buffered too.
const SETTLE_MS: f64 = 600.0;

fn make_tree(dirs: &[&str], under: &str) -> (TempDir, String) {
    let temp = TempDir::new().unwrap();
    let base = if under.is_empty() {
        temp.path()
    } else {
        temp.join(under)
    };
    fs::create_dir_all(&base).unwrap();
    for dir in dirs {
        fs::create_dir_all(format!("{base}/{dir}")).unwrap();
    }
    (temp, base)
}

fn buffered(trigger: &FileWatchTrigger) -> Vec<String> {
    let events = trigger.get_pending_events().into_iter();
    events.map(|e| e.path).collect()
}

async fn wait_until(trigger: &FileWatchTrigger, path: &str, timeout_ms: f64) -> bool {
    let deadline = date_now() + timeout_ms;
    while date_now() < deadline {
        if buffered(trigger).iter().any(|p| p == path) {
            return true;
        }
        sleep(20.0).await;
    }
    buffered(trigger).iter().any(|p| p == path)
}

/// The trigger exposes no "ready": write probes until one is delivered.
async fn until_watching(trigger: &FileWatchTrigger, dir: &str) {
    for i in 0..50 {
        // As the watcher names it: `path.join`.
        let probe = sb_js::path::join(&[dir, &format!("probe-{i}.cs")]);
        fs::write(&probe, "probe").unwrap();
        if wait_until(trigger, &probe, 200.0).await {
            return;
        }
    }
    let seen = buffered(trigger);
    panic!("watcher on {dir} never delivered a probe; it holds {seen:?}");
}

/// Writes the ignored files, then the sentinel; the names buffered once things settle,
/// without the probes.
async fn write_and_collect(
    trigger: &FileWatchTrigger,
    root: &str,
    ignored_files: &[&str],
    sentinel: &str,
) -> Vec<String> {
    for rel in ignored_files {
        let file = format!("{root}/{rel}");
        fs::create_dir_all(sb_js::path::dirname(&file)).unwrap();
        fs::write(file, "noise").unwrap();
    }
    let sentinel_path = sb_js::path::join(&[root, sentinel]);
    fs::write(&sentinel_path, "real").unwrap();
    assert!(wait_until(trigger, &sentinel_path, 10_000.0).await);
    sleep(SETTLE_MS).await;
    let names = buffered(trigger);
    let names = names.iter().map(|p| sb_js::path::basename(p).to_owned());
    names.filter(|n| !n.starts_with("probe-")).collect()
}

fn watch_from_heartbeat(markdown: &str, project_root: &str) -> FileWatchTrigger {
    let defs = parse_heartbeat_file(markdown, None);
    let Some(HeartbeatTriggerDef::FileWatch(def)) = defs.into_iter().next() else {
        panic!("no file-watch trigger");
    };
    // stage-daemon hands the trigger an absolute path the same way.
    let path = sb_js::path::resolve(&[project_root, &def.path], || "/".to_owned());
    let def = FileWatchTriggerDef {
        path,
        debounce: Some(10.0),
        ..def
    };
    FileWatchTrigger::new(&def, &Adapter).unwrap()
}

fn only(names: &[String], wanted: &str) {
    assert!(names.iter().any(|n| n == wanted), "{names:?}");
    assert!(names.iter().all(|n| n == wanted), "{names:?}");
}

async fn dispose(trigger: &FileWatchTrigger) {
    trigger.dispose().unwrap().await.unwrap();
}

#[test]
fn file_watch_trigger_ignore_patterns_under_the_installed_chokidar_never_buffers_a_git_node_modules_or_d_ts_write_under_the_parser_s_default_ignore_list()
 {
    let (_temp, root) = make_tree(&[".git/refs", "node_modules/pkg", "src"], "");
    sb_rt::run(async move {
        let trigger = watch_from_heartbeat(
            "### Watch project\n- type: file-watch\n- path: .\n- action: review the change\n",
            &root,
        );
        until_watching(&trigger, &format!("{root}/src")).await;
        let seen = write_and_collect(
            &trigger,
            &root,
            &[
                ".git/index",
                ".git/refs/HEAD",
                "node_modules/pkg/b.js",
                "src/types.d.ts",
            ],
            "src/real.ts",
        )
        .await;
        only(&seen, "real.ts");
        dispose(&trigger).await;
    })
    .unwrap();
}

#[test]
fn file_watch_trigger_ignore_patterns_under_the_installed_chokidar_honours_an_ignore_line_s_globs_meta_library_and_keeps_the_built_in_git_and_node_modules_exclusions()
 {
    let (_temp, root) = make_tree(
        &[
            "Library/Cache",
            "Assets/Scripts",
            ".git",
            "node_modules/pkg",
        ],
        "",
    );
    sb_rt::run(async move {
        let trigger = watch_from_heartbeat(
            "### Watch Unity\n- type: file-watch\n- path: .\n- ignore: *.meta, Library/**\n- action: check scripts\n",
            &root,
        );
        until_watching(&trigger, &format!("{root}/Assets/Scripts")).await;
        let seen = write_and_collect(
            &trigger,
            &root,
            &[
                "Library/Cache/a.bin",
                "Library/top.asset",
                "Assets/Scripts/Foo.cs.meta",
                ".git/HEAD",
                "node_modules/pkg/b.js",
            ],
            "Assets/Scripts/Foo.cs",
        )
        .await;
        only(&seen, "Foo.cs");
        dispose(&trigger).await;
    })
    .unwrap();
}

#[test]
fn file_watch_trigger_ignore_patterns_under_the_installed_chokidar_judges_patterns_relative_to_the_watch_root_so_a_root_inside_a_directory_the_list_names_is_still_watched()
 {
    let (_temp, root) = make_tree(&["Assets", "Library"], "node_modules/Library/Game");
    sb_rt::run(async move {
        let def = FileWatchTriggerDef {
            base: BaseTriggerDef {
                name: "game".to_owned(),
                action: "check".into(),
                timeout: None,
                enabled: None,
                cooldown: None,
            },
            path: root.clone(),
            pattern: None,
            debounce: Some(10.0),
            recursive: None,
            ignore: Some(vec!["Library/**".to_owned(), "node_modules".to_owned()]),
        };
        let trigger = FileWatchTrigger::new(&def, &Adapter).unwrap();
        until_watching(&trigger, &format!("{root}/Assets")).await;
        let seen =
            write_and_collect(&trigger, &root, &["Library/cache.bin"], "Assets/Player.cs").await;
        assert!(seen.iter().any(|n| n == "Player.cs"), "{seen:?}");
        assert!(!seen.iter().any(|n| n == "cache.bin"), "{seen:?}");
        dispose(&trigger).await;
    })
    .unwrap();
}
