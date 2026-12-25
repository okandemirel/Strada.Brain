//! `src/vault/sqlite-vault-store.test.ts`.
//!
//! The port has no lone symbol, edge or wikilink writer, so those rows are seeded through
//! `run_reindex_txn`, which replaces everything stored for its path.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use sb_contracts::vault::vault_interface::{
    EdgeKind, SymbolKind, VaultChunk, VaultEdge, VaultEdgeResolved, VaultFile, VaultFileKind,
    VaultFileLang, VaultSymbol, VaultWikilink,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::TempDir;
use sb_retrieval::vault::sqlite_vault_store::{ReindexInput, SearchHit, SqliteVaultStore};
use sb_sqlite::Db;

const FOO: &str = "src/Foo.cs";
const BAR: &str = "src/Bar.cs";

/// A database file of its own; the folder goes last.
struct Scratch {
    db: Db,
    dir: TempDir,
}

impl Scratch {
    fn new() -> Self {
        Self {
            db: Db::spawn().unwrap(),
            dir: TempDir::new().unwrap(),
        }
    }

    fn path(&self) -> String {
        self.dir.join("vault.db")
    }

    fn open(&self) -> SqliteVaultStore {
        SqliteVaultStore::new(&self.db, &self.path()).unwrap()
    }
}

/// A migrated, empty store.
fn migrated() -> (SqliteVaultStore, Scratch) {
    let scratch = Scratch::new();
    let store = scratch.open();
    store.migrate().unwrap();
    (store, scratch)
}

/// A migrated store holding `src/Foo.cs`.
fn with_foo() -> (SqliteVaultStore, Scratch) {
    let (store, scratch) = migrated();
    store.upsert_file(&make_file(FOO)).unwrap();
    (store, scratch)
}

fn make_file(path: &str) -> VaultFile {
    VaultFile {
        path: path.to_owned(),
        blob_hash: "abc123".to_owned(),
        mtime_ms: 1_700_000_000_000.0,
        size: 512.0,
        lang: VaultFileLang::Csharp,
        kind: VaultFileKind::Source,
        indexed_at: 1_700_000_001_000.0,
    }
}

fn make_chunk(chunk_id: &str, path: &str, content: &str) -> VaultChunk {
    VaultChunk {
        chunk_id: chunk_id.to_owned(),
        path: path.to_owned(),
        start_line: 1.0,
        end_line: 20.0,
        content: JsString::from(content),
        token_count: 42.0,
    }
}

const CONTENT: &str = "public class Foo implements IBar zortblax";

fn default_chunk() -> VaultChunk {
    make_chunk("chunk-001", FOO, CONTENT)
}

fn make_symbol(symbol_id: &str, path: &str, name: &str) -> VaultSymbol {
    VaultSymbol {
        symbol_id: symbol_id.to_owned(),
        path: path.to_owned(),
        kind: SymbolKind::Class,
        name: name.to_owned(),
        display: "Foo (class)".to_owned(),
        start_line: 1.0,
        end_line: 100.0,
        doc: Some(JsString::from("The Foo class.")),
    }
}

fn default_symbol() -> VaultSymbol {
    make_symbol("sym-001", FOO, "Foo")
}

fn make_edge(from: &str, to: &str, at_line: f64) -> VaultEdge {
    VaultEdge {
        from_symbol: from.to_owned(),
        to_symbol: to.to_owned(),
        kind: EdgeKind::Calls,
        at_line,
        resolved: None,
    }
}

fn default_edge() -> VaultEdge {
    make_edge("sym-001", "sym-002", 42.0)
}

fn make_wikilink(from_note: &str, target: &str, resolved: bool) -> VaultWikilink {
    VaultWikilink {
        from_note: from_note.to_owned(),
        target: target.to_owned(),
        resolved,
        original_target: None,
    }
}

/// A reindex of `path` that writes the file row and nothing else.
fn input(path: &str) -> ReindexInput {
    ReindexInput {
        path: path.to_owned(),
        file: make_file(path),
        chunks: Vec::new(),
        symbols: Vec::new(),
        edges: Vec::new(),
        wikilinks: Vec::new(),
        frontmatter: None,
        tags: None,
    }
}

fn seed(store: &SqliteVaultStore, input: ReindexInput) {
    assert_eq!(store.run_reindex_txn(input), Ok(()));
}

fn seed_symbols(store: &SqliteVaultStore, symbols: Vec<VaultSymbol>) {
    seed(
        store,
        ReindexInput {
            symbols,
            ..input(FOO)
        },
    );
}

fn seed_wikilinks(store: &SqliteVaultStore, from_note: &str, links: &[(&str, bool)]) {
    seed(
        store,
        ReindexInput {
            wikilinks: links
                .iter()
                .map(|(target, resolved)| make_wikilink(from_note, target, *resolved))
                .collect(),
            ..input(from_note)
        },
    );
}

fn search(store: &SqliteVaultStore, query: &str, top_k: f64) -> Vec<SearchHit> {
    store.search_fts(&JsString::from(query), top_k)
}

fn frontmatter(store: &SqliteVaultStore, path: &str) -> BTreeMap<String, String> {
    store
        .list_frontmatter_by_path(path)
        .unwrap()
        .iter()
        .map(|(key, value)| {
            let value = match value {
                Value::String(s) => s.to_string_lossy(),
                other => panic!("not a string: {other:?}"),
            };
            (key.to_string_lossy(), value)
        })
        .collect()
}

fn pairs(items: &[(&str, &str)]) -> BTreeMap<String, String> {
    items
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

fn sorted_tags(store: &SqliteVaultStore, path: &str) -> Vec<String> {
    let mut tags = store.list_tags_by_path(path).unwrap();
    tags.sort();
    tags
}

// The one case with no TypeScript counterpart.

#[test]
fn schema_sql_is_byte_equal_to_the_originals() {
    let crate_dir = env!("CARGO_MANIFEST_DIR");
    let port = std::fs::read(format!(
        "{crate_dir}/src/vault/sqlite_vault_store/schema.sql"
    ))
    .unwrap();
    let original = std::fs::read(format!("{crate_dir}/../../../src/vault/schema.sql")).unwrap();
    assert!(port == original, "schema.sql differs");
}

// migrate

#[test]
fn migrate_runs_without_throwing_on_a_fresh_db() {
    let scratch = Scratch::new();
    let store = scratch.open();
    store.migrate().unwrap();
    store.close().unwrap();
}

#[test]
fn migrate_is_idempotent_on_the_same_instance() {
    let (store, _scratch) = migrated();
    store.migrate().unwrap();
    store.close().unwrap();
}

#[test]
fn migrate_creates_the_expected_tables() {
    let (store, scratch) = migrated();
    let handle = scratch.db.open(&scratch.path()).unwrap();
    let rows = scratch
        .db
        .with(&handle, |c| {
            sb_sqlite::all(
                c,
                "SELECT name FROM sqlite_master WHERE type='table' ORDER BY name",
                &[],
            )
        })
        .unwrap();
    scratch.db.close(&handle).unwrap();
    let tables: Vec<String> = rows
        .iter()
        .map(|row| match row.get("name") {
            Some(Value::String(s)) => s.to_string_lossy(),
            other => panic!("not a name: {other:?}"),
        })
        .collect();
    for name in [
        "vault_files",
        "vault_chunks",
        "vault_symbols",
        "vault_edges",
        "vault_wikilinks",
        "vault_frontmatter",
        "vault_tags",
        "vault_meta",
    ] {
        assert!(tables.iter().any(|t| t == name), "{name} missing");
    }
    store.close().unwrap();
}

#[test]
fn migrate_seeds_vault_meta_with_indexer_version() {
    let (store, _scratch) = migrated();
    assert_eq!(
        store.get_meta("indexer_version").unwrap().as_deref(),
        Some("phase2.v1")
    );
    store.close().unwrap();
}

// file CRUD

#[test]
fn upsert_file_and_get_file_round_trip_all_fields() {
    let (store, _scratch) = migrated();
    let f = make_file(FOO);
    store.upsert_file(&f).unwrap();
    assert_eq!(store.get_file(&f.path).unwrap(), Some(f));
    store.close().unwrap();
}

#[test]
fn get_file_returns_null_for_an_unknown_path() {
    let (store, _scratch) = migrated();
    assert_eq!(store.get_file("does/not/exist.cs").unwrap(), None);
    store.close().unwrap();
}

#[test]
fn upsert_file_is_idempotent_second_call_updates_the_row() {
    let (store, _scratch) = migrated();
    for hash in ["old", "new"] {
        store
            .upsert_file(&VaultFile {
                blob_hash: hash.to_owned(),
                ..make_file(FOO)
            })
            .unwrap();
    }
    assert_eq!(store.get_file(FOO).unwrap().unwrap().blob_hash, "new");
    store.close().unwrap();
}

#[test]
fn list_files_returns_all_files_ordered_by_path_when_no_filter() {
    let (store, _scratch) = migrated();
    store
        .upsert_file(&VaultFile {
            lang: VaultFileLang::Typescript,
            ..make_file("src/Z.ts")
        })
        .unwrap();
    store.upsert_file(&make_file("src/A.cs")).unwrap();
    let paths: Vec<String> = store
        .list_files(None)
        .unwrap()
        .into_iter()
        .map(|f| f.path)
        .collect();
    assert_eq!(paths, ["src/A.cs", "src/Z.ts"]);
    store.close().unwrap();
}

#[test]
fn list_files_filters_by_lang_correctly() {
    let (store, _scratch) = migrated();
    store.upsert_file(&make_file(FOO)).unwrap();
    store
        .upsert_file(&VaultFile {
            lang: VaultFileLang::Typescript,
            ..make_file("src/Bar.ts")
        })
        .unwrap();
    store
        .upsert_file(&VaultFile {
            lang: VaultFileLang::Markdown,
            kind: VaultFileKind::Doc,
            ..make_file("README.md")
        })
        .unwrap();

    let cs = store.list_files(Some(&[VaultFileLang::Csharp])).unwrap();
    assert_eq!(cs.len(), 1);
    assert_eq!(cs[0].lang, VaultFileLang::Csharp);

    let multi = store
        .list_files(Some(&[VaultFileLang::Csharp, VaultFileLang::Typescript]))
        .unwrap();
    assert_eq!(multi.len(), 2);
    store.close().unwrap();
}

#[test]
fn delete_file_removes_the_file_row() {
    let (store, _scratch) = with_foo();
    store.delete_file(FOO).unwrap();
    assert_eq!(store.get_file(FOO).unwrap(), None);
    store.close().unwrap();
}

// chunks

#[test]
fn upsert_chunk_and_get_chunk_round_trip_all_fields() {
    let (store, _scratch) = with_foo();
    let c = default_chunk();
    store.upsert_chunk(&c).unwrap();
    assert_eq!(store.get_chunk(&c.chunk_id).unwrap(), Some(c));
    store.close().unwrap();
}

#[test]
fn get_chunk_returns_null_for_an_unknown_chunk_id() {
    let (store, _scratch) = with_foo();
    assert_eq!(store.get_chunk("no-such-chunk").unwrap(), None);
    store.close().unwrap();
}

#[test]
fn chunk_count_reflects_the_number_of_stored_chunks() {
    let (store, _scratch) = with_foo();
    assert_eq!(store.chunk_count().unwrap(), 0.0);
    store.upsert_chunk(&make_chunk("c1", FOO, CONTENT)).unwrap();
    assert_eq!(store.chunk_count().unwrap(), 1.0);
    store
        .upsert_chunk(&VaultChunk {
            start_line: 21.0,
            end_line: 40.0,
            ..make_chunk("c2", FOO, CONTENT)
        })
        .unwrap();
    assert_eq!(store.chunk_count().unwrap(), 2.0);
    store.close().unwrap();
}

#[test]
fn upsert_chunk_is_idempotent_second_call_replaces_the_row() {
    let (store, _scratch) = with_foo();
    for content in ["old content", "new content"] {
        store
            .upsert_chunk(&make_chunk("chunk-001", FOO, content))
            .unwrap();
    }
    let got = store.get_chunk("chunk-001").unwrap().unwrap();
    assert_eq!(got.content.to_string_lossy(), "new content");
    assert_eq!(store.chunk_count().unwrap(), 1.0);
    store.close().unwrap();
}

// FTS search

fn fts_store() -> (SqliteVaultStore, Scratch) {
    let (store, scratch) = with_foo();
    store
        .upsert_chunk(&make_chunk("fts-chunk", FOO, CONTENT))
        .unwrap();
    (store, scratch)
}

#[test]
fn search_fts_returns_a_hit_for_a_word_present_in_the_indexed_content() {
    let (store, _scratch) = fts_store();
    let hits = search(&store, "zortblax", 5.0);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].chunk_id, "fts-chunk");
    store.close().unwrap();
}

#[test]
fn search_fts_returns_a_positive_score_for_the_hit() {
    let (store, _scratch) = fts_store();
    let hits = search(&store, "zortblax", 5.0);
    assert!(hits[0].score > 0.0);
    store.close().unwrap();
}

#[test]
fn search_fts_returns_nothing_for_a_word_not_present_in_the_index() {
    let (store, _scratch) = fts_store();
    assert!(search(&store, "absolutely-missing-word-xyz", 5.0).is_empty());
    store.close().unwrap();
}

#[test]
fn search_fts_does_not_fail_for_a_malformed_fts5_query() {
    let (store, _scratch) = fts_store();
    // The signature has no error: it gives a list, here an empty one.
    let hits: Vec<SearchHit> = search(&store, "AND OR", 5.0);
    assert!(hits.is_empty());
    store.close().unwrap();
}

#[test]
fn search_fts_respects_the_top_k_limit() {
    let (store, _scratch) = fts_store();
    store.upsert_file(&make_file("src/B.cs")).unwrap();
    store
        .upsert_chunk(&make_chunk("c2", "src/B.cs", "zortblax second"))
        .unwrap();
    assert_eq!(search(&store, "zortblax", 1.0).len(), 1);
    store.close().unwrap();
}

#[test]
fn search_fts_matches_scattered_multi_word_content_via_a_per_token_or_query() {
    let (store, _scratch) = fts_store();
    store.upsert_file(&make_file("src/Move.cs")).unwrap();
    store
        .upsert_chunk(&make_chunk(
            "multiword-chunk",
            "src/Move.cs",
            "the character controller handles jumping and gravity in the physics loop",
        ))
        .unwrap();
    let phrase = "\"how does character jumping gravity work\"";
    let per_token_or = format!(
        "(\"how\" OR \"does\" OR \"character\" OR \"jumping\" OR \"gravity\" OR \"work\") OR {phrase}"
    );
    assert!(search(&store, phrase, 5.0).is_empty());
    let hits = search(&store, &per_token_or, 5.0);
    assert!(!hits.is_empty());
    assert_eq!(hits[0].chunk_id, "multiword-chunk");
    store.close().unwrap();
}

// persistence across re-open

#[test]
fn data_written_by_one_instance_is_readable_by_a_new_instance_on_the_same_path() {
    let (first, scratch) = migrated();
    first
        .upsert_file(&VaultFile {
            blob_hash: "hash-persist".to_owned(),
            ..make_file("persist/Test.cs")
        })
        .unwrap();
    first.close().unwrap();

    let second = scratch.open();
    second.migrate().unwrap();
    let got = second.get_file("persist/Test.cs").unwrap();
    assert_eq!(got.unwrap().blob_hash, "hash-persist");
    second.close().unwrap();
}

// symbols

#[test]
fn symbol_and_list_symbols_for_path_round_trip_all_fields() {
    let (store, _scratch) = with_foo();
    let s = default_symbol();
    seed_symbols(&store, vec![s.clone()]);
    assert_eq!(store.list_symbols_for_path(FOO).unwrap(), [s]);
    store.close().unwrap();
}

#[test]
fn list_symbols_for_path_returns_nothing_for_a_path_with_no_symbols() {
    let (store, _scratch) = with_foo();
    assert!(
        store
            .list_symbols_for_path("src/NoSymbols.cs")
            .unwrap()
            .is_empty()
    );
    store.close().unwrap();
}

#[test]
fn find_symbols_by_name_finds_the_symbol_by_exact_name() {
    let (store, _scratch) = with_foo();
    seed_symbols(
        &store,
        vec![default_symbol(), make_symbol("sym-002", FOO, "Bar")],
    );
    let found = store.find_symbols_by_name("Foo", None).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "Foo");
    store.close().unwrap();
}

#[test]
fn find_symbols_by_name_returns_nothing_when_no_symbol_matches() {
    let (store, _scratch) = with_foo();
    assert!(
        store
            .find_symbols_by_name("NoSuchSymbol", None)
            .unwrap()
            .is_empty()
    );
    store.close().unwrap();
}

#[test]
fn symbol_write_is_idempotent_second_write_updates_the_row() {
    let (store, _scratch) = with_foo();
    // Both in one transaction, so that the second meets the first's row.
    let doc = |text: &str| VaultSymbol {
        doc: Some(JsString::from(text)),
        ..default_symbol()
    };
    seed_symbols(&store, vec![doc("old doc"), doc("new doc")]);
    let got = store.list_symbols_for_path(FOO).unwrap();
    assert_eq!(got[0].doc, Some(JsString::from("new doc")));
    store.close().unwrap();
}

#[test]
fn symbol_count_tracks_the_number_of_stored_symbols() {
    let (store, _scratch) = with_foo();
    assert_eq!(store.symbol_count().unwrap(), 0.0);
    seed_symbols(&store, vec![default_symbol()]);
    assert_eq!(store.symbol_count().unwrap(), 1.0);
    store.close().unwrap();
}

#[test]
fn symbol_with_null_doc_round_trips_correctly() {
    let (store, _scratch) = with_foo();
    seed_symbols(
        &store,
        vec![VaultSymbol {
            doc: None,
            ..default_symbol()
        }],
    );
    assert_eq!(store.list_symbols_for_path(FOO).unwrap()[0].doc, None);
    store.close().unwrap();
}

// edges

/// `sym-002` in Bar.cs, then `sym-001` in Foo.cs with the edges under test.
fn edge_store(edges: Vec<VaultEdge>) -> (SqliteVaultStore, Scratch) {
    let (store, scratch) = migrated();
    seed(
        &store,
        ReindexInput {
            symbols: vec![VaultSymbol {
                display: "Bar (class)".to_owned(),
                ..make_symbol("sym-002", BAR, "Bar")
            }],
            ..input(BAR)
        },
    );
    seed(
        &store,
        ReindexInput {
            symbols: vec![default_symbol()],
            edges,
            ..input(FOO)
        },
    );
    (store, scratch)
}

#[test]
fn edge_write_and_find_callers_of_returns_the_edge() {
    let (store, _scratch) = edge_store(vec![default_edge()]);
    // An extractor-emitted symbol id is an exact binding, not a guess.
    let expected = VaultEdge {
        resolved: Some(VaultEdgeResolved::Exact),
        ..default_edge()
    };
    assert_eq!(store.find_callers_of("sym-002").unwrap(), [expected]);
    store.close().unwrap();
}

#[test]
fn find_callers_of_returns_nothing_when_there_are_no_callers() {
    let (store, _scratch) = edge_store(Vec::new());
    assert!(store.find_callers_of("sym-999").unwrap().is_empty());
    store.close().unwrap();
}

#[test]
fn list_edges_returns_all_edges() {
    let (store, _scratch) = edge_store(vec![
        make_edge("sym-001", "sym-002", 10.0),
        make_edge("sym-001", "sym-002", 20.0),
    ]);
    assert_eq!(store.list_edges().unwrap().len(), 2);
    store.close().unwrap();
}

#[test]
fn edge_write_is_idempotent_for_the_same_composite_key() {
    // Both in one transaction: ON CONFLICT DO NOTHING.
    let (store, _scratch) = edge_store(vec![default_edge(), default_edge()]);
    assert_eq!(store.list_edges().unwrap().len(), 1);
    store.close().unwrap();
}

// wikilinks

#[test]
fn wikilink_write_and_list_wikilinks_round_trip_an_unresolved_link() {
    let (store, _scratch) = migrated();
    seed_wikilinks(&store, "notes/A.md", &[("notes/B.md", false)]);
    let list = store.list_wikilinks().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].from_note, "notes/A.md");
    assert_eq!(list[0].target, "notes/B.md");
    assert!(!list[0].resolved);
    assert_eq!(list[0].original_target, Some(None));
    store.close().unwrap();
}

#[test]
fn list_wikilinks_to_returns_only_links_pointing_to_the_given_target() {
    let (store, _scratch) = migrated();
    seed_wikilinks(
        &store,
        "notes/A.md",
        &[("notes/B.md", false), ("notes/D.md", false)],
    );
    seed_wikilinks(&store, "notes/C.md", &[("notes/B.md", false)]);
    let to = store.list_wikilinks_to("notes/B.md").unwrap();
    assert_eq!(to.len(), 2);
    let mut from: Vec<String> = to.into_iter().map(|w| w.from_note).collect();
    from.sort();
    assert_eq!(from, ["notes/A.md", "notes/C.md"]);
    store.close().unwrap();
}

#[test]
fn update_wikilink_target_re_keys_the_row_and_stores_the_original_token() {
    let (store, _scratch) = migrated();
    seed_wikilinks(&store, "notes/A.md", &[("B", false)]);
    store
        .update_wikilink_target("notes/A.md", "B", "notes/B.md", "B")
        .unwrap();

    // Old unresolved row should be gone.
    assert!(store.list_wikilinks_to("B").unwrap().is_empty());

    let new_rows = store.list_wikilinks_to("notes/B.md").unwrap();
    assert_eq!(new_rows.len(), 1);
    assert!(new_rows[0].resolved);
    assert_eq!(new_rows[0].original_target, Some(Some("B".to_owned())));
    store.close().unwrap();
}

#[test]
fn wikilink_write_is_idempotent_second_write_updates_resolved() {
    let (store, _scratch) = migrated();
    // Both in one transaction, so that the second meets the first's row.
    seed_wikilinks(
        &store,
        "notes/A.md",
        &[("notes/B.md", false), ("notes/B.md", true)],
    );
    let list = store.list_wikilinks().unwrap();
    assert_eq!(list.len(), 1);
    assert!(list[0].resolved);
    store.close().unwrap();
}

// tags

#[test]
fn upsert_tag_and_list_tags_by_path_return_the_stored_tags() {
    let (store, _scratch) = with_foo();
    store.upsert_tag(FOO, "unity").unwrap();
    store.upsert_tag(FOO, "gameplay").unwrap();
    assert_eq!(sorted_tags(&store, FOO), ["gameplay", "unity"]);
    store.close().unwrap();
}

#[test]
fn list_tags_by_path_returns_nothing_for_a_path_with_no_tags() {
    let (store, _scratch) = with_foo();
    assert!(store.list_tags_by_path(FOO).unwrap().is_empty());
    store.close().unwrap();
}

#[test]
fn upsert_tag_is_idempotent_a_duplicate_is_silently_ignored() {
    let (store, _scratch) = with_foo();
    store.upsert_tag(FOO, "unity").unwrap();
    store.upsert_tag(FOO, "unity").unwrap();
    assert_eq!(store.list_tags_by_path(FOO).unwrap().len(), 1);
    store.close().unwrap();
}

#[test]
fn find_paths_by_tag_returns_paths_that_have_the_given_tag() {
    let (store, _scratch) = with_foo();
    store.upsert_file(&make_file(BAR)).unwrap();
    store.upsert_tag(FOO, "unity").unwrap();
    store.upsert_tag(BAR, "unity").unwrap();
    store.upsert_tag(BAR, "gameplay").unwrap();
    let mut paths = store.find_paths_by_tag("unity").unwrap();
    paths.sort();
    assert_eq!(paths, [BAR, FOO]);
    store.close().unwrap();
}

#[test]
fn delete_tags_by_path_removes_all_tags_for_the_path() {
    let (store, _scratch) = with_foo();
    store.upsert_tag(FOO, "unity").unwrap();
    store.upsert_tag(FOO, "gameplay").unwrap();
    store.delete_tags_by_path(FOO).unwrap();
    assert!(store.list_tags_by_path(FOO).unwrap().is_empty());
    store.close().unwrap();
}

// frontmatter

#[test]
fn upsert_frontmatter_and_list_frontmatter_by_path_return_the_stored_pairs() {
    let (store, _scratch) = with_foo();
    store
        .upsert_frontmatter(FOO, "title", "Foo Module")
        .unwrap();
    store.upsert_frontmatter(FOO, "author", "Alice").unwrap();
    assert_eq!(
        frontmatter(&store, FOO),
        pairs(&[("title", "Foo Module"), ("author", "Alice")])
    );
    store.close().unwrap();
}

#[test]
fn list_frontmatter_by_path_returns_an_empty_object_for_a_path_with_none() {
    let (store, _scratch) = with_foo();
    assert!(frontmatter(&store, FOO).is_empty());
    store.close().unwrap();
}

#[test]
fn upsert_frontmatter_is_idempotent_second_call_updates_the_value() {
    let (store, _scratch) = with_foo();
    store.upsert_frontmatter(FOO, "title", "Old").unwrap();
    store.upsert_frontmatter(FOO, "title", "New").unwrap();
    assert_eq!(frontmatter(&store, FOO), pairs(&[("title", "New")]));
    store.close().unwrap();
}

#[test]
fn delete_frontmatter_by_path_removes_all_frontmatter_for_the_path() {
    let (store, _scratch) = with_foo();
    store
        .upsert_frontmatter(FOO, "title", "Foo Module")
        .unwrap();
    store.delete_frontmatter_by_path(FOO).unwrap();
    assert!(frontmatter(&store, FOO).is_empty());
    store.close().unwrap();
}

// deleteFile cascades child data

fn cascade_store() -> (SqliteVaultStore, Scratch) {
    let (store, scratch) = migrated();
    seed(
        &store,
        ReindexInput {
            symbols: vec![make_symbol("sym-bar", BAR, "Bar")],
            ..input(BAR)
        },
    );
    seed(
        &store,
        ReindexInput {
            chunks: vec![make_chunk("c1", FOO, CONTENT)],
            symbols: vec![make_symbol("sym-foo", FOO, "Foo")],
            edges: vec![make_edge("sym-foo", "sym-bar", 10.0)],
            wikilinks: vec![make_wikilink(FOO, "notes/B.md", false)],
            ..input(FOO)
        },
    );
    store.upsert_frontmatter(FOO, "title", "Foo").unwrap();
    store.upsert_tag(FOO, "unity").unwrap();
    // What the cases below see removed is there to begin with.
    assert_eq!(store.chunk_count().unwrap(), 1.0);
    assert_eq!(store.list_symbols_for_path(FOO).unwrap().len(), 1);
    assert_eq!(store.list_edges().unwrap().len(), 1);
    assert_eq!(store.list_wikilinks().unwrap().len(), 1);
    (store, scratch)
}

#[test]
fn delete_file_removes_the_chunk() {
    let (store, _scratch) = cascade_store();
    store.delete_file(FOO).unwrap();
    assert_eq!(store.chunk_count().unwrap(), 0.0);
    assert_eq!(store.get_chunk("c1").unwrap(), None);
    store.close().unwrap();
}

#[test]
fn delete_file_removes_symbols_belonging_to_the_file() {
    let (store, _scratch) = cascade_store();
    store.delete_file(FOO).unwrap();
    assert!(store.list_symbols_for_path(FOO).unwrap().is_empty());
    store.close().unwrap();
}

#[test]
fn delete_file_removes_edges_whose_from_symbol_belongs_to_the_file() {
    let (store, _scratch) = cascade_store();
    store.delete_file(FOO).unwrap();
    assert!(store.list_edges().unwrap().is_empty());
    store.close().unwrap();
}

#[test]
fn delete_file_removes_wikilinks_originating_from_the_file() {
    let (store, _scratch) = cascade_store();
    store.delete_file(FOO).unwrap();
    assert!(store.list_wikilinks().unwrap().is_empty());
    store.close().unwrap();
}

#[test]
fn chunk_count_returns_0_after_the_only_file_is_deleted() {
    let (store, _scratch) = cascade_store();
    store.delete_file(FOO).unwrap();
    assert_eq!(store.chunk_count().unwrap(), 0.0);
    store.close().unwrap();
}

#[test]
fn delete_file_is_a_no_op_for_a_path_that_does_not_exist() {
    let (store, _scratch) = cascade_store();
    store.delete_file("nonexistent/path.cs").unwrap();
    store.close().unwrap();
}

// runReindexTxn

fn full_input() -> ReindexInput {
    ReindexInput {
        chunks: vec![make_chunk("r-c1", FOO, CONTENT)],
        symbols: vec![make_symbol("r-sym-1", FOO, "Foo")],
        wikilinks: vec![make_wikilink(FOO, "notes/B.md", false)],
        frontmatter: Some(object(&[("title", "Reindexed")])),
        tags: Some(vec!["unity".to_owned(), "test".to_owned()]),
        ..input(FOO)
    }
}

fn object(members: &[(&str, &str)]) -> Object {
    members.iter().map(|(k, v)| (*k, Value::from(*v))).collect()
}

#[test]
fn run_reindex_txn_returns_ok_on_success() {
    let (store, _scratch) = migrated();
    assert_eq!(store.run_reindex_txn(full_input()), Ok(()));
    store.close().unwrap();
}

#[test]
fn run_reindex_txn_persists_file_chunk_symbol_wikilink_frontmatter_and_tags() {
    let (store, _scratch) = migrated();
    seed(&store, full_input());
    assert!(store.get_file(FOO).unwrap().is_some());
    assert_eq!(store.chunk_count().unwrap(), 1.0);
    assert_eq!(store.list_symbols_for_path(FOO).unwrap().len(), 1);
    assert_eq!(store.list_wikilinks().unwrap().len(), 1);
    assert_eq!(frontmatter(&store, FOO), pairs(&[("title", "Reindexed")]));
    assert_eq!(sorted_tags(&store, FOO), ["test", "unity"]);
    store.close().unwrap();
}

#[test]
fn run_reindex_txn_second_call_on_the_same_path_replaces_all_data() {
    let (store, _scratch) = migrated();
    seed(&store, full_input());
    // Its result is not asserted by the original either; what it leaves is.
    seed(
        &store,
        ReindexInput {
            chunks: vec![make_chunk("r-c2", FOO, "updated content")],
            symbols: vec![make_symbol("r-sym-2", FOO, "FooV2")],
            frontmatter: Some(object(&[("description", "v2")])),
            tags: Some(vec!["v2".to_owned()]),
            ..full_input()
        },
    );

    assert_eq!(store.chunk_count().unwrap(), 1.0);
    assert!(store.get_chunk("r-c2").unwrap().is_some());
    assert_eq!(store.get_chunk("r-c1").unwrap(), None);
    assert_eq!(store.list_symbols_for_path(FOO).unwrap()[0].name, "FooV2");
    assert_eq!(frontmatter(&store, FOO), pairs(&[("description", "v2")]));
    assert_eq!(store.list_tags_by_path(FOO).unwrap(), ["v2"]);
    store.close().unwrap();
}

#[test]
fn run_reindex_txn_clears_frontmatter_and_tags_when_their_inputs_are_null() {
    let (store, _scratch) = migrated();
    seed(&store, full_input());
    seed(
        &store,
        ReindexInput {
            frontmatter: None,
            tags: None,
            ..full_input()
        },
    );
    // The file row is deleted and written again, which cascades to both.
    assert!(store.list_tags_by_path(FOO).unwrap().is_empty());
    assert!(frontmatter(&store, FOO).is_empty());
    store.close().unwrap();
}

#[test]
fn run_reindex_txn_returns_an_error_when_a_constraint_is_violated() {
    let (store, _scratch) = migrated();
    // An edge from a symbol that is not there violates the foreign key.
    let bad = make_edge("ghost-sym", "ghost-sym2", 1.0);
    let error = store
        .run_reindex_txn(ReindexInput {
            edges: vec![bad],
            ..full_input()
        })
        .unwrap_err();
    assert!(!error.is_empty());
    store.close().unwrap();
}

// embeddings

fn embedding_store() -> (SqliteVaultStore, Scratch) {
    let (store, scratch) = with_foo();
    store
        .upsert_chunk(&make_chunk("emb-chunk", FOO, CONTENT))
        .unwrap();
    (store, scratch)
}

#[test]
fn upsert_embedding_and_list_hnsw_ids_for_path_round_trip_the_id() {
    let (store, _scratch) = embedding_store();
    store
        .upsert_embedding("emb-chunk", 7.0, 384.0, "text-embedding-3-small")
        .unwrap();
    assert_eq!(store.list_hnsw_ids_for_path(FOO).unwrap(), [7.0]);
    store.close().unwrap();
}

#[test]
fn list_hnsw_ids_for_path_returns_nothing_when_no_embeddings_are_stored() {
    let (store, _scratch) = embedding_store();
    assert!(store.list_hnsw_ids_for_path(FOO).unwrap().is_empty());
    store.close().unwrap();
}

#[test]
fn upsert_embedding_is_idempotent_second_call_updates_the_row() {
    let (store, _scratch) = embedding_store();
    store
        .upsert_embedding("emb-chunk", 7.0, 384.0, "model-v1")
        .unwrap();
    store
        .upsert_embedding("emb-chunk", 42.0, 768.0, "model-v2")
        .unwrap();
    assert_eq!(store.list_hnsw_ids_for_path(FOO).unwrap(), [42.0]);
    store.close().unwrap();
}

// close

#[test]
fn close_is_idempotent() {
    let (store, _scratch) = migrated();
    store.close().unwrap();
    store.close().unwrap();
}

#[test]
fn a_store_closed_before_migrate_complains_of_the_statement() {
    let scratch = Scratch::new();
    let store = scratch.open();
    store.close().unwrap();
    let said = |method: &str| format!("Cannot read properties of null (reading '{method}')");
    let error = store.upsert_file(&make_file(FOO)).unwrap_err();
    assert_eq!(error.to_string(), said("run"));
    let error = store.get_file(FOO).unwrap_err();
    assert_eq!(error.to_string(), said("get"));
    let error = store.list_files(None).unwrap_err();
    assert_eq!(error.to_string(), said("all"));
    let error = store.list_hnsw_ids_for_path(FOO).unwrap_err();
    assert_eq!(error.to_string(), said("all"));

    // Once migrated, the connection is what is missing.
    let (store, _scratch) = migrated();
    store.close().unwrap();
    let error = store.get_file(FOO).unwrap_err();
    assert_eq!(error.to_string(), "The database connection is not open");
}
