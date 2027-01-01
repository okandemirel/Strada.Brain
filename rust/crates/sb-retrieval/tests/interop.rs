//! Store files written by the original in a Node process are read by the port, and the other
//! way round. Needs `node` and the repository's `node_modules`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::Path;
use std::process::Command;

use sb_contracts::rag::types::{VectorEntry, VectorSearchHit};
use sb_js::json::{Object, Value, parse, stringify};
use sb_replay::{TempDir, object};
use sb_retrieval::rag::chunk_json::chunk_from_value;
use sb_retrieval::rag::hnsw::hnsw_vector_store::HnswVectorStore;
use sb_retrieval::rag::vector_store::FileVectorStore;

const DIMENSIONS: usize = 8;

fn number(n: usize) -> Value {
    Value::Number(n as f64)
}

fn text(s: String) -> Value {
    s.as_str().into()
}

fn vector(i: usize) -> Vec<f64> {
    (0..DIMENSIONS)
        .map(|d| (((i * 31 + d * 17) % 97) as f64 / 97.0) - 0.45)
        .collect()
}

fn vector_value(v: &[f64]) -> Value {
    Value::Array(v.iter().map(|&n| Value::Number(n)).collect())
}

fn chunk(i: usize) -> Value {
    object([
        ("id", text(format!("c{i}"))),
        ("filePath", text(format!("/p/Ünit {}.cs", i % 5))),
        (
            "content",
            text(format!("class C{i} {{ /* π 𝄞 \" \\ */ }}\n")),
        ),
        ("startLine", number(1)),
        ("endLine", number(2)),
        ("kind", "class".into()),
        ("contentHash", text(format!("h{i}"))),
        ("indexedAt", number(1_700_000_000_000)),
        ("language", "csharp".into()),
        ("fileContentHash", text(format!("f{}", i % 5))),
    ])
}

fn entries() -> Vec<VectorEntry> {
    (0..40)
        .map(|i| VectorEntry {
            id: format!("c{i}"),
            vector: vector(i),
            chunk: chunk_from_value(&chunk(i)),
            added_at: 1.0,
            access_count: 0.0,
            last_accessed_at: None,
        })
        .collect()
}

fn input(quantization: &str) -> Value {
    let entries = (0..40)
        .map(|i| {
            object([
                ("id", text(format!("c{i}"))),
                ("vector", vector_value(&vector(i))),
                ("chunk", chunk(i)),
                ("addedAt", number(1)),
                ("accessCount", number(0)),
            ])
        })
        .collect();
    object([
        ("entries", Value::Array(entries)),
        ("query", vector_value(&vector(7))),
        (
            "config",
            object([
                ("dimensions", number(DIMENSIONS)),
                ("quantization", quantization.into()),
            ]),
        ),
    ])
}

/// Runs the original on `dir` and returns what it saw.
fn original(work: &str, kind: &str, op: &str, dir: &str, quantization: &str) -> Value {
    let repository =
        sb_log::node_fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
            .unwrap();
    let sandbox = repository.join("rust/crates/sb-replay/node/sandbox.mjs");
    let (given, got) = (format!("{work}/input.json"), format!("{work}/output.json"));
    fs::write(&given, stringify(&input(quantization)).unwrap()).unwrap();
    let status = Command::new("node")
        .args(["--import", "tsx", "--import"])
        .arg(format!("file://{}", sandbox.to_str().unwrap()))
        .arg(repository.join("rust/fixtures/sb-retrieval/W4-RET1/driver.ts"))
        .args([kind, op, dir, &given, &got])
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
        .env("HOME", work)
        .env("TMPDIR", work)
        .env("TSX_DISABLE_CACHE", "1")
        .env("TZ", "UTC")
        .status()
        .expect("node is needed to run the original beside the port");
    assert!(status.success(), "{kind} {op}");
    parse(&fs::read_to_string(&got).unwrap()).unwrap()
}

enum Store {
    Hnsw(HnswVectorStore),
    Flat(FileVectorStore),
}

/// The same steps as `driver.ts`, in the port.
fn port(work: &str, kind: &str, op: &str, dir: &str, quantization: &str) -> Value {
    sb_log::create_logger("error", &format!("{work}/port.log")).unwrap();
    let (kind, write, dir) = (kind == "flat", op == "write", dir.to_owned());
    let mut config = Object::new();
    config.insert("dimensions", number(DIMENSIONS));
    config.insert("quantization", quantization);
    let found = sb_rt::run(async move {
        let store = if kind {
            Store::Flat(FileVectorStore::new(&dir, DIMENSIONS as f64))
        } else {
            Store::Hnsw(HnswVectorStore::new(&dir, &config))
        };
        let query = vector(7);
        let (count, files, hits) = match &store {
            Store::Hnsw(store) => {
                store.initialize().await.unwrap();
                if write {
                    store.upsert(entries()).await.unwrap();
                    store.remove(vec!["c3".to_owned()]).await.unwrap();
                }
                let seen = (
                    store.count(),
                    store.list_indexed_files(),
                    store.search(&query, 8.0).unwrap(),
                );
                store.shutdown().await.unwrap();
                seen
            }
            Store::Flat(store) => {
                store.initialize().unwrap();
                if write {
                    store.upsert(entries()).await.unwrap();
                    store.remove(vec!["c3".to_owned()]).unwrap();
                }
                let seen = (
                    store.count(),
                    store.list_indexed_files(),
                    store.search(&query, 8.0).unwrap(),
                );
                store.shutdown().unwrap();
                seen
            }
        };
        let files = files
            .into_iter()
            .map(|f| {
                Value::Array(vec![
                    text(f.file_path),
                    f.file_content_hash.map_or(Value::Null, text),
                ])
            })
            .collect();
        let hits = hits
            .into_iter()
            .map(|h: VectorSearchHit| {
                Value::Array(vec![
                    text(h.id),
                    Value::Number(h.score),
                    Value::String(h.chunk.base.content.clone()),
                ])
            })
            .collect();
        std::rc::Rc::new(object([
            ("count", Value::Number(count)),
            ("files", Value::Array(files)),
            ("hits", Value::Array(hits)),
        ]))
    })
    .unwrap();
    (*found).clone()
}

/// Equal, scores within what hnswlib's single precision keeps.
fn assert_same(a: &Value, b: &Value, what: &str) {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => assert!((a - b).abs() < 1e-6, "{what}: {a} {b}"),
        (Value::Array(a), Value::Array(b)) => {
            assert_eq!(a.len(), b.len(), "{what}");
            a.iter().zip(b).for_each(|(a, b)| assert_same(a, b, what));
        }
        (Value::Object(a), Value::Object(b)) => {
            assert_eq!(a.len(), b.len(), "{what}");
            for (key, value) in a.iter() {
                let other = b.get(key.clone()).unwrap();
                assert_same(value, other, what);
            }
        }
        _ => assert_eq!(a, b, "{what}"),
    }
}

/// `first` writes the store, `second` opens it, and `first` opens what `second` saved back.
fn round_trip(kind: &str, quantization: &str, original_first: bool) {
    let work = TempDir::new().unwrap();
    let work = work.path().to_string();
    let dir = format!("{work}/store");
    let side = |by_original: bool, op: &str| {
        if by_original {
            original(&work, kind, op, &dir, quantization)
        } else {
            port(&work, kind, op, &dir, quantization)
        }
    };
    let what = format!("{kind} {quantization} original_first={original_first}");
    let written = side(original_first, "write");
    let read = side(!original_first, "read");
    assert_same(&written, &read, &what);
    assert_same(&written, &side(original_first, "read"), &what);
}

#[test]
fn a_store_the_original_wrote_with_hnswlib_opens_and_goes_back() {
    round_trip("hnsw-native", "none", true);
    round_trip("hnsw-native", "scalar", true);
}

#[test]
fn a_store_the_port_wrote_opens_in_the_original_with_hnswlib() {
    round_trip("hnsw-native", "none", false);
}

#[test]
fn exact_index_files_go_both_ways() {
    round_trip("hnsw-exact", "none", true);
    round_trip("hnsw-exact", "none", false);
}

#[test]
fn flat_store_files_and_their_manifest_go_both_ways() {
    round_trip("flat", "none", true);
    round_trip("flat", "none", false);
}
