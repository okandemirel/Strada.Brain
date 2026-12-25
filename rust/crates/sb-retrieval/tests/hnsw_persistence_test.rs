//! `src/rag/hnsw/hnsw-persistence.test.ts`. The vectors the original reads off the store's maps
//! are read here from the files a save writes.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

#[path = "support/stored.rs"]
mod stored;
mod support;

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::rag::types::VectorEntry;
use sb_js::json::{Value, parse, stringify};
use sb_replay::TempDir;
use sb_retrieval::rag::StoreError;
use sb_retrieval::rag::hnsw::hnsw_vector_store::{HnswVectorStore, create_hnsw_vector_store};
use sb_rt::{set_immediate, start};
use support::{config, entry, n, read_json, run, text, write_json};

const DIMENSIONS: usize = 64;
const SIDECAR: &str = "vectors.f64";

/// Irrational-looking, so float32 narrowing or rounding does not go unnoticed.
fn vector(seed: usize) -> Vec<f64> {
    (0..DIMENSIONS)
        .map(|i| ((seed * 31 + i * 7) as f64).sin() / 3.0)
        .collect()
}

fn item(id: &str, seed: usize) -> VectorEntry {
    entry(
        id,
        &format!("/test/{id}.cs"),
        &format!("class {id} {{}}"),
        vector(seed),
    )
}

fn items(count: usize) -> Vec<VectorEntry> {
    (0..count).map(|i| item(&format!("c{i}"), i + 1)).collect()
}

async fn open_with(
    dir: &str,
    dimensions: usize,
    max_elements: usize,
    quantization: &str,
) -> Result<HnswVectorStore, StoreError> {
    let settings = config(
        dimensions,
        &[
            ("maxElements", n(max_elements)),
            ("M", n(8)),
            ("efConstruction", n(50)),
            ("efSearch", n(32)),
            ("metric", text("cosine")),
            ("quantization", text(quantization)),
        ],
    );
    create_hnsw_vector_store(dir, &settings).await
}

async fn open(dir: &str) -> HnswVectorStore {
    open_with(dir, DIMENSIONS, 500, "none").await.unwrap()
}

fn metadata_member(metadata: &Value, key: &str) -> Value {
    metadata
        .as_object()
        .unwrap()
        .get(key)
        .cloned()
        .unwrap_or_default()
}

fn without_vectors_format(metadata: &Value) -> Value {
    let mut object = metadata.as_object().unwrap().clone();
    object.remove("vectorsFormat");
    Value::Object(object)
}

fn size(file: &str) -> u64 {
    std::fs::metadata(file).unwrap().len()
}

#[test]
fn keeps_vector_data_out_of_metadata_json() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().to_string();
    run(async move {
        let store = open(&dir).await;
        store.upsert_batch(items(40)).await.unwrap();
        store.save_index(&dir).await.unwrap();
        store.shutdown().await.unwrap();

        let metadata = read_json(format!("{dir}/metadata.json"));
        assert_eq!(
            metadata_member(&metadata, "vectorsByIndex"),
            Value::Array(vec![])
        );
        let sidecar = format!("{dir}/{SIDECAR}");
        assert_eq!(size(&sidecar), (12 + 40 * (4 + DIMENSIONS * 8)) as u64);
    });
}

#[test]
fn round_trips_vectors_exactly_at_full_double_precision() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().to_string();
    run(async move {
        let store = open(&dir).await;
        store.upsert_batch(items(25)).await.unwrap();
        store.save_index(&dir).await.unwrap();
        let before = stored::by_id(&dir);
        store.shutdown().await.unwrap();
        assert_eq!(before.len(), 25);

        let reopened = open(&dir).await;
        let again = format!("{dir}/again");
        reopened.save_index(&again).await.unwrap();
        assert_eq!(stored::by_id(&again), before);
        reopened.shutdown().await.unwrap();

        assert!(before.values().flatten().any(|&v| f64::from(v as f32) != v));
    });
}

#[test]
fn still_loads_a_store_written_in_the_old_inline_json_format() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().to_string();
    run(async move {
        let store = open(&dir).await;
        store.upsert_batch(items(10)).await.unwrap();
        store.save_index(&dir).await.unwrap();
        let before = stored::by_id(&dir);
        let inline: Vec<Value> = stored::sidecar(&dir)
            .into_iter()
            .map(|(label, row)| {
                Value::Array(vec![
                    Value::Number(f64::from(label)),
                    Value::Array(row.into_iter().map(Value::Number).collect()),
                ])
            })
            .collect();
        store.shutdown().await.unwrap();

        let metadata_path = format!("{dir}/metadata.json");
        let mut metadata = without_vectors_format(&read_json(&metadata_path));
        let Value::Object(object) = &mut metadata else {
            unreachable!()
        };
        object.insert("vectorsByIndex", Value::Array(inline));
        let pretty = stringify(&metadata).unwrap();
        std::fs::write(&metadata_path, pretty).unwrap();
        std::fs::remove_file(format!("{dir}/{SIDECAR}")).unwrap();

        let reopened = open(&dir).await;
        // Saving again migrates the old store onto the sidecar.
        reopened.save_index(&dir).await.unwrap();
        assert_eq!(stored::by_id(&dir), before);
        assert!(std::path::Path::new(&format!("{dir}/{SIDECAR}")).exists());
        let saved = parse(&std::fs::read_to_string(&metadata_path).unwrap()).unwrap();
        assert_eq!(
            metadata_member(&saved, "vectorsByIndex"),
            Value::Array(vec![])
        );
        reopened.shutdown().await.unwrap();
    });
}

#[test]
fn stays_responsive_to_the_event_loop_while_building_the_index() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().to_string();
    run(async move {
        let store = open_with(&dir, DIMENSIONS, 2000, "none").await.unwrap();
        let entries = items(600);

        // A turn of the event loop before the batch is done means the batch gave one up.
        let finished = Rc::new(Cell::new(false));
        let ran_during_build = Rc::new(Cell::new(false));
        let (done, ran) = (finished.clone(), ran_during_build.clone());
        let ticker = start(async move {
            while !done.get() {
                set_immediate().await;
                if !done.get() {
                    ran.set(true);
                }
            }
        });

        store.upsert_batch(entries).await.unwrap();
        finished.set(true);
        ticker.await;
        store.shutdown().await.unwrap();

        assert!(
            ran_during_build.get(),
            "event loop ran during the index build"
        );
    });
}

async fn saved_store(dir: &str, count: usize) {
    let store = open(dir).await;
    store.upsert_batch(items(count)).await.unwrap();
    store.save_index(dir).await.unwrap();
    store.shutdown().await.unwrap();
}

#[test]
fn refuses_to_open_a_truncated_sidecar_instead_of_silently_loading_nothing() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().to_string();
    run(async move {
        saved_store(&dir, 10).await;
        let sidecar = format!("{dir}/{SIDECAR}");
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(&sidecar)
            .unwrap();
        file.set_len(size(&sidecar) - 5).unwrap();

        let error = open_with(&dir, DIMENSIONS, 500, "none")
            .await
            .err()
            .unwrap();
        assert!(error.to_string().contains("unusable"), "{error}");
    });
}

#[test]
fn refuses_a_sidecar_written_for_a_different_embedding_width() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().to_string();
    run(async move {
        saved_store(&dir, 5).await;
        let error = open_with(&dir, DIMENSIONS * 2, 500, "none")
            .await
            .err()
            .unwrap();
        assert!(error.to_string().contains("dimensions"), "{error}");
    });
}

#[test]
fn refuses_an_inline_format_index_written_for_a_different_width_no_sidecar_to_catch_it() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().to_string();
    run(async move {
        saved_store(&dir, 5).await;
        let metadata_path = format!("{dir}/metadata.json");
        write_json(
            &metadata_path,
            &without_vectors_format(&read_json(&metadata_path)),
        );
        std::fs::remove_file(format!("{dir}/{SIDECAR}")).unwrap();

        let error = open_with(&dir, DIMENSIONS / 2, 500, "none")
            .await
            .err()
            .unwrap();
        assert!(
            error.to_string().contains("built for 64 dimensions"),
            "{error}"
        );
    });
}

#[test]
fn does_not_destroy_the_index_when_a_compaction_finds_vectors_missing() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().to_string();
    run(async move {
        saved_store(&dir, 10).await;
        // Without the sidecar the current format has no vector for any chunk.
        std::fs::remove_file(format!("{dir}/{SIDECAR}")).unwrap();
        let store = open(&dir).await;
        assert_eq!(store.count(), 10.0);
        store.rebuild_index().await.unwrap();
        assert_eq!(store.count(), 10.0);
        store.shutdown().await.unwrap();
    });
}

#[test]
fn keeps_quantized_data_out_of_metadata_json_and_rebuilds_it_on_load_with_finite_stats() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().to_string();
    run(async move {
        let count = 100;
        let store = open_with(&dir, DIMENSIONS, 500, "scalar").await.unwrap();
        store.upsert_batch(items(count)).await.unwrap();
        store.shutdown().await.unwrap();

        // A few hundred bytes of chunk bookkeeping per entry.
        assert!(size(&format!("{dir}/metadata.json")) < (count * 600) as u64);

        let reopened = open_with(&dir, DIMENSIONS, 500, "scalar").await.unwrap();
        assert_eq!(reopened.count(), count as f64);
        assert!(reopened.get_memory_usage().unwrap().is_finite());
        let stats = reopened.get_hnsw_stats().unwrap();
        assert!(stats.memory_usage_bytes.is_finite());
        assert!(stats.quantization.unwrap().compression_ratio > 1.0);
        reopened.shutdown().await.unwrap();
    });
}
