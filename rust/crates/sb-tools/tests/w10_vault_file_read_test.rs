//! `tests/vault/file-read-vault-first.test.ts` and `vault-hit-miss-telemetry.test.ts` over the
//! real project vault, as the originals build it. The counters are read as what they rose by,
//! which is what the originals' reset gives.

#![allow(clippy::unwrap_used)]

mod support;

use std::rc::Rc;

use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_contracts::vault::vault_interface::*;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::Value;
use sb_retrieval::vault::embedding_adapter::{EmbeddingProvider, VectorHit, VectorStore};
use sb_retrieval::vault::unity_project_vault::{UnityProjectVault, UnityVaultDeps};
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_tools::agents::tools::file_read::{
    FileReadTool, VaultFileReadStats, VaultRead, get_vault_file_read_stats, vault_file_read,
};
use support::*;

fn real(at: &str) -> String {
    sb_log::node_fs::canonicalize(at)
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned()
}

struct Zero;

impl EmbeddingProvider for Zero {
    fn model(&self) -> String {
        "zero-stub".to_owned()
    }

    fn dim(&self) -> f64 {
        4.0
    }

    fn embed(&self, texts: Vec<JsString>) -> LocalFuture<'static, Result<Vec<Vec<f32>>, AppError>> {
        let out = texts.iter().map(|_| vec![0.0; 4]).collect();
        Box::pin(async move { Ok(out) })
    }
}

/// No case asks the store for a hit.
struct Unsearched;

impl VectorStore for Unsearched {
    fn add(&self, _: Vec<f32>, _: Value) -> Result<f64, AppError> {
        Ok(1.0)
    }

    fn remove(&self, _: f64) -> Result<(), AppError> {
        Ok(())
    }

    fn search(&self, _: Vec<f32>, _: f64) -> Result<Vec<VectorHit>, AppError> {
        Ok(Vec::new())
    }

    fn clear(&self) -> Result<(), AppError> {
        Ok(())
    }

    fn semantic(&self) -> Option<bool> {
        None
    }
}

/// A copy of `tests/fixtures/ts-mini` its vault has indexed, and a folder no vault owns.
struct World {
    project: TempDir,
    outside: TempDir,
    vault: UnityProjectVault,
    registry: Rc<VaultRegistry>,
}

impl World {
    async fn new() -> Self {
        let from = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/sb-retrieval/W10-VLT1/ts-mini/src"
        );
        let mut project = TempDir::new("vault-first-");
        let mut outside = TempDir::new("outside-");
        // Real paths: the temp folder of macOS is a link.
        project.0 = real(&project.0);
        outside.0 = real(&outside.0);
        for name in ["a.ts", "b.ts", "index.ts"] {
            write(
                &project.join(&["src", name]),
                &read(&format!("{from}/{name}")),
            );
        }
        write(
            &outside.join(&["plain.ts"]),
            "export const plain = 1;\nexport const two = 2;\nexport const three = 3;\n",
        );
        let vault = UnityProjectVault::new(UnityVaultDeps {
            id: VaultId::from("ts-mini".to_owned()),
            root_path: project.0.clone(),
            embedding: Rc::new(Zero),
            vector_store: Rc::new(Unsearched),
            include_path: None,
            state_dir: None,
            db: sb_sqlite::Db::spawn().unwrap(),
            watch_backend: None,
        })
        .unwrap();
        vault.init().await.unwrap();
        let registry = VaultRegistry::new();
        registry.register(Rc::new(vault.clone()), None).unwrap();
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
        assert_eq!(result.is_error, None, "{}", content(&result));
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
    sb_rt::run(async move {
        let world = World::new().await;
        let registry = world.registry.clone();
        body(world).await;
        registry.dispose_all().await;
    })
    .unwrap();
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
            "export class Alpha {\n  greet(): string { return \"hi\"; }\n  wave(): string { return \"wave\"; }\n  shout(): string { return \"SHOUT\"; }\n}\nexport function topLevel(): void {}\nexport const extra = 42;\n",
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
        let members = [
            ("path", text("plain.ts")),
            ("offset", Value::Number(1.0)),
            ("limit", Value::Number(2.0)),
        ];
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
            vault: Rc::new(w.vault.clone()) as Rc<dyn IVault>,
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
            w.read_a().await;
            write(
                &w.project.join(&["src", "a.ts"]),
                &format!(
                    "// iteration-{i}\nexport class Alpha {{\n  greet(): string {{ return 'hi'; }}\n  extra{i}(): number {{ return {i}; }}\n}}\nexport function topLevel(): void {{}}\n"
                ),
            );
            let before = get_vault_file_read_stats();
            w.read_a().await;
            assert_eq!(since(before).2, 1);
            // The reindex the stale read started is not awaited by it.
            sb_rt::sleep(50.0).await;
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
