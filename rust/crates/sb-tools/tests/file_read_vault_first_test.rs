//! `tests/vault/file-read-vault-first.test.ts` and `tests/vault/vault-hit-miss-telemetry.test.ts`,
//! over a vault that keeps the snapshot its folder had: the project vault is another unit's.
//! The counters are read as what they rose by, which is what the originals' reset gives.

#![allow(clippy::unwrap_used, clippy::unimplemented)]

mod support;

use std::cell::RefCell;
use std::fs;
use std::rc::Rc;
use std::time::UNIX_EPOCH;

use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_contracts::vault::vault_interface::*;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::Value;
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_tools::agents::tools::file_read::{
    FileReadTool, VaultFileReadStats, VaultRead, get_vault_file_read_stats, vault_file_read,
};
use support::*;

/// `tests/fixtures/ts-mini/src/a.ts`.
const A_TS: &str = "export class Alpha {\n  greet(): string { return 'hello'; }\n}\n\nexport function topLevel(): void {}\n";

struct SnapshotVault {
    root: String,
    files: Rc<RefCell<Vec<VaultFile>>>,
}

fn snapshot(root: &str, rel: &str) -> VaultFile {
    let st = fs::metadata(join(root, &[rel])).unwrap();
    let since = st.modified().unwrap().duration_since(UNIX_EPOCH).unwrap();
    VaultFile {
        path: rel.to_owned(),
        blob_hash: "h".to_owned(),
        mtime_ms: since.as_secs_f64() * 1e3,
        size: st.len() as f64,
        lang: VaultFileLang::Typescript,
        kind: VaultFileKind::Source,
        indexed_at: 0.0,
    }
}

#[async_trait::async_trait(?Send)]
impl IVault for SnapshotVault {
    fn id(&self) -> VaultId {
        VaultId::from("ts-mini")
    }
    fn kind(&self) -> VaultKind {
        VaultKind::UnityProject
    }
    fn root_path(&self) -> String {
        self.root.clone()
    }
    fn list_files(&self) -> Result<Vec<VaultFile>, AppError> {
        Ok(self.files.borrow().clone())
    }
    async fn read_file(&self, path: &str) -> Result<String, AppError> {
        Ok(read(&join(&self.root, &[path])))
    }
    fn reindex_file(&self, path: String) -> Option<LocalFuture<'static, Result<bool, AppError>>> {
        *self.files.borrow_mut() = vec![snapshot(&self.root, &path)];
        Some(Box::pin(std::future::ready(Ok(true))))
    }
    async fn init(&self) -> Result<(), AppError> {
        unimplemented!()
    }
    async fn sync(&self) -> Result<VaultSyncResult, AppError> {
        unimplemented!()
    }
    async fn query(&self, _: VaultQuery) -> Result<VaultQueryResult, AppError> {
        unimplemented!()
    }
    async fn stats(&self) -> Result<VaultStats, AppError> {
        unimplemented!()
    }
    async fn dispose(&self) -> Result<(), AppError> {
        unimplemented!()
    }
    fn on_update(&self, _: Rc<dyn Fn(VaultUpdate)>) -> Result<Rc<dyn Fn()>, AppError> {
        unimplemented!()
    }
}

/// A project its vault has indexed, and a folder no vault owns.
struct World {
    project: TempDir,
    outside: TempDir,
    vault: Rc<SnapshotVault>,
    registry: Rc<VaultRegistry>,
}

impl World {
    fn new() -> Self {
        let project = TempDir::new("vault-first-");
        write(&project.join(&["src", "a.ts"]), A_TS);
        let outside = TempDir::new("outside-");
        write(
            &outside.join(&["plain.ts"]),
            "export const plain = 1;\nexport const two = 2;\nexport const three = 3;\n",
        );
        let vault = Rc::new(SnapshotVault {
            root: project.0.clone(),
            files: Rc::new(RefCell::new(vec![snapshot(&project.0, "src/a.ts")])),
        });
        let registry = VaultRegistry::new();
        registry
            .register(Rc::clone(&vault) as Rc<dyn IVault>, None)
            .unwrap();
        Self {
            project,
            outside,
            vault,
            registry: Rc::new(registry),
        }
    }

    async fn read(&self, project: &str, path: &str, limit: Option<f64>) -> ToolExecutionResult {
        let mut members = vec![("path", text(path))];
        if let Some(limit) = limit {
            members.push(("offset", Value::Number(1.0)));
            members.push(("limit", Value::Number(limit)));
        }
        let ctx = ToolContext {
            vault_registry: Some(Rc::clone(&self.registry) as Rc<_>),
            ..context(project)
        };
        let result = call(&FileReadTool, &members, &ctx).await;
        assert_eq!(result.is_error, None);
        result
    }

    /// Lines 1 to 5 of the file the vault holds.
    async fn read_a(&self) -> ToolExecutionResult {
        self.read(&self.project.0, "src/a.ts", Some(5.0)).await
    }

    async fn read_outside(&self) -> ToolExecutionResult {
        self.read(&self.outside.0, "plain.ts", Some(1.0)).await
    }
}

/// Runs `body` with a new world.
fn in_world<F: Future<Output = ()> + 'static>(body: impl FnOnce(World) -> F + 'static) {
    sb_rt::run(async move { body(World::new()).await }).unwrap();
}

/// What the counters rose by since `before`.
fn since(before: VaultFileReadStats) -> (u64, u64, u64) {
    let now = get_vault_file_read_stats();
    (
        now.hits - before.hits,
        now.misses - before.misses,
        now.stale - before.stale,
    )
}

// ── file-read-vault-first.test.ts ──────────────────────────────────────────────

#[test]
fn serves_a_repeat_range_read_from_the_vault() {
    in_world(|w| async move {
        let before = get_vault_file_read_stats();
        assert!(has(&w.read_a().await, "vault-cached"));
        assert!(has(&w.read_a().await, "vault-cached"));
        assert_eq!(since(before), (2, 0, 0));
    });
}

#[test]
fn full_file_reads_are_served_from_the_vault_when_indexed_and_fresh() {
    in_world(|w| async move {
        let before = get_vault_file_read_stats();
        let result = w.read(&w.project.0, "src/a.ts", None).await;
        assert!(has(&result, "vault-cached"));
        assert_eq!(since(before), (1, 0, 0));
    });
}

#[test]
fn detects_stale_vault_entries_when_mtime_size_drift_and_falls_back_to_disk() {
    in_world(|w| async move {
        assert!(has(&w.read_a().await, "vault-cached"));
        let before = get_vault_file_read_stats();
        // Bumps mtime AND size.
        write(
            &w.project.join(&["src", "a.ts"]),
            &format!("{A_TS}export const extra = 42;\n"),
        );
        assert!(!has(&w.read_a().await, "vault-cached"));
        assert_eq!(since(before), (0, 1, 1));
    });
}

#[test]
fn reads_outside_any_registered_vault_go_straight_to_disk() {
    in_world(|w| async move {
        let before = get_vault_file_read_stats();
        let result = w.read(&w.outside.0, "plain.ts", Some(2.0)).await;
        assert!(!has(&result, "vault-cached"));
        assert_eq!(since(before), (0, 1, 0));
    });
}

#[test]
fn range_reads_beyond_file_length_are_served_from_vault_read_file() {
    in_world(|w| async move {
        let before = get_vault_file_read_stats();
        let result = w.read(&w.project.0, "src/a.ts", Some(100.0)).await;
        assert!(has(&result, "vault-cached"));
        assert!(has(&result, "showing 1-6"));
        assert_eq!(since(before), (1, 0, 0));
    });
}

#[test]
fn reads_without_a_vault_registry_never_touch_counters() {
    in_world(|w| async move {
        let before = get_vault_file_read_stats();
        let members = [("path", text("plain.ts")), ("limit", Value::Number(2.0))];
        let result = call(&FileReadTool, &members, &context(&w.outside.0)).await;
        assert_eq!(result.is_error, None);
        assert_eq!(since(before), (0, 0, 0));
    });
}

// ── vault-hit-miss-telemetry.test.ts ───────────────────────────────────────────

#[test]
fn counts_hits_once_per_successful_vault_first_read() {
    in_world(|w| async move {
        w.read_a().await;
        let before = get_vault_file_read_stats();
        for _ in 0..3 {
            w.read_a().await;
        }
        assert_eq!(since(before), (3, 0, 0));
    });
}

#[test]
fn counts_a_hit_when_vault_file_read_answers_directly() {
    in_world(|w| async move {
        w.read_a().await;
        let before = get_vault_file_read_stats();
        let served = vault_file_read(VaultRead {
            vault: Rc::clone(&w.vault) as Rc<dyn IVault>,
            vault_rel_path: "src/a.ts".to_owned(),
            abs_path: w.project.join(&["src", "a.ts"]),
            display_path: JsString::from("src/a.ts"),
            offset: Some(1.0),
            limit: Some(5.0),
            symbol: None,
        })
        .await
        .unwrap();
        assert!(has(&served.unwrap(), "vault-cached"));
        assert_eq!(since(before), (1, 0, 0));
    });
}

/// Not in the originals.
#[test]
fn an_empty_symbol_asks_the_vault_for_none() {
    in_world(|w| async move {
        let served = vault_file_read(VaultRead {
            vault: Rc::clone(&w.vault) as Rc<dyn IVault>,
            vault_rel_path: "src/a.ts".to_owned(),
            abs_path: w.project.join(&["src", "a.ts"]),
            display_path: JsString::from("src/a.ts"),
            offset: None,
            limit: Some(1.0),
            symbol: Some(JsString::from("")),
        })
        .await
        .unwrap();
        assert_eq!(
            content(&served.unwrap()),
            "File: src/a.ts (vault-cached, 6 lines total, showing 1-1, source=vault:ts-mini)\n    1 | export class Alpha {"
        );
    });
}

#[test]
fn counts_misses_once_per_disk_fallback_range_read_when_a_registry_is_attached() {
    in_world(|w| async move {
        let before = get_vault_file_read_stats();
        for _ in 0..4 {
            w.read_outside().await;
        }
        assert_eq!(since(before), (0, 4, 0));
    });
}

#[test]
fn counts_stale_reads_once_per_mtime_size_drift_detection() {
    in_world(|w| async move {
        for i in 0..3 {
            // The reindex of the last round left the vault fresh.
            assert!(has(&w.read_a().await, "vault-cached"));
            write(
                &w.project.join(&["src", "a.ts"]),
                &format!("{A_TS}{}", format!("// iteration-{i}\n").repeat(i + 1)),
            );
            let before = get_vault_file_read_stats();
            w.read_a().await;
            assert_eq!(since(before), (0, 1, 1));
            sb_rt::sleep(1.0).await;
        }
    });
}

#[test]
fn leaks_nothing_between_runs() {
    in_world(|w| async move {
        let first = get_vault_file_read_stats();
        w.read_outside().await;
        w.read_outside().await;
        assert_eq!(since(first), (0, 2, 0));

        w.read_a().await;
        let second = get_vault_file_read_stats();
        w.read_a().await;
        assert_eq!(since(second), (1, 0, 0));
    });
}
