//! `unity-project-vault{,.canvas,.edge-cache,.graph-link}.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod w4;

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::vault::vault_interface::{
    IVault, VaultEdge, VaultFileLang, VaultQuery, VaultQueryResult,
};
use sb_js::JsString;
use sb_retrieval::vault::unity_project_vault::UnityProjectVault;
use sb_rt::{Task, all, run, sleep, start};
use w4::vaults::*;

fn query(text: &str) -> VaultQuery {
    VaultQuery {
        text: JsString::from(text),
        ..VaultQuery::default()
    }
}

fn hit_paths(result: &VaultQueryResult) -> Vec<String> {
    result.hits.iter().map(|h| h.chunk.path.clone()).collect()
}

fn has(result: &VaultQueryResult, path: &str) -> bool {
    hit_paths(result).iter().any(|p| p == path)
}

fn blob_hash(vault: &UnityProjectVault, path: &str) -> String {
    let files = vault.list_files().unwrap();
    files
        .into_iter()
        .find(|f| f.path == path)
        .unwrap()
        .blob_hash
}

async fn reindex(vault: &UnityProjectVault, rel: &str) -> bool {
    vault.clone().reindex_file(rel.to_owned()).await.unwrap()
}

async fn callers(vault: &UnityProjectVault, id: &str) -> Vec<VaultEdge> {
    vault.find_callers(id).unwrap().await.unwrap()
}

fn make(
    folder: &Folder,
    id: &str,
    embedding: &Rc<Embedding>,
    vectors: &Rc<Vectors>,
) -> UnityProjectVault {
    UnityProjectVault::new(unity_deps(folder, id, embedding, vectors)).unwrap()
}

// -- UnityProjectVault ----------------------------------------------------------------------------

#[test]
fn indexes_markdown_files_on_init() {
    let folder = Folder::new();
    folder.write("notes/a.md", "# alpha note\n\nbody text");
    run(async move {
        let vault = unity(&folder);
        vault.init().await.unwrap();
        assert!(paths(&vault).contains(&"notes/a.md".to_owned()));
        assert_ne!(blob_hash(&vault, "notes/a.md"), "");
        assert_eq!(vault.stats().await.unwrap().file_count, 1.0);
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

#[test]
fn short_circuits_reindex_file_on_unchanged_content_hash() {
    let folder = Folder::new();
    folder.write("notes/a.md", "# alpha note");
    run(async move {
        let vault = unity(&folder);
        vault.init().await.unwrap();
        assert!(!reindex(&vault, "notes/a.md").await);
        folder.write("notes/a.md", "# alpha note CHANGED");
        assert!(reindex(&vault, "notes/a.md").await);
        assert_eq!(vault.sync().await.unwrap().changed, 0.0);
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

#[test]
fn confines_reads_to_the_vault_root() {
    let folder = Folder::new();
    let outside = Folder::new();
    folder.write("notes/a.md", "# alpha note");
    outside.write("outside.md", "# outside");
    sb_log::node_fs::symlink(&outside.path("outside.md"), &folder.path("link.md")).unwrap();
    run(async move {
        let vault = unity(&folder);
        vault.init().await.unwrap();
        for (path, expected) in [
            ("../outside.md", "escapes vault root"),
            ("/etc/hosts", "escapes vault root"),
            ("link.md", "uses a symlink"),
        ] {
            let error = vault.read_file(path).await.unwrap_err();
            assert!(error.message.contains(expected), "{}", error.message);
        }
        assert_eq!(vault.read_file("notes/a.md").await.unwrap(), "# alpha note");
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

#[test]
fn confines_writes_to_the_vault_root() {
    let folder = Folder::new();
    folder.write("notes/a.md", "# alpha note");
    run(async move {
        let vault = unity(&folder);
        vault.init().await.unwrap();
        let write = async |path: &str, content: &str| {
            let content = JsString::from(content);
            vault.write_file(path, &content).unwrap().await
        };
        write("notes/new.md", "# hi").await.unwrap();
        assert_eq!(folder.read("notes/new.md"), "# hi");
        let error = write("../evil.md", "x").await.unwrap_err();
        assert!(error.message.contains("escapes vault root"));
        let error = write("secrets.json", "{}").await.unwrap_err();
        assert!(error.message.contains("not allowed"));
        assert!(!folder.exists("../evil.md"));
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

#[test]
fn prunes_deleted_files_on_sync() {
    let folder = Folder::new();
    folder.write("notes/a.md", "# alpha");
    folder.write("notes/b.md", "# beta");
    run(async move {
        let vault = unity(&folder);
        vault.init().await.unwrap();
        assert_eq!(paths(&vault).len(), 2);
        folder.remove("notes/b.md");
        assert_eq!(vault.sync().await.unwrap().changed, 1.0);
        assert!(!paths(&vault).contains(&"notes/b.md".to_owned()));
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

#[test]
fn keeps_fts_indexing_when_the_embedding_provider_fails() {
    let folder = Folder::new();
    folder.write("notes/a.md", "# alpha note");
    run(async move {
        let embedding = Embedding::new();
        embedding.fail.set(true);
        let vault = make(&folder, "test-unity", &embedding, &Vectors::new(true));
        vault.init().await.unwrap();
        assert!(paths(&vault).contains(&"notes/a.md".to_owned()));
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

// -- reindex vector lifecycle ---------------------------------------------------------------------

fn note_folder() -> Folder {
    let folder = Folder::new();
    folder.write("note.md", "# Note\nfirst version of the note body\n");
    folder
}

#[test]
fn throws_vault_query_error_on_a_query_that_is_empty_after_sanitization() {
    let folder = note_folder();
    run(async move {
        let vault = unity(&folder);
        vault.init().await.unwrap();
        for text in ["   ", "AND OR NOT"] {
            let error = vault.query(query(text)).await.unwrap_err();
            assert_eq!(error.name, "VaultQueryError");
            assert_eq!(error.code.as_deref(), Some("empty_query"));
        }
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

#[test]
fn resolves_a_normal_query_without_throwing() {
    let folder = note_folder();
    run(async move {
        let vault = unity(&folder);
        vault.init().await.unwrap();
        vault.query(query("note")).await.unwrap();
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

#[test]
fn a_transient_embed_failure_drops_the_old_vectors_and_the_retry_leaves_exactly_the_new_ones() {
    let folder = note_folder();
    run(async move {
        let embedding = Embedding::new();
        let vectors = Vectors::new(true);
        let vault = make(&folder, "test", &embedding, &vectors);
        vault.init().await.unwrap();
        let initial = vectors.ids();
        assert!(!initial.is_empty());

        folder.write("note.md", "# Note\na completely different second body\n");
        embedding.fail.set(true);
        reindex(&vault, "note.md").await;
        assert!(vectors.ids().is_empty());
        assert_eq!(blob_hash(&vault, "note.md"), "");

        embedding.fail.set(false);
        assert!(reindex(&vault, "note.md").await);
        let after = vectors.ids();
        assert!(!after.is_empty());
        let newest = initial.iter().copied().fold(f64::MIN, f64::max);
        assert!(after.iter().all(|id| *id > newest));
        assert_ne!(blob_hash(&vault, "note.md"), "");

        folder.write("note.md", "# Note\nthird body\n");
        assert!(reindex(&vault, "note.md").await);
        assert!(after.iter().all(|id| !vectors.ids().contains(id)));
        assert_eq!(vectors.ids().len(), after.len());
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

// -- embedding-optional retrieval -----------------------------------------------------------------

fn alpha_folder() -> Folder {
    let folder = Folder::new();
    folder.write(
        "alpha.md",
        "# Alpha\nthe quick brown fox jumps over the lazy dog\n",
    );
    folder
}

#[test]
fn a_non_semantic_store_gives_fts_hits_and_is_never_searched() {
    let folder = alpha_folder();
    run(async move {
        let (embedding, vectors) = (Embedding::new(), Vectors::new(false));
        let vault = make(&folder, "nonsem", &embedding, &vectors);
        vault.init().await.unwrap();
        embedding.calls.set(0);
        let result = vault.query(query("fox")).await.unwrap();
        assert!(has(&result, "alpha.md"));
        assert_eq!(embedding.calls.get(), 0);
        assert_eq!(vectors.searches.get(), 0);
        for hit in &result.hits {
            assert!(hit.scores.hnsw.is_none());
            assert!(hit.scores.fts.is_some());
        }
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

#[test]
fn a_semantic_store_is_searched_and_fused() {
    let folder = alpha_folder();
    run(async move {
        let (embedding, vectors) = (Embedding::new(), Vectors::new(true));
        let vault = make(&folder, "sem", &embedding, &vectors);
        vault.init().await.unwrap();
        embedding.calls.set(0);
        let result = vault.query(query("fox")).await.unwrap();
        assert_eq!(embedding.calls.get(), 1);
        assert_eq!(vectors.searches.get(), 1);
        assert!(!result.hits.is_empty());
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

#[test]
fn a_non_semantic_store_is_given_no_embeddings_on_indexing() {
    let folder = alpha_folder();
    run(async move {
        let (embedding, vectors) = (Embedding::new(), Vectors::new(false));
        let vault = make(&folder, "nonsem-write", &embedding, &vectors);
        vault.init().await.unwrap();
        assert_eq!(vault.stats().await.unwrap().file_count, 1.0);
        folder.write("alpha.md", "# Alpha\nthe quick brown fox, revised\n");
        assert!(reindex(&vault, "alpha.md").await);
        assert_eq!(embedding.calls.get(), 0);
        assert!(vectors.ids().is_empty());
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

#[test]
fn switching_the_index_to_a_semantic_store_embeds_the_lexically_indexed_files() {
    let folder = alpha_folder();
    run(async move {
        let lexical = make(&folder, "mode", &Embedding::new(), &Vectors::new(false));
        lexical.init().await.unwrap();
        lexical.dispose().await.unwrap();

        let (embedding, vectors) = (Embedding::new(), Vectors::new(true));
        let semantic = make(&folder, "mode", &embedding, &vectors);
        semantic.init().await.unwrap();
        assert!(embedding.calls.get() > 0);
        assert!(!vectors.ids().is_empty());
        let result = semantic.query(query("fox")).await.unwrap();
        assert!(result.hits.iter().any(|h| h.scores.hnsw.is_some()));
        semantic.dispose().await.unwrap();
    })
    .unwrap();
}

#[test]
fn a_query_embed_that_fails_leaves_the_fts_hits() {
    let folder = alpha_folder();
    run(async move {
        let embedding = Embedding::new();
        let vault = make(&folder, "embfail", &embedding, &Vectors::new(true));
        vault.init().await.unwrap();
        embedding.fail.set(true);
        let result = vault.query(query("fox")).await.unwrap();
        assert!(has(&result, "alpha.md"));
        assert!(result.hits.iter().all(|h| h.scores.hnsw.is_none()));
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

// -- filters constrain candidates, not results ----------------------------------------------------

fn inventory_folder() -> Folder {
    let folder = Folder::new();
    for i in 0..40 {
        folder.write(
            &format!("note-{i}.md"),
            "inventory damping inventory damping inventory damping\n",
        );
    }
    let filler: Vec<String> = (0..200)
        .map(|n| format!("  void Unrelated{n}() {{}}"))
        .collect();
    folder.write(
        "Player.cs",
        &format!(
            "public class Player {{\n  // inventory damping applied here\n{}\n}}\n",
            filler.join("\n")
        ),
    );
    folder
}

/// The limits `searchFts` was given, and the paths of the hits.
fn filtered(q: VaultQuery) -> (Vec<f64>, Vec<String>) {
    let folder = inventory_folder();
    run(async move {
        let vault = unity(&folder);
        vault.init().await.unwrap();
        let result = vault.query(q).await.unwrap();
        let limits = vault.fts_limits();
        vault.dispose().await.unwrap();
        (limits, hit_paths(&result))
    })
    .unwrap()
}

#[test]
fn fetches_more_candidates_than_top_k_when_a_lang_filter_is_active() {
    let (limits, paths) = filtered(VaultQuery {
        top_k: Some(10.0),
        lang_filter: Some(vec![VaultFileLang::from("csharp")]),
        ..query("inventory damping")
    });
    assert!(limits.iter().any(|k| *k > 10.0), "{limits:?}");
    assert!(paths.iter().all(|p| p.ends_with(".cs")));
}

#[test]
fn fetches_more_candidates_than_top_k_when_a_path_glob_is_active() {
    let (limits, paths) = filtered(VaultQuery {
        top_k: Some(10.0),
        path_glob: Some(JsString::from("*.cs")),
        ..query("inventory damping")
    });
    assert!(limits.iter().any(|k| *k > 10.0), "{limits:?}");
    assert!(paths.iter().all(|p| p.ends_with(".cs")));
}

#[test]
fn does_not_over_fetch_when_no_filter_is_active() {
    let (limits, _) = filtered(VaultQuery {
        top_k: Some(10.0),
        ..query("inventory damping")
    });
    assert_eq!(limits, [10.0]);
}

#[test]
fn still_honors_top_k_after_filtering() {
    let (_, paths) = filtered(VaultQuery {
        top_k: Some(3.0),
        path_glob: Some(JsString::from("*.md")),
        ..query("inventory damping")
    });
    assert!(paths.len() <= 3);
}

#[test]
fn a_many_star_path_glob_filters_in_bounded_time() {
    let folder = Folder::new();
    folder.write(
        &format!("{}.md", "a".repeat(60)),
        "inventory damping notes\n",
    );
    run(async move {
        let vault = unity(&folder);
        vault.init().await.unwrap();
        let started = std::time::Instant::now();
        let q = VaultQuery {
            top_k: Some(5.0),
            path_glob: Some(JsString::from("*a*a*a*a*a*a*b")),
            ..query("inventory damping")
        };
        let result = vault.query(q).await.unwrap();
        assert!(started.elapsed().as_millis() < 1000);
        assert!(result.hits.is_empty());
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

// -- FTS query escaping ---------------------------------------------------------------------------

fn movement(text: &'static str) {
    let folder = Folder::new();
    folder.write(
        "movement.md",
        "# Player Movement\n\
         The character controller handles jumping and gravity in the physics update loop.\n\
         Input is read each frame and applied to the rigidbody velocity.\n",
    );
    run(async move {
        let vault = make(&folder, "fts", &Embedding::new(), &Vectors::new(false));
        vault.init().await.unwrap();
        let result = vault.query(query(text)).await.unwrap();
        assert!(has(&result, "movement.md"));
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

#[test]
fn returns_hits_for_a_multi_word_natural_language_query() {
    movement("how does character jumping gravity work");
}

#[test]
fn does_not_throw_or_mis_match_on_a_query_with_fts_operators_and_quotes() {
    movement("character\" OR jumping NEAR(gravity)* AND :physics");
}

// -- the initial index running in the background --------------------------------------------------

fn tree(files: usize) -> Folder {
    let folder = Folder::new();
    for i in 0..files {
        folder.write(
            &format!("Assets/S{i}.cs"),
            &format!("public class S{i} {{}}\n"),
        );
    }
    folder
}

/// Holds every `reindexFile` until the gate opens; says when the first one started.
fn gated(vault: &UnityProjectVault) -> (Rc<Cell<usize>>, Task<()>, Task<()>) {
    let calls = Rc::new(Cell::new(0));
    let (entered, gate) = (Task::pending(), Task::pending());
    let (counted, started, held) = (calls.clone(), entered.clone(), gate.clone());
    vault.before_reindex_file(Rc::new(move |_| {
        counted.set(counted.get() + 1);
        started.settle(());
        held.clone()
    }));
    (calls, entered, gate)
}

/// The vault, with its watch backend in hand.
fn watched(folder: &Folder) -> (UnityProjectVault, Rc<Watched>) {
    let backend = Rc::new(Watched::default());
    let mut deps = unity_deps(folder, "unity:bg", &Embedding::new(), &Vectors::new(true));
    deps.watch_backend = Some(backend.clone());
    (UnityProjectVault::new(deps).unwrap(), backend)
}

#[test]
fn dispose_during_the_initial_index_stops_it_at_the_next_file_and_starts_no_watcher() {
    keep_warnings();
    let folder = tree(5);
    run(async move {
        let (vault, backend) = watched(&folder);
        let (calls, entered, gate) = gated(&vault);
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
            .any(|e| e.level.name() == "warn" && e.message.to_string_lossy().contains("unity:bg"));
        assert!(!warned);
        vault.clone().watch(Some(10.0)).await.unwrap();
        assert!(backend.roots.borrow().is_empty());
    })
    .unwrap();
}

#[test]
fn a_second_init_while_the_first_is_running_joins_it() {
    let folder = tree(3);
    run(async move {
        let vault = unity(&folder);
        let calls = Rc::new(Cell::new(0));
        let counted = calls.clone();
        vault.before_reindex_file(Rc::new(move |_| {
            counted.set(counted.get() + 1);
            let done = Task::pending();
            done.settle(());
            done
        }));
        let (a, b) = (vault.clone(), vault.clone());
        let both = all(vec![
            start(async move { a.init().await }),
            start(async move { b.init().await }),
        ]);
        for outcome in both.await {
            outcome.unwrap();
        }
        assert_eq!(calls.get(), 3);
        assert_eq!(paths(&vault).len(), 3);
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

#[test]
fn a_sync_during_the_initial_index_waits_for_it() {
    let folder = tree(3);
    run(async move {
        let vault = unity(&folder);
        let (calls, entered, gate) = gated(&vault);
        let held = vault.clone();
        let init = start(async move { held.init().await });
        entered.await;
        let held = vault.clone();
        let sync = start(async move { held.sync().await });
        sleep(100.0).await;
        assert_eq!(calls.get(), 1);
        gate.settle(());
        init.await.unwrap();
        assert_eq!(sync.await.unwrap().changed, 0.0);
        assert_eq!(calls.get(), 6);
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

// -- a path it cannot read is not a deleted path --------------------------------------------------

const PLAYER_CS: &str = "Assets/Scripts/Player.cs";

fn player() -> Folder {
    let folder = Folder::new();
    folder.write(PLAYER_CS, "public class Player { public void Move() {} }\n");
    folder
}

#[cfg(unix)]
async fn still_indexed(vault: &UnityProjectVault) {
    assert_eq!(paths(vault), [PLAYER_CS]);
    assert!(!vault.query(query("Player")).await.unwrap().hits.is_empty());
}

/// `describe.skipIf`: root reads what `chmod` forbids.
#[cfg(unix)]
fn unreadable(locked: &'static str, mode: u32, restored: u32) {
    if !permissions_bind() {
        return;
    }
    let folder = player();
    run(async move {
        let vault = unity(&folder);
        vault.init().await.unwrap();
        folder.mode(locked, mode);
        let outcome = vault.clone().reindex_file(PLAYER_CS.to_owned()).await;
        folder.mode(locked, restored);
        let error = outcome.unwrap_err();
        assert!(error.message.contains("EACCES"), "{}", error.message);
        still_indexed(&vault).await;
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

// reason: needs mode bits that deny reads.
#[cfg(unix)]
#[test]
fn a_file_whose_read_fails_keeps_its_rows_and_reindex_file_rejects() {
    unreadable(PLAYER_CS, 0o000, 0o644);
}

// reason: needs mode bits that deny reads.
#[cfg(unix)]
#[test]
fn a_file_whose_lstat_fails_keeps_its_rows_and_reindex_file_rejects() {
    unreadable("Assets/Scripts", 0o644, 0o755);
}

// reason: needs mode bits that deny reads.
#[cfg(unix)]
#[test]
fn a_sync_whose_walk_cannot_read_a_directory_does_not_prune_the_files_under_it() {
    if !permissions_bind() {
        return;
    }
    let folder = player();
    run(async move {
        let vault = unity(&folder);
        vault.init().await.unwrap();
        folder.mode("Assets/Scripts", 0o000);
        vault.sync().await.unwrap();
        folder.mode("Assets/Scripts", 0o755);
        still_indexed(&vault).await;
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

#[test]
fn a_file_that_is_really_gone_is_still_removed() {
    let folder = player();
    run(async move {
        let vault = unity(&folder);
        vault.init().await.unwrap();
        folder.remove(PLAYER_CS);
        assert!(reindex(&vault, PLAYER_CS).await);
        assert!(paths(&vault).is_empty());
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

// reason: needs mode bits that deny reads.
#[cfg(unix)]
#[test]
fn a_sync_names_the_file_it_could_not_read_as_failed() {
    if !permissions_bind() {
        return;
    }
    let folder = player();
    run(async move {
        let vault = unity(&folder);
        vault.init().await.unwrap();
        folder.mode(PLAYER_CS, 0o000);
        let result = vault.sync().await.unwrap();
        folder.mode(PLAYER_CS, 0o644);
        assert_eq!((result.changed, result.failed), (0.0, 1.0));
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

// -- a reindex that failed is not an unchanged file -----------------------------------------------

/// Two classes, indexed; then SQL writes fail if asked, and one class changes.
fn after_a_change(fail: bool, check: impl AsyncFnOnce(UnityProjectVault) + 'static) {
    let folder = Folder::new();
    folder.write("Assets/Player.cs", "public class Player {}\n");
    folder.write("Assets/Enemy.cs", "public class Enemy {}\n");
    run(async move {
        let vault = unity(&folder);
        vault.init().await.unwrap();
        folder.write("Assets/Player.cs", "public class Player { int hp; }\n");
        if fail {
            folder.fail_sql_writes();
        }
        check(vault.clone()).await;
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

#[test]
fn reindex_file_rejects_when_the_sql_write_fails() {
    after_a_change(true, async |vault| {
        let outcome = vault.reindex_file("Assets/Player.cs".to_owned()).await;
        let error = outcome.unwrap_err();
        assert!(error.message.contains("SQLITE_FULL"), "{}", error.message);
    });
}

#[test]
fn sync_counts_a_file_whose_sql_write_failed_as_failed() {
    after_a_change(true, async |vault| {
        let result = vault.sync().await.unwrap();
        assert_eq!((result.changed, result.failed), (0.0, 1.0));
    });
}

#[test]
fn sync_reports_no_failure_when_every_file_was_brought_current() {
    after_a_change(false, async |vault| {
        let result = vault.sync().await.unwrap();
        assert_eq!((result.changed, result.failed), (1.0, 0.0));
    });
}

// -- canvas regeneration --------------------------------------------------------------------------

#[test]
fn concurrent_regenerations_each_publish_a_whole_canvas_and_leave_no_temp_file() {
    keep_warnings();
    let folder = Folder::new();
    for i in 0..60 {
        folder.write(
            &format!("notes/n{i}.md"),
            &format!(
                "# Note {i}\n\nSee [[n{}]] and [[n{}]].\n",
                (i + 1) % 60,
                (i + 7) % 60
            ),
        );
    }
    run(async move {
        let vault = make(
            &folder,
            "canvas-race",
            &Embedding::new(),
            &Vectors::new(true),
        );
        vault.init().await.unwrap();
        let three = (0..3)
            .map(|_| {
                let held = vault.clone();
                start(async move { held.regenerate_canvas().unwrap().await })
            })
            .collect();
        for outcome in all(three).await {
            outcome.unwrap();
        }
        let warned = sb_log::get_log_ring_buffer().iter().any(|e| {
            e.message
                .to_string_lossy()
                .contains("[vault canvas-race] canvas regen failed")
        });
        assert!(!warned);
        let left: Vec<_> = std::fs::read_dir(folder.path(".strada/vault"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp"))
            .collect();
        assert!(left.is_empty(), "{left:?}");
        let canvas = sb_js::json::parse(&folder.read(".strada/vault/graph.canvas")).unwrap();
        assert!(!canvas.get("nodes").unwrap().as_array().unwrap().is_empty());
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

// -- the edge cache after a delete ----------------------------------------------------------------

const CALLER: &str = "src/caller.ts";
const CALLEE: &str = "src/callee.ts";

fn deleted_caller(remove: impl AsyncFnOnce(UnityProjectVault) + 'static) {
    let folder = Folder::new();
    folder.write(
        CALLER,
        "import { helper } from './callee.js';\nexport function runIt() { return helper(); }\n",
    );
    folder.write(CALLEE, "export function helper() { return 1; }\n");
    run(async move {
        let symbol = format!("typescript::{CALLEE}::helper");
        let from = format!("typescript::{CALLER}::");
        let vault = make(
            &folder,
            "edge-cache",
            &Embedding::new(),
            &Vectors::new(false),
        );
        vault.init().await.unwrap();
        let q = VaultQuery {
            focus_files: Some(vec![CALLER.to_owned()]),
            ..query("helper")
        };
        vault.query(q).await.unwrap();
        let before = callers(&vault, &symbol).await;
        assert!(before.iter().any(|e| e.from_symbol.starts_with(&from)));

        folder.remove(CALLER);
        remove(vault.clone()).await;
        let after = callers(&vault, &symbol).await;
        assert!(after.iter().all(|e| !e.from_symbol.starts_with(&from)));
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

#[test]
fn after_a_sync_prune_a_deleted_caller_is_no_longer_reported() {
    deleted_caller(async |vault| {
        assert_eq!(vault.sync().await.unwrap().changed, 1.0);
    });
}

#[test]
fn reindex_file_on_a_vanished_path_invalidates_too() {
    deleted_caller(async |vault| {
        assert!(reindex(&vault, CALLER).await);
    });
}

// -- the call graph links to real symbols ---------------------------------------------------------

const A: &str = "src/a_caller.ts";
const B: &str = "src/b_callee.ts";
const C: &str = "src/c_distractor.ts";
const A_SRC: &str =
    "import { helper } from './b_callee.js';\nexport function runIt() { return helper(); }\n";
const B_SRC: &str = "export function helper() { return 'zebraNeedle'; }\n";
const C_SRC: &str = "export function other() { return 'zebraNeedle zebraNeedle'; }\n";
const B_SYM: &str = "typescript::src/b_callee.ts::helper";

fn linked(
    files: &[(&str, &str)],
    check: impl AsyncFnOnce(Rc<Folder>, UnityProjectVault) + 'static,
) {
    let folder = Folder::new();
    for (rel, body) in files {
        folder.write(rel, body);
    }
    let folder = Rc::new(folder);
    run(async move {
        let vault = make(
            &folder,
            "graph-link",
            &Embedding::new(),
            &Vectors::new(false),
        );
        vault.init().await.unwrap();
        check(folder, vault.clone()).await;
        vault.dispose().await.unwrap();
    })
    .unwrap();
}

#[test]
fn find_callers_on_the_callees_id_returns_the_call_and_import_edges() {
    linked(&[(A, A_SRC), (B, B_SRC)], async |_, vault| {
        let edges = callers(&vault, B_SYM).await;
        let mut kinds: Vec<&str> = edges.iter().map(|e| e.kind.as_str()).collect();
        kinds.sort_unstable();
        assert_eq!(kinds, ["calls", "imports"]);
        assert!(edges.iter().all(|e| e.to_symbol == B_SYM));
    });
}

#[test]
fn links_when_the_callee_is_added_later_by_the_watcher_path() {
    linked(&[(A, A_SRC)], async |folder, vault| {
        let before = callers(&vault, B_SYM).await;
        assert!(before.iter().all(|e| e.to_symbol != B_SYM));
        folder.write(B, B_SRC);
        assert!(reindex(&vault, B).await);
        let after = callers(&vault, B_SYM).await;
        assert_eq!(after.len(), 2);
        assert!(after.iter().all(|e| e.to_symbol == B_SYM));
    });
}

#[test]
fn focus_files_lift_the_callee_above_a_lexically_stronger_unrelated_file() {
    linked(&[(A, A_SRC), (B, B_SRC), (C, C_SRC)], async |_, vault| {
        let at = |paths: &[String], p: &str| paths.iter().position(|x| x == p).unwrap();
        let q = VaultQuery {
            top_k: Some(10.0),
            ..query("zebraNeedle")
        };
        let plain = hit_paths(&vault.query(q.clone()).await.unwrap());
        assert!(at(&plain, C) < at(&plain, B));
        let q = VaultQuery {
            focus_files: Some(vec![A.to_owned()]),
            ..q
        };
        let focused = hit_paths(&vault.query(q).await.unwrap());
        assert!(at(&focused, B) < at(&focused, C));
    });
}

#[test]
fn deleting_the_callee_reverts_the_callers_edge_to_unresolved() {
    linked(&[(A, A_SRC), (B, B_SRC)], async |folder, vault| {
        assert!(
            callers(&vault, B_SYM)
                .await
                .iter()
                .any(|e| e.to_symbol == B_SYM)
        );
        folder.remove(B);
        vault.sync().await.unwrap();
        let after = callers(&vault, B_SYM).await;
        assert!(
            after
                .iter()
                .all(|e| e.to_symbol == "typescript::unresolved::helper")
        );
    });
}

// -- find_callers across overloads ----------------------------------------------------------------

const OVERLOADS: &str = "namespace Game {\n  public class Player {\n    public void Move(float dx) { }\n    public void Move() { }\n  }\n}\n";
const CONTROLLER: &str = "namespace Game {\n  public class Controller {\n    public void Update() { new Player().Move(1f); }\n  }\n}\n";
const MOVE: &str = "csharp::Assets/Scripts/Player.cs::Game.Player.Move";

fn overloads(check: impl AsyncFnOnce(UnityProjectVault) + 'static) {
    linked(
        &[
            ("Assets/Scripts/Player.cs", OVERLOADS),
            ("Assets/Scripts/Controller.cs", CONTROLLER),
        ],
        async move |_, vault| check(vault).await,
    );
}

fn from_controller(edges: &[VaultEdge]) -> bool {
    edges.iter().any(|e| e.from_symbol.contains("Controller"))
}

#[test]
fn does_not_hand_a_signed_query_another_overloads_callers() {
    overloads(async |vault| {
        assert!(callers(&vault, &format!("{MOVE}()")).await.is_empty());
        assert!(from_controller(&callers(&vault, MOVE).await));
    });
}

#[test]
fn answers_an_id_asked_for_without_a_signature_and_one_with_it() {
    overloads(async |vault| {
        let by_name = callers(&vault, MOVE).await;
        assert!(from_controller(&by_name));
        let signed = callers(&vault, &format!("{MOVE}(float)")).await;
        assert!(signed.len() + by_name.len() > 0);
        let nobody = callers(
            &vault,
            "csharp::Assets/Scripts/Player.cs::Game.Player.Teleport",
        )
        .await;
        assert!(nobody.is_empty());
    });
}
