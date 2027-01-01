//! `tests/vault/obsidian-vault{,.hardening}.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod w4;

use std::rc::Rc;

use sb_contracts::vault::vault_interface::{
    IVault, VaultChunk, VaultEdge, VaultFile, VaultFileKind, VaultFileLang, VaultId, VaultQuery,
    VaultWikilink,
};
use sb_js::JsString;
use sb_js::json::Value;
use sb_replay::TempDir;
use sb_retrieval::vault::obsidian_client::{NetTransport, ObsidianApiConfig};
use sb_retrieval::vault::obsidian_vault::{ObsidianVault, ObsidianVaultDeps};
use sb_retrieval::vault::path_policy::redact_paths_in_message;
use sb_retrieval::vault::sqlite_vault_store::{ReindexInput, SqliteVaultStore};
use sb_retrieval::vault::unity_project_vault::fail_canvas_writes;
use sb_rt::{all, run, start};
use sb_sqlite::Db;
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

const CANVAS: &str = ".strada/vault/graph.canvas";

/// A vault over an Obsidian API nobody listens for.
fn make(folder: &Folder, embedding: &Rc<Embedding>, vectors: &Rc<Vectors>) -> ObsidianVault {
    ObsidianVault::new(ObsidianVaultDeps {
        id: VaultId::from("obsidian:test".to_owned()),
        root_path: folder.root.clone(),
        embedding: Rc::new(Provider(embedding.clone())),
        vector_store: Rc::new(Store(vectors.clone())),
        obsidian: ObsidianApiConfig {
            api_url: "http://127.0.0.1:9".to_owned(),
            api_key: "test".to_owned(),
            cert_path: None,
            request_timeout_ms: None,
        },
        db: Db::spawn().unwrap(),
        transport: Rc::new(NetTransport(Rc::new(Api::Offline))),
    })
    .unwrap()
}

fn plain(folder: &Folder) -> ObsidianVault {
    make(folder, &Embedding::new(), &Vectors::new(true))
}

/// The store of `obsidian-vault.test.ts` does not say it is semantic, so that a hit can only come
/// from the text.
fn lexical(folder: &Folder) -> ObsidianVault {
    make(folder, &Embedding::new(), &Vectors::new(false))
}

fn with_notes(notes: &[(&str, &str)]) -> Folder {
    let folder = Folder::new();
    for (path, body) in notes {
        folder.write(path, body);
    }
    folder
}

fn test<F: Future<Output = ()> + 'static>(body: F) {
    run(body).unwrap();
}

fn query(text: &str) -> VaultQuery {
    VaultQuery {
        text: JsString::from(text),
        top_k: Some(5.0),
        ..VaultQuery::default()
    }
}

async fn links_to(vault: &ObsidianVault, path: &str) -> Vec<VaultWikilink> {
    vault.list_backlinks(path).unwrap().await.unwrap().wikilinks
}

async fn callers(vault: &ObsidianVault, id: &str) -> Vec<VaultEdge> {
    vault.find_callers(id).unwrap().await.unwrap()
}

// -- obsidian-vault.test.ts -----------------------------------------------------------------------

fn nested() -> Folder {
    with_notes(&[("Folder/Sub.md", "# Nested\n\nNestedNeedle")])
}

#[test]
fn indexes_nested_note_paths_relative_to_the_root() {
    let folder = nested();
    test(async move {
        let vault = lexical(&folder);
        vault.init().await.unwrap();
        assert!(paths(&vault).contains(&"Folder/Sub.md".to_owned()));
        let result = vault.query(query("NestedNeedle")).await.unwrap();
        assert!(result.hits.iter().any(|h| h.chunk.path == "Folder/Sub.md"));
        vault.dispose().await.unwrap();
    });
}

#[test]
fn does_not_index_metadata_or_secret_like_json() {
    let folder = nested();
    folder.write(".obsidian/app.json", "{\"token\":\"hidden\"}");
    folder.write("Folder/credentials.json", "{\"token\":\"hidden\"}");
    test(async move {
        let vault = lexical(&folder);
        vault.init().await.unwrap();
        let listed = paths(&vault);
        assert!(!listed.contains(&".obsidian/app.json".to_owned()));
        assert!(!listed.contains(&"Folder/credentials.json".to_owned()));
        vault.dispose().await.unwrap();
    });
}

async fn read_refusal(vault: &ObsidianVault, path: &str) -> String {
    vault
        .read_file(path)
        .await
        .unwrap_err()
        .message
        .to_lowercase()
}

async fn write_refusal(vault: &ObsidianVault, path: &str) -> String {
    let content = JsString::from("changed");
    let written = vault.write_file(path, &content).unwrap().await;
    written.unwrap_err().message.to_lowercase()
}

#[test]
fn enforces_the_path_policy_for_reads_and_writes() {
    let folder = nested();
    folder.write(".obsidian/app.json", "{\"theme\":\"dark\"}");
    folder.write("Folder/credentials.json", "{\"token\":\"hidden\"}");
    test(async move {
        let vault = lexical(&folder);
        for (path, said) in [
            ("/Folder/Sub.md", "path escapes vault root"),
            (".obsidian/app.json", "not allowed"),
            ("Folder/credentials.json", "not allowed"),
        ] {
            assert!(read_refusal(&vault, path).await.contains(said), "{path}");
        }
        for (path, said) in [
            ("/Folder/New.md", "path escapes vault root"),
            ("Folder/credentials.json", "not allowed"),
        ] {
            assert!(write_refusal(&vault, path).await.contains(said), "{path}");
        }
        vault.dispose().await.unwrap();
    });
}

#[test]
fn rejects_link_reads_and_fallback_writes() {
    let folder = nested();
    let outside = with_notes(&[("Leak.md", "leak")]);
    symlink(outside.path("Leak.md"), folder.path("Folder/Leak.md")).unwrap();
    test(async move {
        let vault = lexical(&folder);
        for said in [
            read_refusal(&vault, "Folder/Leak.md").await,
            write_refusal(&vault, "Folder/Leak.md").await,
        ] {
            assert!(
                said.contains("symlink") || said.contains("vault root"),
                "{said}"
            );
        }
        assert_eq!(outside.read("Leak.md"), "leak");
        vault.dispose().await.unwrap();
    });
}

// -- obsidian-vault.hardening.test.ts -------------------------------------------------------------

#[test]
fn concurrent_syncs_leave_no_orphan_vectors() {
    let folder = Folder::new();
    for i in 0..6 {
        folder.write(
            &format!("notes/N{i}.md"),
            &format!("# N{i}\n\nbody {i} [[N{}]]", (i + 1) % 6),
        );
    }
    test(async move {
        let vectors = Vectors::new(true);
        let vault = make(&folder, &Embedding::new(), &vectors);
        vault.init().await.unwrap();
        let syncs = |count: usize| {
            (0..count)
                .map(|_| {
                    let held = vault.clone();
                    start(async move { held.sync().await })
                })
                .collect()
        };
        for result in all(syncs(5)).await {
            result.unwrap();
        }
        assert_eq!(paths(&vault).len(), 6);
        let before = vectors.ids().len();
        for result in all(syncs(3)).await {
            result.unwrap();
        }
        assert_eq!(vectors.ids().len(), before);
        vault.dispose().await.unwrap();
    });
}

#[test]
fn a_wikilink_of_another_case_resolves_to_the_stored_case() {
    let folder = with_notes(&[
        ("Note.md", "# Note\n\nThe destination."),
        ("Source.md", "# Source\n\nA [[note]] link here."),
    ]);
    test(async move {
        let vault = plain(&folder);
        vault.init().await.unwrap();
        let links = links_to(&vault, "Note.md").await;
        assert!(
            links
                .iter()
                .any(|w| w.from_note == "Source.md" && w.resolved)
        );
        assert!(links.iter().all(|w| w.target == "Note.md"));
        vault.dispose().await.unwrap();
    });
}

#[test]
fn redact_rewrites_the_vault_root() {
    let folder = Folder::new();
    let leak = format!(
        "EACCES: permission denied, open '{}'",
        folder.path("Notes/x.md")
    );
    let redacted = redact_paths_in_message(&leak, &folder.root, None);
    assert!(redacted.contains("<vault>"));
    assert!(!redacted.contains(&folder.root));
}

/// The original calls the private `redactError`; here a write that the file system refuses goes
/// through it (the note's name is a folder).
#[test]
fn a_write_error_is_scrubbed_of_the_absolute_path() {
    let folder = with_notes(&[("x.md", "# x\n\nbody")]);
    std::fs::create_dir(folder.path("taken.md")).unwrap();
    test(async move {
        let vault = plain(&folder);
        vault.init().await.unwrap();
        let content = JsString::from("text");
        let error = vault.write_file("taken.md", &content).unwrap().await;
        let said = error.unwrap_err().message;
        assert!(said.contains("<vault>"), "{said}");
        assert!(!said.contains(&folder.root), "{said}");
        vault.dispose().await.unwrap();
    });
}

fn pragma_rows(db_path: &str, sql: &'static str) -> Vec<sb_js::json::Object> {
    let db = Db::spawn().unwrap();
    let handle = db.open(db_path).unwrap();
    let rows = db
        .with(&handle, move |c| sb_sqlite::all(c, sql, &[]))
        .unwrap();
    db.close(&handle).unwrap();
    rows
}

#[test]
fn a_reindex_that_breaks_a_constraint_leaves_the_tables_untouched() {
    let dir = TempDir::new().unwrap();
    let path = dir.join("idx.db");
    let store = SqliteVaultStore::new(&Db::spawn().unwrap(), &path).unwrap();
    store.migrate().unwrap();

    // The test rests on foreign keys being enforced, and on the link from a chunk to its file.
    let enforced = pragma_rows(&path, "PRAGMA foreign_keys");
    assert_eq!(enforced[0].get("foreign_keys"), Some(&Value::Number(1.0)));
    let links = pragma_rows(&path, "PRAGMA foreign_key_list(vault_chunks)");
    let text = |row: &sb_js::json::Object, key: &str| {
        row.get(key)
            .and_then(Value::as_str)
            .map(JsString::to_string_lossy)
    };
    let link = links
        .iter()
        .find(|r| text(r, "table").as_deref() == Some("vault_files"))
        .unwrap();
    assert_eq!(text(link, "from").as_deref(), Some("path"));
    assert_eq!(text(link, "to").as_deref(), Some("path"));

    let input = |name: &str, chunk_path: &str, hash: &str| ReindexInput {
        path: name.to_owned(),
        file: VaultFile {
            path: name.to_owned(),
            blob_hash: hash.to_owned(),
            mtime_ms: 1.0,
            size: 4.0,
            lang: VaultFileLang::Markdown,
            kind: VaultFileKind::Doc,
            indexed_at: 1.0,
        },
        chunks: vec![VaultChunk {
            chunk_id: format!("{name}#0"),
            path: chunk_path.to_owned(),
            start_line: 0.0,
            end_line: 1.0,
            content: JsString::from("hi"),
            token_count: 1.0,
        }],
        symbols: Vec::new(),
        edges: Vec::new(),
        wikilinks: Vec::new(),
        frontmatter: None,
        tags: None,
    };
    store
        .run_reindex_txn(input("baseline.md", "baseline.md", "aaaa"))
        .unwrap();
    assert_eq!(store.list_files(None).unwrap().len(), 1);
    assert_eq!(store.chunk_count().unwrap(), 1.0);

    let bad = store.run_reindex_txn(input("bad.md", "no-such-file.md", "bbbb"));
    assert!(bad.unwrap_err().contains("FOREIGN KEY"));
    assert_eq!(store.list_files(None).unwrap().len(), 1);
    assert_eq!(store.chunk_count().unwrap(), 1.0);
    assert!(store.get_file("bad.md").unwrap().is_none());
    store.close().unwrap();
}

#[test]
fn a_link_to_a_note_added_later_resolves_in_that_sync() {
    let folder = with_notes(&[("A.md", "# A\n\nReferencing [[B]] here.")]);
    test(async move {
        let vault = plain(&folder);
        vault.init().await.unwrap();
        let links = links_to(&vault, "B.md").await;
        assert!(!links.iter().any(|w| w.resolved && w.from_note == "A.md"));
        folder.write("B.md", "# B\n\nNew note");
        assert!(vault.sync().await.unwrap().changed > 0.0);
        let links = links_to(&vault, "B.md").await;
        assert!(
            links
                .iter()
                .any(|w| w.resolved && w.from_note == "A.md" && w.target == "B.md")
        );
        vault.dispose().await.unwrap();
    });
}

#[test]
fn a_failed_canvas_write_keeps_the_previous_file() {
    let folder = with_notes(&[("X.md", "# X")]);
    test(async move {
        let vault = plain(&folder);
        vault.init().await.unwrap();
        let before = folder.read(CANVAS);
        fail_canvas_writes(true);
        folder.write("Y.md", "# Y");
        let canvas = vault.sync().await.unwrap().canvas.unwrap();
        fail_canvas_writes(false);
        assert!(!canvas.ok);
        assert!(canvas.error.is_some());
        assert_eq!(folder.read(CANVAS), before);
        vault.dispose().await.unwrap();
    });
}

#[test]
fn a_later_sync_without_changes_writes_the_stale_canvas() {
    let folder = with_notes(&[("X.md", "# X")]);
    test(async move {
        let vault = plain(&folder);
        vault.init().await.unwrap();
        fail_canvas_writes(true);
        folder.write("Y.md", "# Y");
        let failed = vault.sync().await.unwrap();
        assert!(!failed.canvas.unwrap().ok);
        let stale = folder.read(CANVAS);
        fail_canvas_writes(false);
        let healed = vault.sync().await.unwrap();
        assert_eq!(healed.changed, 0.0);
        assert!(healed.canvas.unwrap().ok);
        assert_ne!(folder.read(CANVAS), stale);
        vault.dispose().await.unwrap();
    });
}

#[test]
fn a_link_follows_its_target_to_another_folder() {
    let folder = with_notes(&[
        ("A.md", "# A\n\nlink to [[B]] here"),
        ("B.md", "# B\n\noriginal location"),
    ]);
    test(async move {
        let vault = plain(&folder);
        vault.init().await.unwrap();
        let token = Some(Some("B".to_owned()));
        let before = links_to(&vault, "B.md").await;
        let link = before.iter().find(|w| w.from_note == "A.md").unwrap();
        assert!(link.resolved);
        assert_eq!(link.target, "B.md");
        assert_eq!(link.original_target, token);

        folder.remove("B.md");
        folder.write("sub/B.md", "# B\n\nnew location");
        vault.sync().await.unwrap();

        assert!(links_to(&vault, "B.md").await.is_empty());
        let after = links_to(&vault, "sub/B.md").await;
        let moved = after.iter().find(|w| w.from_note == "A.md").unwrap();
        assert!(moved.resolved);
        assert_eq!(moved.target, "sub/B.md");
        assert_eq!(moved.original_target, token);
        vault.dispose().await.unwrap();
    });
}

#[test]
fn a_deleted_caller_is_no_longer_reported() {
    let folder = with_notes(&[
        (
            "src/caller.ts",
            "import { helper } from './callee.js';\nexport function runIt() { return helper(); }\n",
        ),
        ("src/callee.ts", "export function helper() { return 1; }\n"),
    ]);
    test(async move {
        let vault = plain(&folder);
        vault.init().await.unwrap();
        let callee = "typescript::src/callee.ts::helper";
        let from_caller = |e: &VaultEdge| e.from_symbol.starts_with("typescript::src/caller.ts::");
        let q = VaultQuery {
            text: JsString::from("helper"),
            focus_files: Some(vec!["src/caller.ts".to_owned()]),
            ..VaultQuery::default()
        };
        vault.query(q).await.unwrap();
        assert!(callers(&vault, callee).await.iter().any(from_caller));
        folder.remove("src/caller.ts");
        assert_eq!(vault.sync().await.unwrap().changed, 1.0);
        assert!(!callers(&vault, callee).await.iter().any(from_caller));
        vault.dispose().await.unwrap();
    });
}

#[test]
fn a_failed_embed_leaves_none_of_the_old_vectors() {
    let folder = with_notes(&[("A.md", "# A\n\nfirst body")]);
    test(async move {
        let (embedding, vectors) = (Embedding::new(), Vectors::new(true));
        let vault = make(&folder, &embedding, &vectors);
        vault.init().await.unwrap();
        let initial = vectors.ids();
        assert!(!initial.is_empty());

        folder.write("A.md", "# A\n\na completely different second body");
        embedding.fail.set(true);
        let failed = IVault::reindex_file(&vault, "A.md".to_owned())
            .unwrap()
            .await;
        assert!(
            failed
                .unwrap_err()
                .message
                .contains("transient embed failure")
        );
        assert!(vectors.ids().is_empty());

        embedding.fail.set(false);
        vault.sync().await.unwrap();
        let last = initial.iter().copied().fold(0.0, f64::max);
        let now = vectors.ids();
        assert!(!now.is_empty());
        assert!(now.iter().all(|id| *id > last));
        vault.dispose().await.unwrap();
    });
}

#[test]
fn redact_replaces_the_root_and_the_home_folder() {
    let root = "/var/folders/abc/Strada.Brain";
    let home = sb_log::runtime_paths::home_dir();
    let raw = format!("ENOENT: {root}/{CANVAS}.tmp and home {home}/Documents/foo");
    let out = redact_paths_in_message(&raw, root, None);
    assert!(!out.contains(root));
    if !home.is_empty() && home != "/" {
        assert!(!out.contains(&home), "{out}");
    }
    assert!(out.contains("<vault>"));
}

#[test]
fn the_canvas_error_of_a_sync_has_no_absolute_path() {
    let folder = with_notes(&[("Z.md", "# Z")]);
    test(async move {
        let vault = plain(&folder);
        vault.init().await.unwrap();
        fail_canvas_writes(true);
        folder.write("Z2.md", "# Z2");
        let canvas = vault.sync().await.unwrap().canvas.unwrap();
        fail_canvas_writes(false);
        assert!(!canvas.ok);
        let said = canvas.error.unwrap();
        assert!(!said.contains(&folder.root), "{said}");
        assert!(said.contains("<vault>"), "{said}");
        vault.dispose().await.unwrap();
    });
}

#[test]
fn blank_text_throws_a_vault_query_error_with_code_empty_query() {
    let folder = with_notes(&[("N.md", "# N")]);
    test(async move {
        let vault = plain(&folder);
        vault.init().await.unwrap();
        for text in ["   ", "\"\"\""] {
            let error = vault.query(query(text)).await.unwrap_err();
            assert_eq!(error.name, "VaultQueryError", "{text:?}");
            assert_eq!(error.code.as_deref(), Some("empty_query"), "{text:?}");
        }
        vault.dispose().await.unwrap();
    });
}
