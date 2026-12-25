//! `src/vault/fts-camel-case.test.ts`: camelCase searchability in the lexical index.

#![allow(clippy::unwrap_used)]

use sb_contracts::vault::vault_interface::{VaultChunk, VaultFile, VaultFileKind, VaultFileLang};
use sb_js::JsString;
use sb_js::json::Value;
use sb_replay::TempDir;
use sb_retrieval::vault::fts_query::{compound_variants, escape_fts_query};
use sb_retrieval::vault::sqlite_vault_store::{SqliteVaultStore, fts_text};
use sb_sqlite::{Db, DbError};

const PATH: &str = "Assets/Scripts/Combat.cs";
const CONTENT: &str = "public void UpdateBuff(int id) { HTTPServer.Send(id); }";

fn file() -> VaultFile {
    VaultFile {
        path: PATH.to_owned(),
        blob_hash: "h".to_owned(),
        mtime_ms: 0.0,
        size: 100.0,
        lang: VaultFileLang::Csharp,
        kind: VaultFileKind::Source,
        indexed_at: 0.0,
    }
}

fn chunk() -> VaultChunk {
    VaultChunk {
        chunk_id: "c1".to_owned(),
        path: PATH.to_owned(),
        start_line: 1.0,
        end_line: 3.0,
        content: JsString::from(CONTENT),
        token_count: 12.0,
    }
}

fn split(text: &str) -> String {
    fts_text(&JsString::from(text)).to_string_lossy()
}

fn hits(store: &SqliteVaultStore, query: &str) -> Vec<String> {
    store
        .search_fts(&JsString::from(query), 10.0)
        .into_iter()
        .map(|h| h.chunk_id)
        .collect()
}

fn open(db: &Db, path: &str) -> SqliteVaultStore {
    let store = SqliteVaultStore::new(db, path).unwrap();
    store.migrate().unwrap();
    store
}

/// A store holding the one file and chunk.
fn seeded(db: &Db, path: &str) -> SqliteVaultStore {
    let store = open(db, path);
    store.upsert_file(&file()).unwrap();
    store.upsert_chunk(&chunk()).unwrap();
    store
}

/// Runs statements on the database behind the store's back.
fn raw<R: Send + 'static>(
    db: &Db,
    path: &str,
    job: impl FnOnce(&sb_sqlite::Connection) -> Result<R, DbError> + Send + 'static,
) -> R {
    let handle = db.open(path).unwrap();
    let out = db.with(&handle, job).unwrap();
    db.close(&handle).unwrap();
    out
}

#[test]
fn fts_text_splits_camel_case_and_pascal_case_identifiers() {
    assert!(split("UpdateBuff").contains("Update Buff"));
}

#[test]
fn fts_text_splits_an_acronym_run_from_the_word_that_follows_it() {
    // HTTPServer -> "HTTP Server", not "H T T P Server".
    assert!(split("HTTPServer").contains("HTTP Server"));
}

#[test]
fn fts_text_keeps_the_original_spelling_so_exact_lookup_still_matches() {
    assert!(split("UpdateBuff").contains("UpdateBuff"));
}

#[test]
fn fts_text_leaves_text_without_compound_identifiers_untouched() {
    assert_eq!(split("just some plain words"), "just some plain words");
}

#[test]
fn finds_a_pascal_case_symbol_when_searched_as_separate_words() {
    let dir = TempDir::new().unwrap();
    let db = Db::spawn().unwrap();
    let store = seeded(&db, &dir.join("index.db"));
    assert_eq!(hits(&store, "update buff"), ["c1"]);
    store.close().unwrap();
}

#[test]
fn still_finds_it_by_its_exact_spelling() {
    let dir = TempDir::new().unwrap();
    let db = Db::spawn().unwrap();
    let store = seeded(&db, &dir.join("index.db"));
    assert_eq!(hits(&store, "UpdateBuff"), ["c1"]);
    store.close().unwrap();
}

#[test]
fn re_indexes_a_database_written_before_fts_text_existed() {
    let dir = TempDir::new().unwrap();
    let db = Db::spawn().unwrap();
    let path = dir.join("index.db");
    seeded(&db, &path).close().unwrap();

    // Rewrite the FTS row the way the previous build did and reset the version stamp.
    raw(&db, &path, |c| {
        sb_sqlite::run(c, "DELETE FROM vault_chunks_fts", &[])?;
        sb_sqlite::run(
            c,
            "INSERT INTO vault_chunks_fts (content, chunk_id, path) VALUES (?, ?, ?)",
            &[Value::from(CONTENT), Value::from("c1"), Value::from(PATH)],
        )?;
        sb_sqlite::run(c, "PRAGMA user_version = 0", &[])?;
        Ok(())
    });

    let stale = raw(&db, &path, |c| {
        sb_sqlite::all(
            c,
            "SELECT chunk_id FROM vault_chunks_fts WHERE vault_chunks_fts MATCH ?",
            &[Value::from("update buff")],
        )
    });
    assert!(stale.is_empty(), "fixture is a genuinely stale index");

    let upgraded = open(&db, &path);
    assert_eq!(hits(&upgraded, "update buff"), ["c1"]);
    upgraded.close().unwrap();
}

#[test]
fn does_not_rebuild_a_second_time() {
    let dir = TempDir::new().unwrap();
    let db = Db::spawn().unwrap();
    let path = dir.join("index.db");
    seeded(&db, &path).close().unwrap();

    let version = raw(&db, &path, |c| {
        let row = sb_sqlite::get(c, "PRAGMA user_version", &[])?;
        sb_sqlite::run(c, "DELETE FROM vault_chunks_fts", &[])?;
        Ok(row.and_then(|r| r.get("user_version").and_then(Value::as_number)))
    });
    assert!(version.unwrap() > 0.0);

    let second = open(&db, &path);
    // Still empty: migrate() did not run the rebuild again.
    assert!(hits(&second, "update buff").is_empty());
    second.close().unwrap();
}

fn variants(tokens: &[&str]) -> Vec<String> {
    let tokens: Vec<JsString> = tokens.iter().map(|t| JsString::from(*t)).collect();
    compound_variants(&tokens)
        .iter()
        .map(JsString::to_string_lossy)
        .collect()
}

fn escaped(query: &str) -> String {
    escape_fts_query(&JsString::from(query))
        .unwrap()
        .to_string_lossy()
}

#[test]
fn offers_the_concatenation_adjacent_words_could_spell_longest_runs_included() {
    assert_eq!(variants(&["Update", "Buff"]), ["UpdateBuff"]);
    assert_eq!(
        variants(&["update", "buff", "duration"]),
        ["updatebuff", "updatebuffduration", "buffduration"]
    );
    // Only identifier-shaped words.
    assert!(variants(&["update", "42%"]).is_empty());
    assert!(variants(&["single"]).is_empty());
}

#[test]
fn keeps_every_loose_term_and_adds_the_compound_so_recall_never_drops() {
    let expression = escaped("Update Buff");
    assert!(expression.contains("\"Update\""));
    assert!(expression.contains("\"Buff\""));
    assert!(expression.contains("\"UpdateBuff\""));
    assert!(expression.contains("OR \"Update Buff\""));
}

#[test]
fn ranks_the_definition_first_for_a_human_typed_identifier_against_a_noisy_index() {
    let dir = TempDir::new().unwrap();
    let db = Db::spawn().unwrap();
    let noisy = seeded(&db, &dir.join("index.db"));
    // Twenty chunks that each say "update" and "buff" many times without defining the symbol.
    for i in 0..20 {
        let path = format!("Assets/Scripts/Noise{i}.cs");
        noisy
            .upsert_file(&VaultFile {
                path: path.clone(),
                blob_hash: format!("h{i}"),
                ..file()
            })
            .unwrap();
        noisy
            .upsert_chunk(&VaultChunk {
                chunk_id: format!("n{i}"),
                path,
                start_line: 1.0,
                end_line: 3.0,
                token_count: 20.0,
                content: JsString::from(
                    "// update the buff, update the buff timer, buff update pending, \
                     update buff cooldown, buff update queue, update the buff stack",
                ),
            })
            .unwrap();
    }
    let ranked = hits(&noisy, &escaped("Update Buff"));
    assert_eq!(ranked.first().map(String::as_str), Some("c1"));
    // Guard: the exact spelling still finds it, and the loose words still match.
    let exact = hits(&noisy, &escaped("UpdateBuff"));
    assert_eq!(exact.first().map(String::as_str), Some("c1"));
    assert!(hits(&noisy, &escaped("update")).len() > 1);
    noisy.close().unwrap();
}
