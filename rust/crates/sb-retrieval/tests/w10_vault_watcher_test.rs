//! `tests/vault/watcher.{integration,symlink}.test.ts`, on the real file system.

#![allow(clippy::unwrap_used)]

mod w4;

use std::cell::RefCell;
use std::fs;
use std::rc::Rc;

use sb_retrieval::vault::watcher::{BatchRun, OnBatch, VaultWatcher, VaultWatcherOptions};
use sb_rt::{run, sleep};
use w4::vaults::Folder;

/// `symlinkSync`, on either system.
fn symlink(
    target: impl AsRef<std::path::Path>,
    link: impl AsRef<std::path::Path>,
) -> std::io::Result<()> {
    sb_log::node_fs::symlink(
        target.as_ref().to_str().unwrap(),
        link.as_ref().to_str().unwrap(),
    )
}

type Batches = Rc<RefCell<Vec<Vec<String>>>>;

/// A started watcher and what it has handed on.
async fn started(root: &str, debounce_ms: f64) -> (VaultWatcher, Batches) {
    let batches = Batches::default();
    let log = batches.clone();
    let on_batch: OnBatch = Rc::new(move |paths| {
        log.borrow_mut().push(paths);
        let done: BatchRun = Box::pin(async { Ok(()) });
        done
    });
    let watcher = VaultWatcher::new(VaultWatcherOptions {
        root: root.to_owned(),
        debounce_ms,
        on_batch,
        poll_interval_ms: None,
        max_wait_ms: None,
        ready_timeout_ms: None,
    });
    watcher.start().await;
    (watcher, batches)
}

fn seen(batches: &Batches) -> Vec<String> {
    batches.borrow().concat()
}

#[test]
fn sees_a_file_written_the_instant_start_resolves() {
    for attempt in 0..10 {
        let folder = Folder::new();
        folder.write("Assets/Scripts/Existing.cs", "x");
        run(async move {
            let (watcher, batches) = started(&folder.root, 50.0).await;
            folder.write(
                "Assets/Scripts/Fresh.cs",
                "namespace Game { class Fresh {} }",
            );
            sleep(1200.0).await;
            watcher.stop().await;
            assert!(
                seen(&batches).contains(&"Assets/Scripts/Fresh.cs".to_owned()),
                "attempt {attempt}"
            );
        })
        .unwrap();
    }
}

#[test]
fn debounces_several_writes_into_one_batch() {
    let folder = Folder::new();
    run(async move {
        let (watcher, batches) = started(&folder.root, 200.0).await;
        folder.write("a.cs", "x");
        folder.write("b.cs", "x");
        sleep(1500.0).await;
        watcher.stop().await;
        let batches = batches.borrow();
        assert_eq!(batches.len(), 1);
        let mut first = batches[0].clone();
        first.sort();
        assert_eq!(first, ["a.cs", "b.cs"]);
    })
    .unwrap();
}

#[test]
fn ignores_library() {
    let folder = Folder::new();
    run(async move {
        let (watcher, batches) = started(&folder.root, 100.0).await;
        folder.write("real.cs", "x");
        fs::create_dir(folder.path("Library")).unwrap();
        folder.write("Library/junk.cs", "x");
        sleep(400.0).await;
        watcher.stop().await;
        let seen = seen(&batches);
        assert!(seen.contains(&"real.cs".to_owned()));
        assert!(seen.iter().all(|p| !p.contains("Library")));
    })
    .unwrap();
}

#[test]
fn skips_files_under_a_symlinked_directory() {
    let (vault, elsewhere) = (Folder::new(), Folder::new());
    elsewhere.write("leak.md", "# leak");
    symlink(&elsewhere.root, vault.path("secret")).unwrap();
    run(async move {
        let (watcher, batches) = started(&vault.root, 100.0).await;
        elsewhere.write("leak.md", "# leak v2");
        vault.write("ok.md", "# ok");
        sleep(600.0).await;
        watcher.stop().await;
        let seen = seen(&batches);
        assert!(seen.contains(&"ok.md".to_owned()));
        assert!(seen.iter().all(|p| !p.starts_with("secret/")));
    })
    .unwrap();
}

// `src/vault/watch-inside-dot-dir.test.ts`. The original reads the source of `watcher.ts`
// for these two; here the watcher is run on a vault that lives inside `.strada`.

/// What a watcher rooted at `<project>/.strada/knowledge` hands on for these writes.
fn seen_inside_dot_strada(names: &'static [&'static str]) -> Vec<String> {
    let folder = Folder::new();
    let root = format!("{}/.strada/knowledge", folder.root);
    fs::create_dir_all(&root).unwrap();
    for name in names {
        if let Some((dir, _)) = name.rsplit_once('/') {
            fs::create_dir_all(format!("{root}/{dir}")).unwrap();
        }
    }
    let found = Rc::new(RefCell::new(Vec::new()));
    let kept = found.clone();
    run(async move {
        let (watcher, batches) = started(&root, 100.0).await;
        for name in names {
            fs::write(format!("{root}/{name}"), "x").unwrap();
        }
        sleep(1200.0).await;
        watcher.stop().await;
        *kept.borrow_mut() = seen(&batches);
    })
    .unwrap();
    found.take()
}

#[test]
fn judges_a_path_by_where_it_sits_in_the_vault_not_by_the_vaults_own_address() {
    assert_eq!(seen_inside_dot_strada(&["note.md"]), ["note.md"]);
}

#[test]
fn still_ignores_the_directories_it_is_meant_to_ignore() {
    let seen = seen_inside_dot_strada(&[
        "Library/junk.md",
        "node_modules/junk.md",
        ".git/junk.md",
        ".strada/junk.md",
        "note.md",
    ]);
    assert_eq!(seen, ["note.md"]);
}
