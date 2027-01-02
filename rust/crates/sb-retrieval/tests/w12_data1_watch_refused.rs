//! The system refuses every watch: the vault watcher logs it as `src/vault/watcher.ts` does,
//! starts all the same, and reports nothing.

#![allow(clippy::unwrap_used)]

mod w4;

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::vault::vault_interface::IVault as _;
use sb_js::json::{Value, parse};
use sb_replay::TempDir;
use sb_retrieval::vault::unity_project_vault::UnityProjectVault;
use sb_retrieval::vault::watcher::{
    BatchRun, NativeBackend, OnBatch, VaultWatcher, VaultWatcherOptions,
};
use sb_rt::{run, sleep};
use w4::vaults::{Embedding, Folder, Vectors, paths, unity_deps};

const DEGRADED: &str = "[VaultWatcher] file watching is degraded; changes under this root may not be reindexed until the next sync (raise the OS watch limit or set VAULT_WATCH_POLL_INTERVAL_MS)";

/// The watcher's own lines about `root`: level, message and what came with it.
fn said(log: &str, root: &str) -> Vec<(String, String, String, Option<f64>)> {
    std::fs::read_to_string(log)
        .unwrap()
        .lines()
        .filter_map(|line| {
            let line = parse(line).unwrap();
            let text = |key: &str| {
                let found = line.as_object().and_then(|o| o.get(key));
                found
                    .and_then(Value::as_str)
                    .map(|s| s.to_string_lossy())
                    .unwrap_or_default()
            };
            (text("op") == "watcher-error" && text("root") == root).then(|| {
                let count = line.as_object().and_then(|o| o.get("count"));
                let what = format!("{} {}", text("code"), text("error"));
                (
                    text("level"),
                    text("message"),
                    what,
                    count.and_then(Value::as_number),
                )
            })
        })
        .collect()
}

#[test]
fn a_refused_watch_is_logged_and_the_watcher_still_starts_and_stops() {
    let logs = TempDir::new().unwrap();
    let log = logs.join("log.txt");
    sb_log::create_logger("debug", &log).unwrap();
    for (code, message) in [
        (
            "ENOSPC",
            "ENOSPC: System limit for number of file watchers reached, watch",
        ),
        ("EMFILE", "EMFILE: too many open files, watch"),
    ] {
        let folder = Folder::new();
        folder.write("Assets/Scripts/Player.cs", "class Player {}");
        let root = folder.root.clone();
        run(async move {
            let batches: Rc<RefCell<Vec<String>>> = Rc::default();
            let into = batches.clone();
            let on_batch: OnBatch = Rc::new(move |paths| {
                into.borrow_mut().extend(paths);
                let done: BatchRun = Box::pin(async { Ok(()) });
                done
            });
            let watcher = VaultWatcher::with_backend(
                VaultWatcherOptions {
                    root: folder.root.clone(),
                    debounce_ms: 50.0,
                    on_batch,
                    poll_interval_ms: None,
                    max_wait_ms: None,
                    ready_timeout_ms: None,
                },
                Rc::new(NativeBackend::refusing(code, message)),
            );
            watcher.start().await;
            folder.write("Assets/Scripts/Fresh.cs", "class Fresh {}");
            sleep(700.0).await;
            watcher.stop().await;
            assert_eq!(*batches.borrow(), Vec::<String>::new());
        })
        .unwrap();
        let what = format!("{code} {message}");
        let line = |level: &str, message: &str, count| {
            (level.to_owned(), message.to_owned(), what.clone(), count)
        };
        let further = "[VaultWatcher] further watcher error";
        // The root and the two folders under it.
        assert_eq!(
            said(&log, &root),
            [
                line("warn", DEGRADED, None),
                line("debug", further, Some(2.0)),
                line("debug", further, Some(3.0)),
            ]
        );
    }
}

#[test]
fn a_vault_whose_watches_are_refused_still_indexes_what_it_is_told_of() {
    let folder = Folder::new();
    folder.write("Assets/Player.cs", "class Player {}");
    let mut deps = unity_deps(
        &folder,
        "test-unity",
        &Embedding::new(),
        &Vectors::new(true),
    );
    deps.watch_backend = Some(Rc::new(NativeBackend::refusing(
        "ENOSPC",
        "ENOSPC: System limit for number of file watchers reached, watch",
    )));
    let vault = UnityProjectVault::new(deps).unwrap();
    let (unheard, told) = run(async move {
        vault.init().await.unwrap();
        vault.clone().watch(Some(50.0)).await.unwrap();
        folder.write("Assets/Fresh.cs", "class Fresh {}");
        sleep(700.0).await;
        let unheard = paths(&vault);
        assert!(
            vault
                .clone()
                .reindex_file("Assets/Fresh.cs".to_owned())
                .await
                .unwrap()
        );
        let told = paths(&vault);
        vault.dispose().await.unwrap();
        (unheard, told)
    })
    .unwrap();
    assert_eq!(unheard, ["Assets/Player.cs"]);
    assert_eq!(told, ["Assets/Fresh.cs", "Assets/Player.cs"]);
}
