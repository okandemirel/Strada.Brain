//! `src/vault/sqlite-vault-store.edge-link.test.ts`.
//!
//! An extractor's edges target `<lang>::unresolved::<name>`. Exactly one indexed symbol with that
//! name wins, ambiguity or absence stays unresolved, and the link survives either indexing order
//! and a delete.

#![allow(clippy::unwrap_used)]

use sb_contracts::vault::vault_interface::{
    EdgeKind, SymbolKind, VaultChunk, VaultEdge, VaultEdgeResolved, VaultFile, VaultFileKind,
    VaultFileLang, VaultSymbol,
};
use sb_js::json::Value;
use sb_js::{JsString, Regex, trim};
use sb_replay::TempDir;
use sb_retrieval::vault::sqlite_vault_store::{
    ReindexInput, SqliteVaultStore, unresolved_tail_name,
};
use sb_sqlite::{Db, DbError};

const CALLER_PATH: &str = "src/caller.ts";
const CALLEE_PATH: &str = "src/callee.ts";
const TWIN_PATH: &str = "src/twin.ts";

const CALLER_SYM: &str = "typescript::src/caller.ts::runIt";
const CALLEE_SYM: &str = "typescript::src/callee.ts::helper";
const TWIN_SYM: &str = "typescript::src/twin.ts::helper";
const RAW_TARGET: &str = "typescript::unresolved::helper";
const MODULE_SYM: &str = "typescript::src/caller.ts::<module>";

fn file(path: &str, hash: &str) -> VaultFile {
    VaultFile {
        path: path.to_owned(),
        blob_hash: hash.to_owned(),
        mtime_ms: 1.0,
        size: 1.0,
        lang: VaultFileLang::Typescript,
        kind: VaultFileKind::Source,
        indexed_at: 1.0,
    }
}

fn sym(symbol_id: &str, path: &str, name: &str) -> VaultSymbol {
    VaultSymbol {
        symbol_id: symbol_id.to_owned(),
        path: path.to_owned(),
        kind: SymbolKind::Function,
        name: name.to_owned(),
        display: name.to_owned(),
        start_line: 1.0,
        end_line: 3.0,
        doc: None,
    }
}

fn chunk(path: &str) -> VaultChunk {
    VaultChunk {
        chunk_id: format!("{path}#1"),
        path: path.to_owned(),
        start_line: 1.0,
        end_line: 3.0,
        content: JsString::from(format!("body of {path}")),
        token_count: 3.0,
    }
}

/// An edge as the extractor emits it.
fn edge(from: &str, to: &str, kind: EdgeKind, at_line: f64) -> VaultEdge {
    VaultEdge {
        from_symbol: from.to_owned(),
        to_symbol: to.to_owned(),
        kind,
        at_line,
        resolved: None,
    }
}

fn txn(
    store: &SqliteVaultStore,
    file: VaultFile,
    symbols: Vec<VaultSymbol>,
    edges: Vec<VaultEdge>,
) {
    let result = store.run_reindex_txn(ReindexInput {
        path: file.path.clone(),
        chunks: vec![chunk(&file.path)],
        file,
        symbols,
        edges,
        wikilinks: Vec::new(),
        frontmatter: None,
        tags: None,
    });
    assert_eq!(result, Ok(()));
}

fn index_caller(store: &SqliteVaultStore) {
    txn(
        store,
        file(CALLER_PATH, "h1"),
        vec![sym(CALLER_SYM, CALLER_PATH, "runIt")],
        vec![edge(CALLER_SYM, RAW_TARGET, EdgeKind::Calls, 2.0)],
    );
}

fn index_callee(store: &SqliteVaultStore) {
    txn(
        store,
        file(CALLEE_PATH, "h2"),
        vec![sym(CALLEE_SYM, CALLEE_PATH, "helper")],
        Vec::new(),
    );
}

fn index_twin(store: &SqliteVaultStore) {
    txn(
        store,
        file(TWIN_PATH, "h3"),
        vec![sym(TWIN_SYM, TWIN_PATH, "helper")],
        Vec::new(),
    );
}

struct Fixture {
    store: SqliteVaultStore,
    db: Db,
    dir: TempDir,
}

fn fixture() -> Fixture {
    let dir = TempDir::new().unwrap();
    let db = Db::spawn().unwrap();
    let store = SqliteVaultStore::new(&db, &dir.join("db.sqlite")).unwrap();
    store.migrate().unwrap();
    Fixture { store, db, dir }
}

fn callers(store: &SqliteVaultStore, symbol: &str) -> Vec<VaultEdge> {
    store.find_callers_of(symbol).unwrap()
}

fn targets(store: &SqliteVaultStore) -> Vec<String> {
    store
        .list_edges()
        .unwrap()
        .into_iter()
        .map(|e| e.to_symbol)
        .collect()
}

#[test]
fn links_when_the_callee_is_indexed_after_the_caller() {
    let f = fixture();
    index_caller(&f.store);
    assert!(callers(&f.store, CALLEE_SYM).is_empty());
    index_callee(&f.store);
    let found = callers(&f.store, CALLEE_SYM);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].from_symbol, CALLER_SYM);
    assert_eq!(found[0].to_symbol, CALLEE_SYM);
    assert_eq!(found[0].kind, EdgeKind::Calls);
    assert_eq!(targets(&f.store), [CALLEE_SYM]);
    f.store.close().unwrap();
}

#[test]
fn links_when_the_callee_is_indexed_before_the_caller() {
    let f = fixture();
    index_callee(&f.store);
    index_caller(&f.store);
    assert_eq!(callers(&f.store, CALLEE_SYM).len(), 1);
    assert_eq!(targets(&f.store), [CALLEE_SYM]);
    f.store.close().unwrap();
}

#[test]
fn leaves_the_target_unresolved_while_two_symbols_carry_the_name_and_links_once_one_goes_away() {
    let f = fixture();
    index_callee(&f.store);
    index_caller(&f.store);
    index_twin(&f.store); // second `helper`: ambiguous, nothing is invented
    assert!(callers(&f.store, CALLEE_SYM).is_empty());
    assert!(callers(&f.store, TWIN_SYM).is_empty());
    assert_eq!(targets(&f.store), [RAW_TARGET]);

    f.store.delete_file(TWIN_PATH).unwrap(); // back to exactly one
    assert_eq!(callers(&f.store, CALLEE_SYM).len(), 1);
    f.store.close().unwrap();
}

#[test]
fn deleting_the_callee_keeps_the_callers_edge_reverted_to_its_raw_unresolved_target() {
    let f = fixture();
    index_callee(&f.store);
    index_caller(&f.store);
    f.store.delete_file(CALLEE_PATH).unwrap();
    assert!(callers(&f.store, CALLEE_SYM).is_empty());
    assert_eq!(
        f.store.list_edges().unwrap(),
        [edge(CALLER_SYM, RAW_TARGET, EdgeKind::Calls, 2.0)]
    );
    index_callee(&f.store); // relinked without touching the caller
    assert_eq!(callers(&f.store, CALLEE_SYM).len(), 1);
    f.store.close().unwrap();
}

#[test]
fn re_indexing_the_callee_with_a_renamed_symbol_unlinks_the_old_target() {
    let f = fixture();
    index_callee(&f.store);
    index_caller(&f.store);
    txn(
        &f.store,
        file(CALLEE_PATH, "h2"),
        vec![sym(
            "typescript::src/callee.ts::helperV2",
            CALLEE_PATH,
            "helperV2",
        )],
        Vec::new(),
    );
    assert!(callers(&f.store, CALLEE_SYM).is_empty());
    assert_eq!(targets(&f.store), [RAW_TARGET]);
    f.store.close().unwrap();
}

#[test]
fn an_import_edge_with_a_name_tail_links_to_the_named_symbol_a_bare_module_import_does_not() {
    let f = fixture();
    index_callee(&f.store);
    txn(
        &f.store,
        file(CALLER_PATH, "h1"),
        vec![sym(MODULE_SYM, CALLER_PATH, "<module>")],
        vec![
            edge(
                MODULE_SYM,
                "typescript::unresolved::./callee.js#helper",
                EdgeKind::Imports,
                1.0,
            ),
            edge(
                MODULE_SYM,
                "typescript::unresolved::./side-effect.js",
                EdgeKind::Imports,
                2.0,
            ),
        ],
    );
    let mut found = targets(&f.store);
    found.sort();
    assert_eq!(
        found,
        [CALLEE_SYM, "typescript::unresolved::./side-effect.js"]
    );
    f.store.close().unwrap();
}

/// The schema as it was before the two derived columns: the same DDL without them.
fn legacy_statements() -> Vec<String> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../src/vault/schema.sql");
    let schema = std::fs::read_to_string(path).unwrap();
    let mut ddl = schema;
    for (pattern, flags) in [
        (r"--[^\n]*", "g"),
        (r"\n\s*to_name\s+TEXT,", ""),
        (r"\n\s*resolved_to\s+TEXT,", ""),
    ] {
        ddl = Regex::new(pattern, flags)
            .unwrap()
            .replace(&ddl, "")
            .unwrap();
    }
    Regex::new(r";\s*(?=\n|$)", "")
        .unwrap()
        .split(&ddl)
        .unwrap()
        .iter()
        .flatten()
        .map(|s| trim(s).to_owned())
        .filter(|s| !s.is_empty())
        .collect()
}

#[test]
fn migrate_backfills_the_link_on_a_database_indexed_before_the_columns_existed() {
    let Fixture { store, db, dir } = fixture();
    store.close().unwrap();
    let legacy_path = dir.join("legacy.sqlite");
    let statements = legacy_statements();

    let handle = db.open(&legacy_path).unwrap();
    db.with(&handle, move |c| -> Result<(), DbError> {
        sb_sqlite::pragma(c, "foreign_keys = ON")?;
        for statement in &statements {
            sb_sqlite::run(c, statement, &[])?;
        }
        let columns = sb_sqlite::all(c, "PRAGMA table_info(vault_edges)", &[])?;
        assert!(
            columns
                .iter()
                .all(|row| row.get("name") != Some(&Value::from("resolved_to")))
        );
        assert!(!columns.is_empty());
        let one = Value::Number(1.0);
        for path in [CALLER_PATH, CALLEE_PATH] {
            sb_sqlite::run(
                c,
                "INSERT INTO vault_files VALUES (?,?,?,?,?,?,?)",
                &[
                    path.into(),
                    "h".into(),
                    one.clone(),
                    one.clone(),
                    "typescript".into(),
                    "source".into(),
                    one.clone(),
                ],
            )?;
        }
        for (id, path, name) in [
            (CALLER_SYM, CALLER_PATH, "runIt"),
            (CALLEE_SYM, CALLEE_PATH, "helper"),
        ] {
            sb_sqlite::run(
                c,
                "INSERT INTO vault_symbols VALUES (?,?,?,?,?,?,?,?)",
                &[
                    id.into(),
                    path.into(),
                    "function".into(),
                    name.into(),
                    name.into(),
                    one.clone(),
                    Value::Number(3.0),
                    Value::Null,
                ],
            )?;
        }
        sb_sqlite::run(
            c,
            "INSERT INTO vault_edges (from_symbol, to_symbol, kind, at_line) VALUES (?,?,?,?)",
            &[
                CALLER_SYM.into(),
                RAW_TARGET.into(),
                "calls".into(),
                Value::Number(2.0),
            ],
        )?;
        Ok(())
    })
    .unwrap();
    db.close(&handle).unwrap();

    let store = SqliteVaultStore::new(&db, &legacy_path).unwrap();
    store.migrate().unwrap();
    assert_eq!(callers(&store, CALLEE_SYM).len(), 1);
    assert_eq!(targets(&store), [CALLEE_SYM]);
    store.close().unwrap();
}

fn tail(target: &str) -> Option<String> {
    unresolved_tail_name(target)
}

#[test]
fn unresolved_tail_name_extracts_the_bare_identifier_the_linker_may_match_on() {
    assert_eq!(
        tail("typescript::unresolved::helper").as_deref(),
        Some("helper")
    );
    assert_eq!(
        tail("csharp::unresolved::TakeDamage").as_deref(),
        Some("TakeDamage")
    );
    assert_eq!(
        tail("typescript::unresolved::./a.js#helper").as_deref(),
        Some("helper")
    );
    assert_eq!(
        tail("csharp::unresolved::UnityEngine.UI").as_deref(),
        Some("UI")
    );
}

#[test]
fn unresolved_tail_name_refuses_anything_that_is_not_a_plain_identifier() {
    assert_eq!(tail("typescript::unresolved::./a.js"), None); // bare module path
    assert_eq!(tail("typescript::unresolved::node:fs"), None);
    assert_eq!(tail("csharp::unresolved::IFoo<T>"), None); // generic
    assert_eq!(tail("csharp::unresolved::<anon>"), None);
    assert_eq!(tail("typescript::src/a.ts::helper"), None); // already a symbol id
}

/// Plan 3.11: a name-only link is a guess and says so.
#[test]
fn marks_a_unique_name_match_as_heuristic_and_an_emitted_symbol_id_as_exact() {
    let f = fixture();
    index_callee(&f.store);
    index_caller(&f.store);
    let linked = callers(&f.store, CALLEE_SYM);
    assert_eq!(linked[0].to_symbol, CALLEE_SYM);
    assert_eq!(linked[0].resolved, Some(VaultEdgeResolved::Heuristic));

    // An edge the extractor targeted by symbol id needs no guessing. Written by indexing the
    // callee again with that edge: the port has no lone edge writer.
    txn(
        &f.store,
        file(CALLEE_PATH, "h2"),
        vec![sym(CALLEE_SYM, CALLEE_PATH, "helper")],
        vec![edge(CALLEE_SYM, TWIN_SYM, EdgeKind::Calls, 9.0)],
    );
    let emitted = f
        .store
        .list_edges()
        .unwrap()
        .into_iter()
        .find(|e| e.at_line == 9.0)
        .unwrap();
    assert_eq!(emitted.to_symbol, TWIN_SYM);
    assert_eq!(emitted.resolved, Some(VaultEdgeResolved::Exact));
    f.store.close().unwrap();
}

#[test]
fn stops_claiming_a_binding_once_the_name_is_ambiguous_and_says_so_again_when_it_is_not() {
    let f = fixture();
    index_callee(&f.store);
    index_caller(&f.store);
    assert_eq!(
        callers(&f.store, CALLEE_SYM)[0].resolved,
        Some(VaultEdgeResolved::Heuristic)
    );

    // A second symbol of the same name.
    index_twin(&f.store);
    let ambiguous = f
        .store
        .list_edges()
        .unwrap()
        .into_iter()
        .find(|e| e.kind == EdgeKind::Calls && e.from_symbol == CALLER_SYM)
        .unwrap();
    assert_eq!(ambiguous.to_symbol, RAW_TARGET);
    assert_eq!(ambiguous.resolved, None);

    // The ambiguity goes away: the guess comes back, still labelled a guess.
    f.store.delete_file(TWIN_PATH).unwrap();
    let back = callers(&f.store, CALLEE_SYM);
    assert_eq!(back[0].to_symbol, CALLEE_SYM);
    assert_eq!(back[0].resolved, Some(VaultEdgeResolved::Heuristic));
    f.store.close().unwrap();
}
