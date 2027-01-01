//! `tests/vault/unity-project-vault.{integration,phase2,ppr}.test.ts`, `self-vault.test.ts` and
//! `phase2.acceptance.test.ts`, on the real file system and watcher.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod w4;

use std::cell::Cell;
use std::fs;
use std::rc::Rc;
use std::time::Instant;

use sb_contracts::vault::vault_interface::{
    EdgeKind, IVault, SymbolKind, VaultEdge, VaultFileLang, VaultQuery, VaultQueryResult,
    VaultSymbol,
};
use sb_js::JsString;
use sb_js::json::{Value, parse};
use sb_retrieval::vault::canvas_generator::build_canvas;
use sb_retrieval::vault::self_vault::SelfVault;
use sb_retrieval::vault::unity_project_vault::UnityProjectVault;
use sb_rt::{Task, run, sleep};
use w4::vaults::*;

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

/// A copy of `tests/fixtures/unity-mini`.
fn unity_mini() -> Folder {
    let from = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-retrieval/W10-VLT1/unity-mini"
    );
    let folder = Folder::new();
    for rel in [
        "Assets/Scripts/Controller.cs",
        "Assets/Scripts/Enemy.cs",
        "Assets/Scripts/Player.cs",
        "Packages/manifest.json",
        "ProjectSettings/ProjectVersion.txt",
    ] {
        folder.write(rel, &fs::read_to_string(format!("{from}/{rel}")).unwrap());
    }
    folder
}

/// The product's watcher, not the counting one.
fn native(folder: &Folder) -> UnityProjectVault {
    let mut deps = unity_deps(folder, "test", &Embedding::new(), &Vectors::new(true));
    deps.watch_backend = None;
    UnityProjectVault::new(deps).unwrap()
}

fn self_vault(folder: &Folder) -> UnityProjectVault {
    let mut deps = unity_deps(folder, "self:test", &Embedding::new(), &Vectors::new(false));
    deps.watch_backend = None;
    SelfVault::new(deps).unwrap()
}

fn query(text: &str, top_k: f64) -> VaultQuery {
    VaultQuery {
        text: JsString::from(text),
        top_k: Some(top_k),
        ..VaultQuery::default()
    }
}

fn hit_paths(result: &VaultQueryResult) -> Vec<String> {
    result.hits.iter().map(|h| h.chunk.path.clone()).collect()
}

fn has_hit(result: &VaultQueryResult, path: &str) -> bool {
    hit_paths(result).iter().any(|p| p == path)
}

fn listed(vault: &UnityProjectVault, path: &str) -> bool {
    paths(vault).iter().any(|p| p == path)
}

async fn callers_of_move(vault: &UnityProjectVault) -> Vec<VaultEdge> {
    let id = "csharp::Assets/Scripts/Player.cs::Game.Player.Move";
    vault.find_callers(id).unwrap().await.unwrap()
}

async fn refusal<T: std::fmt::Debug>(
    work: impl Future<Output = Result<T, sb_contracts::AppError>>,
) -> String {
    work.await.unwrap_err().message.to_lowercase()
}

async fn write_refusal(vault: &UnityProjectVault, rel: &str) -> String {
    let content = JsString::from("changed");
    refusal(vault.write_file(rel, &content).unwrap()).await
}

/// Counts the reindexes asked for from now on.
fn count_reindexes(vault: &UnityProjectVault) -> Rc<Cell<usize>> {
    let count = Rc::new(Cell::new(0));
    let seen = count.clone();
    vault.before_reindex_file(Rc::new(move |_| {
        seen.set(seen.get() + 1);
        let done = Task::pending();
        done.settle(());
        done
    }));
    count
}

fn test<F: Future<Output = ()> + 'static>(body: F) {
    run(body).unwrap();
}

fn json(folder: &Folder) -> Value {
    parse(&folder.read(".strada/vault/graph.canvas")).unwrap()
}

fn nodes(canvas: &Value) -> &[Value] {
    canvas
        .as_object()
        .unwrap()
        .get("nodes")
        .unwrap()
        .as_array()
        .unwrap()
}

fn member(node: &Value, key: &str) -> Option<String> {
    let found = node.as_object()?.get(key)?;
    found.as_str().map(JsString::to_string_lossy)
}

// -- unity-project-vault.integration.test.ts ------------------------------------------------------

#[test]
fn init_indexes_the_fixture_files() {
    let folder = unity_mini();
    test(async move {
        let vault = native(&folder);
        vault.init().await.unwrap();
        let stats = vault.stats().await.unwrap();
        assert!(stats.file_count >= 2.0);
        assert!(stats.chunk_count >= 2.0);
        vault.dispose().await.unwrap();
    });
}

#[test]
fn query_finds_chunks_by_keyword_through_fts() {
    let folder = unity_mini();
    test(async move {
        let vault = native(&folder);
        vault.init().await.unwrap();
        let result = vault.query(query("Attack", 5.0)).await.unwrap();
        let enemy = result
            .hits
            .iter()
            .find(|h| h.chunk.path.ends_with("Enemy.cs"))
            .unwrap();
        assert!(enemy.scores.fts.is_some());
        vault.dispose().await.unwrap();
    });
}

#[test]
fn query_respects_the_language_filter() {
    let folder = unity_mini();
    test(async move {
        let vault = native(&folder);
        vault.init().await.unwrap();
        let q = VaultQuery {
            lang_filter: Some(vec![VaultFileLang::Markdown]),
            ..query("Attack", 10.0)
        };
        assert!(vault.query(q).await.unwrap().hits.is_empty());
        vault.dispose().await.unwrap();
    });
}

#[test]
fn query_says_truncated_when_the_budget_drops_results() {
    let folder = unity_mini();
    test(async move {
        let vault = native(&folder);
        vault.init().await.unwrap();
        let q = VaultQuery {
            budget_tokens: Some(1.0),
            ..query("attack OR move OR player", 10.0)
        };
        assert!(vault.query(q).await.unwrap().truncated);
        vault.dispose().await.unwrap();
    });
}

#[test]
fn sync_with_no_changes_reports_none() {
    let folder = unity_mini();
    test(async move {
        let vault = native(&folder);
        vault.init().await.unwrap();
        assert_eq!(vault.sync().await.unwrap().changed, 0.0);
        vault.dispose().await.unwrap();
    });
}

#[test]
fn init_reconciles_files_deleted_while_offline() {
    let folder = unity_mini();
    test(async move {
        let vault = native(&folder);
        vault.init().await.unwrap();
        folder.remove("Assets/Scripts/Enemy.cs");
        vault.init().await.unwrap();
        assert!(!listed(&vault, "Assets/Scripts/Enemy.cs"));
        vault.dispose().await.unwrap();
    });
}

#[test]
fn init_skips_the_full_index_while_a_watcher_is_live() {
    let folder = unity_mini();
    test(async move {
        let vault = native(&folder);
        vault.init().await.unwrap();
        vault.clone().watch(Some(150.0)).await.unwrap();
        let count = count_reindexes(&vault);
        vault.init().await.unwrap();
        vault.clone().stop_watch().await;
        assert_eq!(count.get(), 0);
        // The count does see a full index: with the watcher gone, `init` walks again.
        vault.init().await.unwrap();
        assert!(count.get() > 0);
        vault.dispose().await.unwrap();
    });
}

#[test]
fn reindexes_files_added_after_start_watch() {
    let folder = unity_mini();
    test(async move {
        let vault = native(&folder);
        vault.init().await.unwrap();
        vault.clone().watch(Some(150.0)).await.unwrap();
        folder.write(
            "Assets/Scripts/Boss.cs",
            "namespace Game { public class Boss : MonoBehaviour { public void Roar() {} } }",
        );
        sleep(1500.0).await;
        let result = vault.query(query("Boss", 5.0)).await.unwrap();
        assert!(has_hit(&result, "Assets/Scripts/Boss.cs"));
        vault.clone().stop_watch().await;
        vault.dispose().await.unwrap();
    });
}

#[test]
fn does_not_index_unsupported_or_secret_like_files() {
    let folder = unity_mini();
    test(async move {
        let vault = native(&folder);
        vault.init().await.unwrap();
        folder.write(".env", "VAULT_SECRET=hidden");
        folder.write("Assets/Scripts/credentials.json", "{\"token\":\"hidden\"}");
        for rel in [".env", "Assets/Scripts/credentials.json"] {
            assert!(!vault.clone().reindex_file(rel.to_owned()).await.unwrap());
            assert!(!listed(&vault, rel));
        }
        vault.dispose().await.unwrap();
    });
}

#[test]
fn rejects_reads_through_links_that_leave_the_root() {
    let folder = unity_mini();
    let outside = Folder::new();
    outside.write("Leak.cs", "public class Leak {}");
    symlink(
        outside.path("Leak.cs"),
        folder.path("Assets/Scripts/Leak.cs"),
    )
    .unwrap();
    test(async move {
        let _outside = outside;
        let vault = native(&folder);
        let said = refusal(vault.read_file("Assets/Scripts/Leak.cs")).await;
        assert!(
            ["vault root", "symlink", "not allowed"]
                .iter()
                .any(|w| said.contains(w)),
            "{said}"
        );
        vault.dispose().await.unwrap();
    });
}

#[test]
fn rejects_writes_through_existing_links() {
    let folder = unity_mini();
    let outside = Folder::new();
    outside.write("Note.md", "original");
    symlink(outside.path("Note.md"), folder.path("Note.md")).unwrap();
    test(async move {
        let vault = native(&folder);
        let said = write_refusal(&vault, "Note.md").await;
        assert!(
            ["vault root", "symlink", "not allowed"]
                .iter()
                .any(|w| said.contains(w)),
            "{said}"
        );
        let version = vault.read_file("ProjectSettings/ProjectVersion.txt").await;
        assert!(version.unwrap().contains("m_EditorVersion"));
        assert_eq!(outside.read("Note.md"), "original");
        vault.dispose().await.unwrap();
    });
}

#[test]
fn rejects_absolute_read_and_write_paths() {
    let folder = unity_mini();
    test(async move {
        let vault = native(&folder);
        let player = folder.path("Assets/Scripts/Player.cs");
        let said = refusal(vault.read_file(&player)).await;
        assert!(said.contains("path escapes vault root"), "{said}");
        let said = write_refusal(&vault, "/Note.md").await;
        assert!(said.contains("path escapes vault root"), "{said}");
        vault.dispose().await.unwrap();
    });
}

// -- unity-project-vault.phase2.test.ts and phase2.acceptance.test.ts -----------------------------

#[test]
fn populates_symbols_for_player_after_init() {
    let folder = unity_mini();
    test(async move {
        let vault = native(&folder);
        vault.init().await.unwrap();
        for name in ["Player", "Move"] {
            let found = vault.find_symbols_by_name(name, None).unwrap().await;
            assert!(
                found
                    .unwrap()
                    .iter()
                    .any(|s| s.path == "Assets/Scripts/Player.cs"),
                "{name}"
            );
        }
        vault.dispose().await.unwrap();
    });
}

#[test]
fn find_callers_resolves_controller_to_player_move() {
    let folder = unity_mini();
    test(async move {
        let vault = native(&folder);
        vault.init().await.unwrap();
        let callers = callers_of_move(&vault).await;
        assert!(callers.iter().any(|e| e.from_symbol.contains("Controller")));
        vault.dispose().await.unwrap();
    });
}

#[test]
fn find_callers_of_player_move_returns_controller_update() {
    let folder = unity_mini();
    test(async move {
        let vault = native(&folder);
        vault.init().await.unwrap();
        let callers = callers_of_move(&vault).await;
        assert!(
            callers
                .iter()
                .any(|e| e.from_symbol.contains("Controller.Update"))
        );
        vault.dispose().await.unwrap();
    });
}

#[test]
fn writes_a_graph_canvas_with_a_node_per_file() {
    let folder = unity_mini();
    test(async move {
        let vault = native(&folder);
        vault.init().await.unwrap();
        let canvas = json(&folder);
        assert!(
            nodes(&canvas)
                .iter()
                .any(|n| member(n, "file").as_deref() == Some("Assets/Scripts/Player.cs"))
        );
        vault.dispose().await.unwrap();
    });
}

#[test]
fn graph_canvas_is_json_canvas_with_player_and_controller() {
    let folder = unity_mini();
    test(async move {
        let vault = native(&folder);
        vault.init().await.unwrap();
        let canvas = json(&folder);
        let edges = canvas.as_object().unwrap().get("edges");
        assert!(edges.and_then(Value::as_array).is_some());
        let ids: Vec<String> = nodes(&canvas)
            .iter()
            .filter_map(|n| member(n, "id"))
            .collect();
        assert!(ids.iter().any(|i| i.contains("Game.Player")));
        assert!(ids.iter().any(|i| i.contains("Game.Controller")));
        vault.dispose().await.unwrap();
    });
}

#[test]
fn build_canvas_on_a_thousand_nodes_takes_under_a_second() {
    let symbols: Vec<VaultSymbol> = (0..1000)
        .map(|i| VaultSymbol {
            symbol_id: format!("s{i}"),
            path: format!("f{}.ts", i % 50),
            kind: SymbolKind::Class,
            name: format!("S{i}"),
            display: format!("S{i}"),
            start_line: 1.0,
            end_line: 1.0,
            doc: None,
        })
        .collect();
    let edges: Vec<VaultEdge> = (0..2000)
        .map(|i| VaultEdge {
            from_symbol: format!("s{}", i % 1000),
            to_symbol: format!("s{}", (i + 1) % 1000),
            kind: EdgeKind::Calls,
            at_line: 1.0,
            resolved: None,
        })
        .collect();
    let begun = Instant::now();
    let canvas = build_canvas(&symbols, &edges, &[], &[]);
    assert!(begun.elapsed().as_millis() < 1000);
    assert_eq!(canvas.nodes.len(), 1000);
}

// -- unity-project-vault.ppr.test.ts --------------------------------------------------------------

#[test]
fn focus_files_boost_chunks_of_the_seeded_file() {
    let folder = unity_mini();
    test(async move {
        let vault = native(&folder);
        vault.init().await.unwrap();
        let q = VaultQuery {
            focus_files: Some(vec!["Assets/Scripts/Controller.cs".to_owned()]),
            ..query("move player", 10.0)
        };
        let found = hit_paths(&vault.query(q).await.unwrap());
        let half = found.len().div_ceil(2).max(1);
        assert!(
            found
                .iter()
                .take(half)
                .any(|p| p == "Assets/Scripts/Controller.cs"),
            "{found:?}"
        );
        vault.dispose().await.unwrap();
    });
}

#[test]
fn a_query_without_focus_files_still_finds() {
    let folder = unity_mini();
    test(async move {
        let vault = native(&folder);
        vault.init().await.unwrap();
        let result = vault.query(query("move player", 10.0)).await.unwrap();
        assert!(!result.hits.is_empty());
        vault.dispose().await.unwrap();
    });
}

// -- self-vault.test.ts ---------------------------------------------------------------------------

fn checkout() -> Folder {
    let folder = Folder::new();
    folder.write("src/a.ts", "export const x = 1;");
    folder.write("src/sub/b.ts", "export const y = 2;");
    folder.write("dist/bundle.js", "// built");
    folder.write("package.json", "{\"name\":\"strada-brain\"}");
    folder.write("AGENTS.md", "# Agents\n\nInitial guide");
    folder
}

#[test]
fn self_vault_indexes_src_but_not_dist() {
    let folder = checkout();
    test(async move {
        let vault = self_vault(&folder);
        vault.init().await.unwrap();
        assert!(listed(&vault, "src/a.ts"));
        assert!(listed(&vault, "src/sub/b.ts"));
        assert!(paths(&vault).iter().all(|p| !p.starts_with("dist/")));
        vault.dispose().await.unwrap();
    });
}

#[test]
fn self_vault_kind_is_self() {
    let folder = checkout();
    test(async move {
        let vault = self_vault(&folder);
        assert_eq!(vault.kind().as_str(), "self");
        vault.dispose().await.unwrap();
    });
}

#[test]
fn self_vault_keeps_include_root_prefixes_for_watched_files() {
    let folder = checkout();
    test(async move {
        let vault = self_vault(&folder);
        vault.init().await.unwrap();
        vault.clone().watch(Some(100.0)).await.unwrap();
        folder.write("src/watched.ts", "export const watchedNeedle = 3;");
        sleep(1200.0).await;
        assert!(listed(&vault, "src/watched.ts"));
        vault.dispose().await.unwrap();
    });
}

#[test]
fn self_vault_reindexes_watched_file_roots() {
    let folder = checkout();
    test(async move {
        let vault = self_vault(&folder);
        vault.init().await.unwrap();
        vault.clone().watch(Some(100.0)).await.unwrap();
        folder.write("AGENTS.md", "# Agents\n\nwatchedAgentNeedle");
        sleep(1200.0).await;
        let result = vault.query(query("watchedAgentNeedle", 5.0)).await.unwrap();
        assert!(has_hit(&result, "AGENTS.md"));
        vault.dispose().await.unwrap();
    });
}

#[test]
fn self_vault_removes_files_deleted_while_offline() {
    let folder = checkout();
    folder.write("src/gone.ts", "export const goneUniqueNeedle = 2;");
    test(async move {
        let vault = self_vault(&folder);
        vault.init().await.unwrap();
        assert!(listed(&vault, "src/gone.ts"));
        vault.dispose().await.unwrap();

        folder.remove("src/gone.ts");
        let vault = self_vault(&folder);
        vault.init().await.unwrap();
        assert!(!listed(&vault, "src/gone.ts"));
        let result = vault.query(query("goneUniqueNeedle", 5.0)).await.unwrap();
        assert!(!has_hit(&result, "src/gone.ts"));
        vault.dispose().await.unwrap();
    });
}

#[test]
fn self_vault_second_init_with_a_live_watcher_does_not_walk() {
    let folder = checkout();
    test(async move {
        let vault = self_vault(&folder);
        vault.init().await.unwrap();
        vault.clone().watch(Some(100.0)).await.unwrap();
        let count = count_reindexes(&vault);
        vault.init().await.unwrap();
        assert_eq!(count.get(), 0);
        // The count does see a walk: with the watcher gone, `init` reindexes.
        vault.clone().stop_watch().await;
        vault.init().await.unwrap();
        assert!(count.get() > 0);
        vault.dispose().await.unwrap();
    });
}

#[test]
fn self_vault_second_init_without_a_watcher_reconciles() {
    let folder = checkout();
    test(async move {
        let vault = self_vault(&folder);
        vault.init().await.unwrap();
        folder.write("src/later.ts", "export const later = 4;");
        vault.init().await.unwrap();
        assert!(listed(&vault, "src/later.ts"));
        vault.dispose().await.unwrap();
    });
}

/// The turns of the loop until `call` has settled.
async fn turns_of(call: impl Future<Output = ()> + 'static) -> u32 {
    let done = Rc::new(Cell::new(false));
    let settled = done.clone();
    let task = sb_rt::start(async move {
        call.await;
        settled.set(true);
    });
    let mut turns = 0;
    while !done.get() {
        sb_rt::set_immediate().await;
        turns += 1;
    }
    task.await;
    turns
}

#[test]
fn each_file_call_of_a_vault_is_awaited_from_the_system() {
    run(async {
        let folder = unity_mini();
        let vault = Rc::new(native(&folder));
        vault.init().await.unwrap();
        let (read, wrote, counted, drawn) =
            (vault.clone(), vault.clone(), vault.clone(), vault.clone());
        let missing = vault.clone();
        // A name outside is refused after the two roots are resolved.
        let refused = turns_of(async move {
            assert!(missing.read_file("../outside.cs").await.is_err());
        })
        .await;
        let whole = turns_of(async move {
            read.read_file("Assets/Scripts/Player.cs").await.unwrap();
        })
        .await;
        let written = turns_of(async move {
            let text = JsString::from("# a");
            wrote.write_file("a.md", &text).unwrap().await.unwrap();
        })
        .await;
        let stats = turns_of(async move {
            counted.stats().await.unwrap();
        })
        .await;
        let canvas = turns_of(async move {
            drawn.read_canvas().unwrap().await.unwrap();
        })
        .await;
        vault.dispose().await.unwrap();
        assert_eq!((refused, whole, written, stats, canvas), (1, 5, 5, 1, 1));
    })
    .unwrap();
}
