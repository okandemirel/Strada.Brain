//! `self-vault.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod w4;

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::vault::vault_interface::IVault;
use sb_retrieval::vault::self_vault::SelfVault;
use sb_retrieval::vault::unity_project_vault::UnityProjectVault;
use sb_rt::{Task, all, run, start};
use w4::vaults::*;

fn make(folder: &Folder) -> (UnityProjectVault, Rc<Watched>) {
    make_as(folder, "self")
}

fn make_as(folder: &Folder, id: &str) -> (UnityProjectVault, Rc<Watched>) {
    let backend = Rc::new(Watched::default());
    let mut deps = unity_deps(folder, id, &Embedding::new(), &Vectors::new(true));
    deps.watch_backend = Some(backend.clone());
    (SelfVault::new(deps).unwrap(), backend)
}

#[test]
fn does_not_index_a_path_that_discovery_excludes_when_it_is_reported() {
    let folder = Folder::new();
    folder.write("src/app.ts", "export const app = 1;\n");
    run(async move {
        let (vault, _) = make(&folder);
        vault.init().await.unwrap();
        assert_eq!(paths(&vault), ["src/app.ts"]);
        for rel in [
            "tests/fixtures/secrets/api-token.ts",
            "tests/tmp/scratch.ts",
            "src/dist/bundle.ts",
            "src/coverage/report.json",
            "scripts/release.ts",
        ] {
            folder.write(rel, "export const leaked = \"value\";\n");
            assert!(
                !vault.clone().reindex_file(rel.to_owned()).await.unwrap(),
                "{rel}"
            );
        }
        folder.write("src/feature.ts", "export const feature = 2;\n");
        let changed = vault
            .clone()
            .reindex_file("src/feature.ts".to_owned())
            .await;
        assert!(changed.unwrap());
        assert_eq!(paths(&vault), ["src/app.ts", "src/feature.ts"]);
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

fn tree(files: usize) -> Folder {
    let folder = Folder::new();
    for i in 0..files {
        folder.write(
            &format!("src/f{i}.ts"),
            &format!("export const f{i} = {i};\n"),
        );
    }
    folder
}

fn counted(vault: &UnityProjectVault, entered: Task<()>, gate: Task<()>) -> Rc<Cell<usize>> {
    let calls = Rc::new(Cell::new(0));
    let counted = calls.clone();
    vault.before_reindex_file(Rc::new(move |_| {
        counted.set(counted.get() + 1);
        entered.settle(());
        gate.clone()
    }));
    calls
}

#[test]
fn dispose_during_the_initial_index_stops_it_cleanly_and_starts_no_watcher() {
    keep_warnings();
    let folder = tree(5);
    run(async move {
        let (vault, backend) = make_as(&folder, "self:bg");
        let (entered, gate) = (Task::pending(), Task::pending());
        let calls = counted(&vault, entered.clone(), gate.clone());
        let held = vault.clone();
        let init = start(async move { held.init().await });
        entered.await;
        let held = vault.clone();
        let disposed = start(async move { held.dispose().await });
        gate.settle(());
        disposed.await.unwrap();
        init.await.unwrap();
        assert_eq!(calls.get(), 1);
        let warned = sb_log::get_log_ring_buffer()
            .iter()
            .any(|e| e.level.name() == "warn" && e.message.to_string_lossy().contains("self:bg"));
        assert!(!warned);
        vault.clone().watch(Some(10.0)).await.unwrap();
        assert!(backend.roots.borrow().is_empty());
    })
    .unwrap();
}

#[test]
fn a_second_init_while_the_first_is_running_joins_it_instead_of_walking_again() {
    let folder = tree(3);
    run(async move {
        let (vault, _) = make(&folder);
        let gate = Task::pending();
        gate.settle(());
        let calls = counted(&vault, Task::pending(), gate);
        let both = [vault.clone(), vault.clone()]
            .into_iter()
            .map(|held| start(async move { held.init().await }))
            .collect();
        for outcome in all(both).await {
            outcome.unwrap();
        }
        assert_eq!(calls.get(), 3);
        assert_eq!(paths(&vault).len(), 3);
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

// reason: needs mode 000.
#[cfg(unix)]
#[test]
fn a_sync_does_not_prune_the_files_under_a_directory_it_could_not_read() {
    if !permissions_bind() {
        return;
    }
    let folder = Folder::new();
    folder.write("src/core/engine.ts", "export const engine = 1;\n");
    run(async move {
        let (vault, _) = make(&folder);
        vault.init().await.unwrap();
        assert_eq!(paths(&vault), ["src/core/engine.ts"]);
        folder.mode("src/core", 0o000);
        vault.sync().await.unwrap();
        folder.mode("src/core", 0o755);
        assert_eq!(paths(&vault), ["src/core/engine.ts"]);
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

#[test]
fn sync_counts_a_file_whose_sql_write_failed_as_failed_not_as_unchanged() {
    let folder = Folder::new();
    folder.write("src/app.ts", "export const app = 1;\n");
    run(async move {
        let (vault, _) = make(&folder);
        vault.init().await.unwrap();
        folder.write("src/app.ts", "export const app = 2;\n");
        folder.fail_sql_writes();
        let result = vault.sync().await.unwrap();
        assert_eq!((result.changed, result.failed), (0.0, 1.0));
        vault.dispose().await.unwrap();
    })
    .unwrap();
}
