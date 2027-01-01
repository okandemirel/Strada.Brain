//! `SqliteVaultStore` against scenarios recorded from the original
//! (`fixtures/sb-retrieval/W4-RET3/record-store.ts`), and one database file written and read by
//! both.

#![allow(clippy::unwrap_used)]

mod vault_values;

use std::path::{Path, PathBuf};
use std::process::Command;

use sb_js::json::{Object, Value, parse, stringify};
use sb_replay::{Case, Outcome, TempDir, number, object, to_number};
use sb_retrieval::vault::error::VaultError;
use sb_retrieval::vault::sqlite_vault_store::{
    ReindexInput, SqliteVaultStore, fts_text, unresolved_tail_name,
};
use sb_sqlite::{Db, DbError};
use vault_values::*;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-retrieval/W4-RET3")
        .join(name)
}

fn thrown(error: &VaultError) -> Value {
    object([(
        "err",
        object([
            ("name", error.name().into()),
            ("message", error.to_string().as_str().into()),
        ]),
    )])
}

fn done(value: Value) -> Value {
    object([("ok", value)])
}

fn outcome<T>(result: Result<T, VaultError>, value: impl FnOnce(T) -> Value) -> Value {
    match result {
        Ok(v) => done(value(v)),
        Err(error) => thrown(&error),
    }
}

fn unit(result: Result<(), VaultError>) -> Value {
    outcome(result, |()| Value::Null)
}

fn texts(items: Vec<String>) -> Value {
    Value::Array(items.iter().map(|s| s.as_str().into()).collect())
}

fn values<T>(items: &[T], value: impl Fn(&T) -> Value) -> Value {
    Value::Array(items.iter().map(value).collect())
}

fn reindex_input(v: &Value) -> ReindexInput {
    ReindexInput {
        path: text(member(v, "path")),
        file: file(member(v, "file")),
        chunks: list(member(v, "chunks")).iter().map(chunk).collect(),
        symbols: list(member(v, "symbols")).iter().map(symbol).collect(),
        edges: list(member(v, "edges")).iter().map(edge).collect(),
        wikilinks: list(member(v, "wikilinks")).iter().map(wikilink).collect(),
        frontmatter: member(v, "frontmatter").as_object().cloned(),
        tags: member(v, "tags")
            .as_array()
            .map(|tags| tags.iter().map(text).collect()),
    }
}

fn apply(db: &Db, path: &str, store: &mut Option<SqliteVaultStore>, op: &[Value]) -> Value {
    let name = text(&op[0]);
    let args = &op[1..];
    let arg = |i: usize| text(&args[i]);
    match name.as_str() {
        "open" => {
            return match SqliteVaultStore::new(db, path) {
                Ok(opened) => {
                    *store = Some(opened);
                    done(Value::Null)
                }
                Err(error) => thrown(&error),
            };
        }
        "sql" => {
            let handle = db.open(path).unwrap();
            let statements: Vec<String> = list(&args[0]).iter().map(text).collect();
            db.with(&handle, move |c| -> Result<(), DbError> {
                for statement in &statements {
                    sb_sqlite::run(c, statement, &[])?;
                }
                Ok(())
            })
            .unwrap();
            db.close(&handle).unwrap();
            return done(Value::Null);
        }
        "ftsText" => return done(Value::String(fts_text(js(&args[0])))),
        "tail" => {
            return done(unresolved_tail_name(&arg(0)).map_or(Value::Null, |t| t.as_str().into()));
        }
        _ => {}
    }
    let store = store.as_ref().unwrap();
    match name.as_str() {
        "migrate" => unit(store.migrate()),
        "close" => unit(store.close()),
        "upsertFile" => unit(store.upsert_file(&file(&args[0]))),
        "getFile" => outcome(store.get_file(&arg(0)), |f| {
            f.as_ref().map_or(Value::Null, file_value)
        }),
        "listFiles" => {
            let langs: Option<Vec<_>> = args.first().map(|filter| {
                list(member(filter, "lang"))
                    .iter()
                    .map(|l| text(l).as_str().into())
                    .collect()
            });
            outcome(store.list_files(langs.as_deref()), |f| {
                values(&f, file_value)
            })
        }
        "upsertChunk" => unit(store.upsert_chunk(&chunk(&args[0]))),
        "getChunk" => outcome(store.get_chunk(&arg(0)), |c| {
            c.as_ref().map_or(Value::Null, chunk_value)
        }),
        "chunkCount" => outcome(store.chunk_count(), number),
        "symbolCount" => outcome(store.symbol_count(), number),
        "searchFts" => done(values(
            &store.search_fts(js(&args[0]), to_number(&args[1])),
            |h| {
                object([
                    ("chunkId", h.chunk_id.as_str().into()),
                    ("score", number(h.score)),
                ])
            },
        )),
        "listSymbolsForPath" => outcome(store.list_symbols_for_path(&arg(0)), |s| {
            values(&s, symbol_value)
        }),
        "findSymbolsByName" => outcome(
            store.find_symbols_by_name(&arg(0), args.get(1).map(to_number)),
            |s| values(&s, symbol_value),
        ),
        "findCallersOf" => outcome(store.find_callers_of(&arg(0)), |e| values(&e, edge_value)),
        "listEdges" => outcome(store.list_edges(), |e| values(&e, edge_value)),
        "listWikilinks" => outcome(store.list_wikilinks(), |w| values(&w, wikilink_value)),
        "listWikilinksTo" => outcome(store.list_wikilinks_to(&arg(0)), |w| {
            values(&w, wikilink_value)
        }),
        "updateWikilinkTarget" => {
            unit(store.update_wikilink_target(&arg(0), &arg(1), &arg(2), &arg(3)))
        }
        "upsertFrontmatter" => unit(store.upsert_frontmatter(&arg(0), &arg(1), &arg(2))),
        "deleteFrontmatterByPath" => unit(store.delete_frontmatter_by_path(&arg(0))),
        "listFrontmatterByPath" => outcome(store.list_frontmatter_by_path(&arg(0)), Value::Object),
        "upsertTag" => unit(store.upsert_tag(&arg(0), &arg(1))),
        "deleteTagsByPath" => unit(store.delete_tags_by_path(&arg(0))),
        "listTagsByPath" => outcome(store.list_tags_by_path(&arg(0)), texts),
        "findPathsByTag" => outcome(store.find_paths_by_tag(&arg(0)), texts),
        "reconcileEmbeddingMode" => outcome(
            store.reconcile_embedding_mode(args[0] == Value::Bool(true)),
            |r| {
                object([
                    (
                        "previous",
                        r.previous.as_deref().map_or(Value::Null, Value::from),
                    ),
                    ("resetFiles", number(r.reset_files)),
                ])
            },
        ),
        "getMeta" => outcome(store.get_meta(&arg(0)), |m| {
            m.as_deref().map_or(Value::Null, Value::from)
        }),
        "upsertEmbedding" => {
            unit(store.upsert_embedding(&arg(0), to_number(&args[1]), to_number(&args[2]), &arg(3)))
        }
        "listHnswIdsForPath" => outcome(store.list_hnsw_ids_for_path(&arg(0)), |ids| {
            Value::Array(ids.into_iter().map(number).collect())
        }),
        "deleteFile" => unit(store.delete_file(&arg(0))),
        "runReindexTxn" => done(match store.run_reindex_txn(reindex_input(&args[0])) {
            Ok(()) => object([("ok", Value::Bool(true))]),
            Err(error) => object([("ok", Value::Bool(false)), ("error", error.as_str().into())]),
        }),
        other => panic!("unknown operation {other}"),
    }
}

fn run_ops(path: &str, ops: &[Value]) -> Vec<Value> {
    let db = Db::spawn().unwrap();
    let mut store = None;
    let results = ops
        .iter()
        .map(|op| apply(&db, path, &mut store, list(op)))
        .collect();
    if let Some(store) = store {
        store.close().unwrap();
    }
    results
}

/// What `dump` of the recording's driver gives.
fn dump(path: &str) -> Value {
    let db = Db::spawn().unwrap();
    let handle = db.open(path).unwrap();
    let out = db
        .with(&handle, |c| -> Result<Value, DbError> {
            let rows = |sql: &str| -> Result<Value, DbError> {
                Ok(Value::Array(
                    sb_sqlite::all(c, sql, &[])?
                        .into_iter()
                        .map(Value::Object)
                        .collect(),
                ))
            };
            let schema = rows("SELECT type, name, sql FROM sqlite_master ORDER BY type, name")?;
            let mut tables = Object::new();
            for table in [
                "vault_files",
                "vault_chunks",
                "vault_chunks_fts",
                "vault_embeddings",
                "vault_meta",
                "vault_symbols",
                "vault_edges",
                "vault_wikilinks",
                "vault_frontmatter",
                "vault_tags",
            ] {
                if list(&schema)
                    .iter()
                    .any(|s| text(member(s, "name")) == table)
                {
                    let sql = format!("SELECT * FROM {table} ORDER BY rowid");
                    tables.insert(table, rows(&sql)?);
                }
            }
            let version = sb_sqlite::all(c, "PRAGMA user_version", &[])?;
            Ok(object([
                ("schema", schema),
                ("rows", Value::Object(tables)),
                (
                    "userVersion",
                    version[0].get("user_version").cloned().unwrap(),
                ),
            ]))
        })
        .unwrap();
    db.close(&handle).unwrap();
    out
}

fn run(case: &Case) -> Outcome {
    let dir = TempDir::new().unwrap();
    let path = format!("{}/v.db", dir.path());
    let results = run_ops(&path, list(member(&case.input, "ops")));
    Outcome::Ok(object([
        ("results", Value::Array(results)),
        ("dump", dump(&path)),
    ]))
}

#[test]
fn recorded_store_scenarios_replay() {
    let fixture =
        std::env::var_os("SB_W4_RET3_STORE").map_or_else(|| fixture("store.json"), PathBuf::from);
    sb_replay::assert_replay(&fixture, run);
}

/// Applies operations to `db` in a Node process, with the original.
fn node_ops(dir: &Path, db: &str, ops: &[Value]) -> Value {
    let repository =
        sb_log::node_fs::canonicalize(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.."))
            .unwrap();
    let sandbox = repository.join("rust/crates/sb-replay/node/sandbox.mjs");
    let (given, got) = (dir.join("ops.json"), dir.join("out.json"));
    std::fs::write(&given, stringify(&Value::Array(ops.to_vec())).unwrap()).unwrap();
    let status = Command::new("node")
        .args(["--import", "tsx", "--import"])
        .arg(format!("file://{}", sandbox.to_str().unwrap()))
        .arg(repository.join("rust/fixtures/sb-retrieval/W4-RET3/store-driver.ts"))
        .args([Path::new(db), &given, &got])
        .current_dir(&repository)
        .env_clear()
        // Node does not start on Windows without `SystemRoot`.
        .envs(std::env::vars_os().filter(|(name, _)| {
            cfg!(windows)
                && ["SystemRoot", "TEMP", "TMP"]
                    .iter()
                    .any(|n| name.eq_ignore_ascii_case(n))
        }))
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", dir)
        .env("TMPDIR", dir)
        .status()
        .unwrap();
    assert!(status.success(), "the original failed");
    parse(&std::fs::read_to_string(&got).unwrap()).unwrap()
}

/// The recorded scenarios once more, one file passed back and forth: a few operations by the
/// original, the next few by the port, and so on. Every result and the final rows are what the
/// original gave doing all of it alone.
#[test]
fn a_database_is_read_and_written_by_both_ways() {
    let cases = sb_replay::load(&fixture("store.json")).unwrap();
    let chosen = ["legacy", "random-0", "random-1", "random-2"];
    let mut seen = 0;
    for case in cases.iter().filter(|c| chosen.contains(&c.name.as_str())) {
        let Outcome::Ok(expected) = &case.expect else {
            panic!("{}: recorded an error", case.name);
        };
        for node_first in [true, false] {
            let dir = TempDir::new().unwrap();
            let path = format!("{}/v.db", dir.path());
            let ops = list(member(&case.input, "ops"));
            // A part starts where a store is opened again, which each side does for itself.
            let mut results = Vec::new();
            let mut node = node_first;
            for part in ops.chunks(9) {
                let reopen = results.len() > 2;
                let mut part: Vec<Value> = part.to_vec();
                if reopen {
                    let open = |name: &str| Value::Array(vec![name.into()]);
                    part.splice(0..0, [open("open"), open("migrate")]);
                }
                let got = if node {
                    list(member(
                        &node_ops(Path::new(&dir.path()), &path, &part),
                        "results",
                    ))
                    .to_vec()
                } else {
                    run_ops(&path, &part)
                };
                results.extend(got.into_iter().skip(if reopen { 2 } else { 0 }));
                node = !node;
            }
            let wanted = list(member(expected, "results"));
            for (i, (want, got)) in wanted.iter().zip(&results).enumerate() {
                assert_eq!(
                    stringify(want),
                    stringify(got),
                    "{} operation {i} (node first: {node_first})",
                    case.name
                );
            }
            assert_eq!(wanted.len(), results.len());
            assert_eq!(
                stringify(member(expected, "dump")),
                stringify(&dump(&path)),
                "{} rows (node first: {node_first})",
                case.name
            );
        }
        seen += 1;
    }
    assert_eq!(seen, chosen.len());
}
