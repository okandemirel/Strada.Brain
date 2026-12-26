//! `tests/vault/{chunker,chunker.cap,canvas-generator,ppr,query-pipeline,write-hook,discovery}.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod w4;

use std::cell::RefCell;
use std::process::Command;
use std::rc::Rc;

use sb_contracts::vault::vault_interface::{EdgeKind, SymbolKind, VaultEdge, VaultSymbol};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::Value;
use sb_retrieval::vault::canvas_generator::build_canvas;
use sb_retrieval::vault::chunker::chunk_file;
use sb_retrieval::vault::discovery::{discover_unity_roots, scan_indexable_files};
use sb_retrieval::vault::ppr::{PprOptions, run_ppr};
use sb_retrieval::vault::query_pipeline::{Ranked, pack_by_budget, rrf_fuse};
use sb_retrieval::vault::write_hook::{ReindexingVault, WriteHook};
use sb_rt::{run, sleep};
use w4::vaults::Folder;

fn unity_mini() -> String {
    let at = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-retrieval/W10-VLT1/unity-mini"
    );
    std::fs::canonicalize(at)
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned()
}

// -- chunker.test.ts ------------------------------------------------------------------------------

fn chunk(path: &str, content: &str, lang: &str) -> Vec<sb_contracts::vault::vault_interface::VaultChunk> {
    chunk_file(path, &JsString::from(content), lang)
}

fn lines(count: usize) -> String {
    (0..count)
        .map(|i| format!("int x{i} = {i};"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn splits_markdown_by_h2_headings() {
    let chunks = chunk(
        "doc.md",
        "# Title\n\npara\n\n## Section A\n\naaa\n\n## Section B\n\nbbb",
        "markdown",
    );
    assert_eq!(chunks.len(), 3);
    assert!(chunks[1].content.to_string_lossy().contains("Section A"));
}

#[test]
fn falls_back_to_fixed_windows_for_code() {
    assert!(chunk("a.cs", &lines(500), "csharp").len() > 1);
}

#[test]
fn produces_deterministic_ids() {
    let a = chunk("x.md", "# A\n\npara", "markdown");
    let b = chunk("x.md", "# A\n\npara", "markdown");
    assert_eq!(a[0].chunk_id, b[0].chunk_id);
}

#[test]
fn hard_splits_a_single_line_longer_than_max_chars() {
    let chunks = chunk("huge.cs", &"x".repeat(2500), "csharp");
    assert!(chunks.len() > 1);
    for c in chunks {
        assert!(c.content.units().len() <= 1600);
    }
}

#[test]
fn handles_crlf_line_endings_consistently() {
    for c in chunk("a.cs", "a = 1;\r\nb = 2;\r\nc = 3;", "csharp") {
        assert!(!c.content.to_string_lossy().contains('\r'));
    }
}

// -- chunker.cap.test.ts --------------------------------------------------------------------------

/// The cap is read from the process's own environment, so these cases run in a child of this test
/// program whose environment is its own.
fn with_cap(name: &str, cap: Option<&str>, body: impl FnOnce()) {
    const CHILD: &str = "W10_VLT1_CHUNK_CAP";
    if std::env::var_os(CHILD).is_some() {
        body();
        return;
    }
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", name]).env(CHILD, "1");
    match cap {
        Some(cap) => command.env("VAULT_MAX_CHUNKS_PER_FILE", cap),
        None => command.env_remove("VAULT_MAX_CHUNKS_PER_FILE"),
    };
    let output = command.output().unwrap();
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{said}");
    assert!(said.contains("1 passed"), "{said}");
}

fn huge_count() -> usize {
    chunk("huge.json", &"x".repeat(2 * 1024 * 1024), "json").len()
}

#[test]
fn caps_a_pathological_large_file_to_the_default() {
    with_cap("caps_a_pathological_large_file_to_the_default", None, || {
        assert_eq!(huge_count(), 200);
    });
}

#[test]
fn respects_the_chunk_cap_override() {
    with_cap("respects_the_chunk_cap_override", Some("10"), || {
        assert_eq!(huge_count(), 10);
    });
}

#[test]
fn does_not_cap_small_files() {
    with_cap("does_not_cap_small_files", None, || {
        assert!(chunk("tiny.cs", &lines(5), "csharp").len() < 10);
    });
}

// -- canvas-generator.test.ts ---------------------------------------------------------------------

fn class(id: &str) -> VaultSymbol {
    VaultSymbol {
        symbol_id: id.to_owned(),
        path: format!("{id}.ts"),
        kind: SymbolKind::Class,
        name: id.to_uppercase(),
        display: id.to_uppercase(),
        start_line: 1.0,
        end_line: 2.0,
        doc: None,
    }
}

fn calls(from: &str, to: &str, at_line: f64) -> VaultEdge {
    VaultEdge {
        from_symbol: from.to_owned(),
        to_symbol: to.to_owned(),
        kind: EdgeKind::Calls,
        at_line,
        resolved: None,
    }
}

#[test]
fn emits_json_canvas_with_a_node_per_symbol_and_an_edge_per_call() {
    let canvas = build_canvas(&[class("a"), class("b")], &[calls("a", "b", 1.0)], &[], &[]);
    assert_eq!(canvas.nodes.len(), 2);
    assert_eq!(canvas.edges.len(), 1);
    let value = canvas.to_value();
    let node = value.as_object().unwrap().get("nodes").unwrap().as_array().unwrap()[0]
        .as_object()
        .unwrap();
    assert!(node.get("id").unwrap().as_str().is_some());
    for key in ["x", "y", "width", "height"] {
        assert!(matches!(node.get(key), Some(Value::Number(_))), "{key}");
    }
    assert_eq!(node.get("type").unwrap().as_str().unwrap().to_string_lossy(), "text");
    assert_eq!(canvas.edges[0].from_node, "a");
    assert_eq!(canvas.edges[0].to_node, "b");
}

#[test]
fn skips_edges_whose_endpoints_are_missing() {
    let edges = [calls("a", "csharp::unresolved::Foo", 1.0)];
    assert!(build_canvas(&[class("a")], &edges, &[], &[]).edges.is_empty());
}

// -- ppr.test.ts ----------------------------------------------------------------------------------

fn ppr(edges: &[VaultEdge], seed: &str, opts: PprOptions) -> Vec<(String, f64)> {
    run_ppr(edges, &[seed.to_owned()], opts)
}

fn score(scores: &[(String, f64)], id: &str) -> f64 {
    scores.iter().find(|s| s.0 == id).map_or(0.0, |s| s.1)
}

fn sum(scores: &[(String, f64)]) -> f64 {
    scores.iter().map(|s| s.1).sum()
}

fn options(epsilon: f64) -> PprOptions {
    PprOptions {
        damping: Some(0.15),
        iterations: Some(30.0),
        epsilon: Some(epsilon),
    }
}

#[test]
fn single_seed_converges_and_the_seed_dominates() {
    let edges = [calls("a", "b", 0.0), calls("b", "c", 0.0), calls("c", "a", 0.0)];
    let scores = ppr(&edges, "a", options(1e-6));
    assert!(score(&scores, "a") > score(&scores, "b"));
    assert!(score(&scores, "a") > score(&scores, "c"));
    assert!((sum(&scores) - 1.0).abs() < 0.005);
}

#[test]
fn returns_nothing_if_no_seed_matches_a_symbol() {
    assert!(ppr(&[], "nonexistent", PprOptions::default()).is_empty());
}

#[test]
fn handles_disconnected_subgraphs() {
    let edges = [calls("a", "b", 0.0), calls("x", "y", 0.0)];
    let scores = ppr(&edges, "a", PprOptions::default());
    assert!(score(&scores, "a") + score(&scores, "b") > 0.99);
}

#[test]
fn scores_sum_to_one_with_dangling_nodes() {
    let edges = [calls("a", "b", 0.0), calls("a", "c", 0.0)];
    let scores = ppr(&edges, "a", options(1e-8));
    assert!((sum(&scores) - 1.0).abs() < 0.0005);
}

// -- query-pipeline.test.ts -----------------------------------------------------------------------

fn ranked(chunk_id: &str, score: f64) -> Ranked {
    Ranked {
        chunk_id: chunk_id.to_owned(),
        score,
    }
}

#[test]
fn combines_two_ranked_lists_with_rrf() {
    let fused = rrf_fuse(
        &[ranked("a", 10.0), ranked("b", 5.0)],
        &[ranked("b", 0.9), ranked("c", 0.7)],
        60.0,
    );
    assert_eq!(fused[0].chunk_id, "b");
    assert_eq!(fused.len(), 3);
}

#[test]
fn rrf_of_empty_inputs_is_empty() {
    assert!(rrf_fuse(&[], &[], 60.0).is_empty());
}

#[test]
fn greedily_picks_chunks_up_to_the_budget() {
    let items = [("a", 100.0), ("b", 200.0), ("c", 50.0)];
    let packed = pack_by_budget(items, 180.0, |i| i.1);
    let ids = |list: &[(&str, f64)]| list.iter().map(|i| i.0.to_owned()).collect::<Vec<_>>();
    assert_eq!(ids(&packed.kept), ["a", "c"]);
    assert_eq!(ids(&packed.dropped), ["b"]);
}

// -- write-hook.test.ts ---------------------------------------------------------------------------

struct Vault {
    asked: Rc<RefCell<Vec<String>>>,
    takes_ms: f64,
}

impl ReindexingVault for Vault {
    fn root_path(&self) -> String {
        "/proj".to_owned()
    }

    fn reindex_file(&self, rel_path: String) -> LocalFuture<'static, Result<bool, AppError>> {
        self.asked.borrow_mut().push(rel_path);
        let takes_ms = self.takes_ms;
        Box::pin(async move {
            if takes_ms > 0.0 {
                sleep(takes_ms).await;
            }
            Ok(true)
        })
    }
}

/// What `after_write` said, and what the vault was asked to reindex.
fn after_write(path: &'static str, budget_ms: f64, takes_ms: f64) -> (Option<String>, Vec<String>) {
    let asked = Rc::new(RefCell::new(Vec::new()));
    let said = Rc::new(RefCell::new(None));
    let hook = WriteHook {
        vault: Rc::new(Vault {
            asked: asked.clone(),
            takes_ms,
        }),
        budget_ms,
        logger: None,
    };
    let out = said.clone();
    run(async move {
        *out.borrow_mut() = hook.after_write(path).await.unwrap();
    })
    .unwrap();
    let asked = asked.borrow().clone();
    let said = said.borrow().clone();
    (said, asked)
}

#[test]
fn write_hook_reindexes_within_budget() {
    let (_, asked) = after_write("/proj/Assets/A.cs", 200.0, 0.0);
    assert_eq!(asked, ["Assets/A.cs"]);
}

#[test]
fn write_hook_warns_when_the_budget_is_exceeded() {
    let (said, _) = after_write("/proj/Assets/A.cs", 10.0, 50.0);
    assert!(said.unwrap().to_lowercase().contains("vault may be stale"));
}

#[test]
fn write_hook_leaves_paths_outside_the_vault_alone() {
    let (_, asked) = after_write("/other/place/a.cs", 200.0, 0.0);
    assert!(asked.is_empty());
}

// -- discovery.test.ts ----------------------------------------------------------------------------

/// The listed paths, or those of one language.
fn listed(root: String, lang: Option<&'static str>) -> Vec<String> {
    let out = Rc::new(RefCell::new(Vec::new()));
    let seen = out.clone();
    run(async move {
        let scan = scan_indexable_files(&root).await;
        seen.borrow_mut().extend(
            scan.files
                .into_iter()
                .filter(|f| lang.is_none_or(|l| f.lang.as_str() == l))
                .map(|f| f.path),
        );
    })
    .unwrap();
    out.borrow().clone()
}

#[test]
fn detects_a_unity_project_by_its_sentinels() {
    let root = unity_mini();
    run(async move {
        let roots = discover_unity_roots(&root).await.unwrap();
        assert_eq!(roots.assets, "Assets");
        assert_eq!(roots.project_settings, "ProjectSettings");
        assert_eq!(roots.packages, "Packages");
    })
    .unwrap();
}

#[test]
fn finds_no_unity_roots_in_other_folders() {
    let root = env!("CARGO_MANIFEST_DIR");
    run(async move {
        assert!(discover_unity_roots(root).await.is_none());
    })
    .unwrap();
}

#[test]
fn lists_cs_files_under_assets() {
    let cs = listed(unity_mini(), Some("csharp"));
    assert!(cs.contains(&"Assets/Scripts/Player.cs".to_owned()));
    assert!(cs.contains(&"Assets/Scripts/Enemy.cs".to_owned()));
}

#[test]
fn ignores_library_temp_obj_and_bin() {
    let folder = Folder::new();
    for ignored in ["Library", "Temp", "obj", "bin"] {
        folder.write(&format!("Assets/{ignored}/Built.cs"), "class Built {}");
    }
    folder.write("Assets/Kept.cs", "class Kept {}");
    assert_eq!(listed(folder.root.clone(), None), ["Assets/Kept.cs"]);
    let fixture = listed(unity_mini(), None);
    assert!(fixture.iter().all(|p| {
        ["/Library/", "/Temp/", "/obj/", "/bin/"]
            .iter()
            .all(|part| !p.contains(part))
    }));
}

#[test]
fn does_not_list_oversized_files() {
    let folder = Folder::new();
    folder.write("Huge.ts", &"x".repeat(2 * 1024 * 1024 + 1));
    assert!(!listed(folder.root.clone(), None).contains(&"Huge.ts".to_owned()));
}

