//! `tests/vault/sqlite-vault-store{,.symbols}.test.ts`: the two cases no earlier test asserts.
//! The others are named in `fixtures/sb-retrieval/W10-VLT1/ported-tests.txt`.

#![allow(clippy::unwrap_used)]

use sb_contracts::vault::vault_interface::{
    VaultChunk, VaultFile, VaultFileKind, VaultFileLang, VaultWikilink,
};
use sb_js::JsString;
use sb_replay::TempDir;
use sb_retrieval::vault::sqlite_vault_store::{ReindexInput, SqliteVaultStore};
use sb_sqlite::Db;

fn migrated() -> (SqliteVaultStore, TempDir) {
    let dir = TempDir::new().unwrap();
    let store = SqliteVaultStore::new(&Db::spawn().unwrap(), &dir.join("index.db")).unwrap();
    store.migrate().unwrap();
    (store, dir)
}

fn file(path: &str) -> VaultFile {
    VaultFile {
        path: path.to_owned(),
        blob_hash: "h".to_owned(),
        mtime_ms: 0.0,
        size: 1.0,
        lang: VaultFileLang::Csharp,
        kind: VaultFileKind::Source,
        indexed_at: 0.0,
    }
}

fn chunk(id: &str, line: f64, content: &str) -> VaultChunk {
    VaultChunk {
        chunk_id: id.to_owned(),
        path: "A.cs".to_owned(),
        start_line: line,
        end_line: line + 1.0,
        content: JsString::from(content),
        token_count: 3.0,
    }
}

#[test]
fn search_fts_returns_every_chunk_with_the_word() {
    let (store, _dir) = migrated();
    store.upsert_file(&file("A.cs")).unwrap();
    store
        .upsert_chunk(&chunk("c1", 1.0, "player jumps high"))
        .unwrap();
    store
        .upsert_chunk(&chunk("c2", 3.0, "enemy attacks player"))
        .unwrap();
    let mut ids: Vec<String> = store
        .search_fts(&JsString::from("player"), 10.0)
        .into_iter()
        .map(|h| h.chunk_id)
        .collect();
    ids.sort();
    assert_eq!(ids, ["c1", "c2"]);
    store.close().unwrap();
}

#[test]
fn update_wikilink_target_re_resolves_and_keeps_the_original_token() {
    let (store, _dir) = migrated();
    store
        .run_reindex_txn(ReindexInput {
            path: "n1.md".to_owned(),
            file: file("n1.md"),
            chunks: Vec::new(),
            symbols: Vec::new(),
            edges: Vec::new(),
            wikilinks: vec![VaultWikilink {
                from_note: "n1.md".to_owned(),
                target: "n2".to_owned(),
                resolved: false,
                original_target: None,
            }],
            frontmatter: None,
            tags: None,
        })
        .unwrap();
    store
        .update_wikilink_target("n1.md", "n2", "folder/n2.md", "n2")
        .unwrap();
    store
        .update_wikilink_target("n1.md", "folder/n2.md", "archive/n2.md", "n2")
        .unwrap();
    assert!(store.list_wikilinks_to("folder/n2.md").unwrap().is_empty());
    let found = store.list_wikilinks_to("archive/n2.md").unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].target, "archive/n2.md");
    assert_eq!(found[0].original_target, Some(Some("n2".to_owned())));
    store.close().unwrap();
}
