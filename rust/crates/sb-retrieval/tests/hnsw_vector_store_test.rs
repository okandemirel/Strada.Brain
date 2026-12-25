//! `src/rag/hnsw/hnsw-vector-store.test.ts`. Where the original replaces the native
//! `writeIndex` to hold a save open, the store's test hook does it.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use sb_contracts::LocalFuture;
use sb_contracts::rag::types::VectorEntry;
use sb_js::json::Value;
use sb_replay::TempDir;
use sb_retrieval::rag::hnsw::hnsw_vector_store::{
    HnswVectorStore, HnswWriteSerializer, create_hnsw_vector_store,
};
use sb_rt::{Task, set_immediate, sleep, start, yield_now};
use support::{Random, chunk, config, content, entry_of, n, read_json, run, text, write_json};

const DIMENSIONS: usize = 128;

fn settings(
    dimensions: usize,
    max_elements: usize,
    quantization: Option<&str>,
) -> sb_js::json::Object {
    let mut rest = vec![
        ("maxElements", n(max_elements)),
        ("M", n(8)),
        ("efConstruction", n(50)),
        ("efSearch", n(32)),
        ("metric", text("cosine")),
    ];
    if let Some(quantization) = quantization {
        rest.push(("quantization", text(quantization)));
    }
    config(dimensions, &rest)
}

/// A test's folder and the store of its `beforeEach`.
struct Ctx {
    dir: String,
    store: HnswVectorStore,
    random: RefCell<Random>,
}

impl Ctx {
    fn random_vector(&self, dimensions: usize) -> Vec<f64> {
        self.random.borrow_mut().unit_vector(dimensions)
    }

    fn entry(&self, id: &str, file: &str, content: &str) -> VectorEntry {
        entry_of(
            id,
            &chunk(id, file, content, "class"),
            self.random_vector(DIMENSIONS),
        )
    }

    fn own_file(&self, id: &str, content: &str) -> VectorEntry {
        self.entry(id, &format!("/test/{id}.cs"), content)
    }

    fn file_entries(&self, name: &str, count: usize) -> Vec<VectorEntry> {
        (0..count)
            .map(|i| {
                self.entry(
                    &format!("{name}-{i}"),
                    &format!("/test/{name}.cs"),
                    &format!("{name} {i}"),
                )
            })
            .collect()
    }

    async fn reopen(&self) -> HnswVectorStore {
        create_hnsw_vector_store(&self.dir, &settings(DIMENSIONS, 1000, Some("none")))
            .await
            .unwrap()
    }
}

fn with_store<F: Future<Output = ()> + 'static>(body: impl FnOnce(Rc<Ctx>) -> F + 'static) {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().to_string();
    run(async move {
        let store = create_hnsw_vector_store(&dir, &settings(DIMENSIONS, 1000, Some("none")))
            .await
            .unwrap();
        let ctx = Rc::new(Ctx {
            dir,
            store,
            random: RefCell::new(Random::new(7)),
        });
        body(ctx.clone()).await;
        ctx.store.shutdown().await.unwrap();
    });
}

fn one_hot(i: usize) -> Vec<f64> {
    let mut v = vec![0.0; DIMENSIONS];
    v[i] = 1.0;
    v
}

fn one_hot_entries(prefix: &str, count: usize) -> Vec<VectorEntry> {
    (0..count)
        .map(|i| {
            let id = format!("{prefix}-{i}");
            let chunk = chunk(
                &id,
                &format!("/test/{id}.cs"),
                &format!("Content {i}"),
                "class",
            );
            entry_of(&id, &chunk, one_hot(i))
        })
        .collect()
}

fn owned(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|&s| s.to_owned()).collect()
}

fn first_id(store: &HnswVectorStore, vector: &[f64]) -> Option<String> {
    store
        .search(vector, 1.0)
        .unwrap()
        .first()
        .map(|h| h.id.clone())
}

fn missing<'a>(
    store: &HnswVectorStore,
    entries: impl Iterator<Item = &'a VectorEntry>,
) -> Vec<String> {
    entries
        .filter(|e| first_id(store, &e.vector).as_deref() != Some(&e.id))
        .map(|e| e.id.clone())
        .collect()
}

/// Every save waits this long once `hnsw.index` is written; the task settles at the first.
fn hold_saves(store: &HnswVectorStore, ms: f64) -> Task<()> {
    let written: Task<()> = Task::pending();
    let first = written.clone();
    let settled = Rc::new(Cell::new(false));
    store.hold_index_writes(Rc::new(move || {
        if !settled.replace(true) {
            first.settle(());
        }
        Box::pin(sleep(ms))
    }));
    written
}

/// Turns of the event loop until the rebuild has emptied the maps.
async fn until_below_300(store: &HnswVectorStore) {
    let mut turns = 0;
    while turns < 100 && store.count() >= 300.0 {
        set_immediate().await;
        turns += 1;
    }
}

#[test]
fn should_initialize_and_shutdown() {
    with_store(|c| async move {
        assert_eq!(c.store.count(), 0.0);
    });
}

#[test]
fn should_insert_single_entry() {
    with_store(|c| async move {
        let entry = c.own_file("test-1", "public class Test {}");
        c.store.upsert(vec![entry]).await.unwrap();
        assert_eq!(c.store.count(), 1.0);
        assert!(c.store.has("test-1"));
    });
}

#[test]
fn should_insert_multiple_entries() {
    with_store(|c| async move {
        let entries = vec![
            c.own_file("test-1", "class A {}"),
            c.own_file("test-2", "class B {}"),
            c.own_file("test-3", "class C {}"),
        ];
        c.store.upsert(entries).await.unwrap();
        assert_eq!(c.store.count(), 3.0);
    });
}

#[test]
fn should_update_existing_entry() {
    with_store(|c| async move {
        c.store
            .upsert(vec![c.own_file("test-1", "original content")])
            .await
            .unwrap();
        c.store
            .upsert(vec![c.own_file("test-1", "updated content")])
            .await
            .unwrap();
        assert_eq!(c.store.count(), 1.0);
    });
}

#[test]
fn should_remove_entries_by_id() {
    with_store(|c| async move {
        let entries = vec![c.own_file("test-1", "A"), c.own_file("test-2", "B")];
        c.store.upsert(entries).await.unwrap();
        c.store.remove(owned(&["test-1"])).await.unwrap();
        assert_eq!(c.store.count(), 1.0);
        assert!(!c.store.has("test-1"));
        assert!(c.store.has("test-2"));
    });
}

#[test]
fn should_remove_entries_by_file_path() {
    with_store(|c| async move {
        let entries = vec![
            c.entry("test-1", "/test/file1.cs", "A"),
            c.entry("test-2", "/test/file1.cs", "B"),
            c.entry("test-3", "/test/file2.cs", "C"),
        ];
        c.store.upsert(entries).await.unwrap();
        c.store.remove_by_file("/test/file1.cs").await.unwrap();
        assert_eq!(c.store.count(), 1.0);
        assert!(c.store.has("test-3"));
    });
}

#[test]
fn keeps_live_non_quantized_vectors_after_background_compaction() {
    with_store(|c| async move {
        c.store
            .upsert(one_hot_entries("compact", 10))
            .await
            .unwrap();
        c.store
            .remove(owned(&["compact-0", "compact-1", "compact-2", "compact-3"]))
            .await
            .unwrap();
        sleep(100.0).await;
        assert_eq!(c.store.count(), 6.0);
        assert!(c.store.has("compact-9"));
        let results = c.store.search(&one_hot(9), 3.0).unwrap();
        assert!(results.iter().any(|hit| hit.id == "compact-9"));
    });
}

/// A serializer that records each call and runs what it is given once `gate` settles.
struct Recording {
    calls: Cell<u32>,
    gate: Task<()>,
    last: RefCell<Option<Task<()>>>,
}

impl Recording {
    fn new(gate: Task<()>) -> Rc<Self> {
        Rc::new(Recording {
            calls: Cell::new(0),
            gate,
            last: RefCell::default(),
        })
    }
}

impl HnswWriteSerializer for Recording {
    fn with_lock(
        self: Rc<Self>,
        work: Box<dyn FnOnce() -> LocalFuture<'static, ()>>,
    ) -> LocalFuture<'static, ()> {
        self.calls.set(self.calls.get() + 1);
        let gate = self.gate.clone();
        let done = start(async move {
            yield_now().await;
            gate.await;
            work().await;
        });
        *self.last.borrow_mut() = Some(done.clone());
        Box::pin(async move { done.await })
    }
}

#[test]
fn runs_the_deleted_ratio_rebuild_through_the_injected_write_serializer() {
    with_store(|c| async move {
        c.store.upsert(one_hot_entries("m1", 5)).await.unwrap();
        let open: Task<()> = Task::pending();
        open.settle(());
        let serializer = Recording::new(open);
        c.store.set_write_serializer(Some(serializer.clone()));

        c.store.remove(owned(&["m1-0", "m1-1"])).await.unwrap();
        let last = serializer.last.borrow().clone();
        last.unwrap().await;

        assert_eq!(serializer.calls.get(), 1);
        assert_eq!(c.store.count(), 3.0);
        assert!(c.store.has("m1-4"));
    });
}

#[test]
fn coalesces_concurrent_rebuild_requests_behind_the_rebuildscheduled_guard() {
    with_store(|c| async move {
        c.store.upsert(one_hot_entries("m1", 5)).await.unwrap();
        let gate: Task<()> = Task::pending();
        let serializer = Recording::new(gate.clone());
        c.store.set_write_serializer(Some(serializer.clone()));

        c.store.remove(owned(&["m1-0", "m1-1"])).await.unwrap();
        c.store.remove(owned(&["m1-2"])).await.unwrap();
        assert_eq!(serializer.calls.get(), 1);

        gate.settle(());
        sleep(20.0).await;
    });
}

#[test]
fn a_file_removed_while_the_rebuild_is_re_adding_the_index_stays_removed() {
    with_store(|c| async move {
        // The 300 survivors are more than one 128-point slice.
        let mut entries = c.file_entries("gone", 200);
        entries.extend(c.file_entries("kept", 200));
        entries.extend(c.file_entries("victim", 100));
        c.store.upsert(entries).await.unwrap();
        c.store.remove_by_file("/test/gone.cs").await.unwrap();

        until_below_300(&c.store).await;
        assert!(c.store.count() > 0.0);
        assert!(c.store.count() < 300.0);

        c.store.remove_by_file("/test/victim.cs").await.unwrap();
        sleep(200.0).await;

        assert!(c.store.get_file_chunk_ids("/test/victim.cs").is_empty());
        assert_eq!(c.store.count(), 200.0);
    });
}

#[test]
fn an_entry_written_while_the_rebuild_runs_is_the_one_the_id_keeps() {
    with_store(|c| async move {
        let mut entries = c.file_entries("gone", 200);
        entries.extend(c.file_entries("kept", 300));
        c.store.upsert(entries).await.unwrap();
        c.store.remove_by_file("/test/gone.cs").await.unwrap();

        until_below_300(&c.store).await;
        assert!(c.store.count() < 300.0);

        // "kept-299" sits in the slice the rebuild has not re-added yet.
        let fresh = c.entry("kept-299", "/test/kept.cs", "fresh body");
        c.store.upsert(vec![fresh.clone()]).await.unwrap();
        sleep(200.0).await;

        assert_eq!(c.store.count(), 300.0);
        let hits = c.store.search(&fresh.vector, 1.0).unwrap();
        assert_eq!(hits[0].id, "kept-299");
        assert_eq!(content(&hits[0]), "fresh body");
    });
}

fn gone_and_three(c: &Ctx) -> Vec<VectorEntry> {
    let mut entries = c.file_entries("gone", 200);
    for name in ["a", "b", "c"] {
        entries.extend(c.file_entries(name, 100));
    }
    entries
}

#[test]
fn a_shutdown_while_the_rebuild_is_re_adding_the_index_saves_all_of_it_hnsw_shutdown() {
    with_store(|c| async move {
        c.store.upsert(gone_and_three(&c)).await.unwrap();
        c.store.remove_by_file("/test/gone.cs").await.unwrap();

        until_below_300(&c.store).await;
        assert!(c.store.count() > 0.0);
        assert!(c.store.count() < 300.0);

        c.store.shutdown().await.unwrap();

        let reopened = c.reopen().await;
        assert_eq!(reopened.count(), 300.0);
        for name in ["a", "b", "c"] {
            assert_eq!(
                reopened
                    .get_file_chunk_ids(&format!("/test/{name}.cs"))
                    .len(),
                100
            );
        }
        reopened.shutdown().await.unwrap();
    });
}

#[test]
fn a_compaction_that_comes_due_while_a_save_is_writing_waits_for_the_save_hnsw_shutdown() {
    with_store(|c| async move {
        let entries = gone_and_three(&c);
        c.store.upsert(entries.clone()).await.unwrap();
        c.store.remove_by_file("/test/gone.cs").await.unwrap();

        // Long enough for the compaction removeByFile scheduled to come due.
        hold_saves(&c.store, 200.0);
        c.store.shutdown().await.unwrap();

        let reopened = c.reopen().await;
        assert_eq!(reopened.count(), 300.0);
        for name in ["a", "b", "c"] {
            let last = entries
                .iter()
                .find(|e| e.id == format!("{name}-99"))
                .unwrap();
            assert_eq!(
                first_id(&reopened, &last.vector),
                Some(format!("{name}-99"))
            );
        }
        reopened.shutdown().await.unwrap();
    });
}

#[test]
fn a_shutdown_while_an_upsert_is_parked_between_slices_saves_all_of_it() {
    with_store(|c| async move {
        let entries: Vec<VectorEntry> = (0..300)
            .map(|i| {
                let id = format!("big-{i}");
                let mut value = chunk(&id, "/test/big.cs", &format!("big {i}"), "class");
                let Value::Object(object) = &mut value else {
                    unreachable!()
                };
                object.insert("fileContentHash", text("h-new"));
                entry_of(&id, &value, c.random_vector(DIMENSIONS))
            })
            .collect();
        hold_saves(&c.store, 50.0);
        let (store, batch) = (c.store.clone(), entries.clone());
        let upsert = start(async move { store.upsert(batch).await });
        set_immediate().await;
        // The batch has parked with part of the file added.
        assert!(c.store.count() > 0.0);
        assert!(c.store.count() < 300.0);

        c.store.shutdown().await.unwrap();
        upsert.await.unwrap();

        let reopened = c.reopen().await;
        let files = reopened.list_indexed_files();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].file_path, "/test/big.cs");
        assert_eq!(files[0].file_content_hash.as_deref(), Some("h-new"));
        assert_eq!(reopened.get_file_chunk_ids("/test/big.cs").len(), 300);
        assert!(missing(&reopened, entries.iter()).is_empty());
        reopened.shutdown().await.unwrap();
    });
}

#[test]
fn an_upsert_that_arrives_while_a_save_is_writing_waits_for_the_save() {
    with_store(|c| async move {
        let a = c.file_entries("a", 100);
        c.store.upsert(a.clone()).await.unwrap();

        let written = hold_saves(&c.store, 100.0);
        let (store, dir) = (c.store.clone(), c.dir.clone());
        let save = start(async move { store.save_index(&dir).await });
        written.await;
        let b = c.file_entries("b", 100);
        c.store.upsert(b.clone()).await.unwrap();
        save.await.unwrap();

        let reopened = c.reopen().await;
        assert_eq!(reopened.count(), 100.0);
        let held = a.iter().chain(&b).filter(|e| reopened.has(&e.id));
        assert!(missing(&reopened, held).is_empty());
        reopened.shutdown().await.unwrap();
        assert_eq!(c.store.count(), 200.0);
    });
}

/// A write that arrives while a save is writing waits for the save.
fn a_write_waits_for_the_save<F>(write: impl FnOnce(Rc<Ctx>, Vec<VectorEntry>) -> F + 'static)
where
    F: Future<Output = ()> + 'static,
{
    with_store(|c| async move {
        let a = c.file_entries("a", 100);
        let b = c.file_entries("b", 40);
        c.store
            .upsert([a.clone(), b.clone()].concat())
            .await
            .unwrap();

        let written = hold_saves(&c.store, 100.0);
        let (store, dir) = (c.store.clone(), c.dir.clone());
        let save = start(async move { store.save_index(&dir).await });
        written.await;
        write(c.clone(), b.clone()).await;
        save.await.unwrap();

        let reopened = c.reopen().await;
        assert_eq!(reopened.count(), 140.0);
        assert!(missing(&reopened, a.iter().chain(&b)).is_empty());
        reopened.shutdown().await.unwrap();
        assert_eq!(c.store.count(), 100.0);
    });
}

#[test]
fn a_removebyfile_that_arrives_while_a_save_is_writing_waits_for_the_save() {
    a_write_waits_for_the_save(|c, _| async move {
        c.store.remove_by_file("/test/b.cs").await.unwrap();
    });
}

#[test]
fn a_remove_that_arrives_while_a_save_is_writing_waits_for_the_save() {
    a_write_waits_for_the_save(|c, b| async move {
        c.store
            .remove(b.iter().map(|e| e.id.clone()).collect())
            .await
            .unwrap();
    });
}

#[test]
fn a_replaceall_that_arrives_while_a_save_is_writing_waits_for_the_save() {
    a_write_waits_for_the_save(|c, _| async move {
        let entries = c.file_entries("c", 100);
        c.store.replace_all(entries).await.unwrap();
    });
}

#[test]
fn a_shutdown_during_a_scalar_quantized_update_upsert_saves_all_of_it() {
    with_store(|c| async move {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().to_string();
        let settings = settings(DIMENSIONS, 1000, Some("scalar"));
        let quantized = create_hnsw_vector_store(&dir, &settings).await.unwrap();
        quantized.upsert(c.file_entries("u", 200)).await.unwrap();
        let updates: Vec<VectorEntry> = (0..200)
            .map(|i| c.entry(&format!("u-{i}"), "/test/u.cs", "v2"))
            .collect();
        hold_saves(&quantized, 50.0);
        let updated = Rc::new(Cell::new(false));
        let (store, batch, done) = (quantized.clone(), updates.clone(), updated.clone());
        let upsert = start(async move {
            store.upsert(batch).await.unwrap();
            done.set(true);
        });
        yield_now().await;
        // The updates are still under way.
        assert!(!updated.get());

        quantized.shutdown().await.unwrap();
        upsert.await;

        let reopened = create_hnsw_vector_store(&dir, &settings).await.unwrap();
        assert_eq!(reopened.count(), 200.0);
        let stale: Vec<&str> = updates
            .iter()
            .filter(|e| {
                let hits = reopened.search(&e.vector, 1.0).unwrap();
                !hits
                    .first()
                    .is_some_and(|h| h.id == e.id && content(h) == "v2")
            })
            .map(|e| e.id.as_str())
            .collect();
        assert_eq!(stale, Vec::<&str>::new());
        reopened.shutdown().await.unwrap();
    });
}

/// A shutdown and an upsert that both wait out a rebuild do not overlap.
fn both_waiting_out_a_rebuild(shutdown_first: bool, saved: f64) {
    with_store(move |c| async move {
        let entries = gone_and_three(&c);
        let kept = entries[200..].to_vec();
        c.store.upsert(entries).await.unwrap();
        c.store.remove_by_file("/test/gone.cs").await.unwrap();
        until_below_300(&c.store).await;
        assert!(c.store.count() < 300.0);

        let late = c.file_entries("late", 300);
        let (closing, writing, batch) = (c.store.clone(), c.store.clone(), late.clone());
        let shutdown = move || start(async move { closing.shutdown().await });
        let upsert = move || start(async move { writing.upsert(batch).await });
        let both = if shutdown_first {
            let first = shutdown();
            [first, upsert()]
        } else {
            let first = upsert();
            [first, shutdown()]
        };
        for done in both {
            done.await.unwrap();
        }

        let reopened = c.reopen().await;
        assert_eq!(reopened.count(), saved);
        let held = kept.iter().chain(&late).filter(|e| reopened.has(&e.id));
        assert!(missing(&reopened, held).is_empty());
        reopened.shutdown().await.unwrap();
    });
}

#[test]
fn a_shutdown_and_an_upsert_both_waiting_out_a_rebuild_do_not_overlap_the_shutdown_first() {
    both_waiting_out_a_rebuild(true, 300.0);
}

#[test]
fn a_shutdown_and_an_upsert_both_waiting_out_a_rebuild_do_not_overlap_the_upsert_first() {
    both_waiting_out_a_rebuild(false, 600.0);
}

#[test]
fn keeps_one_point_per_id_when_a_batch_repeats_an_id() {
    with_store(|c| async move {
        let first = c.random_vector(DIMENSIONS);
        let second = c.random_vector(DIMENSIONS);
        let ctor = |content, kind, vector: &[f64]| {
            entry_of(
                "ctor",
                &chunk("ctor", "/test/Big.cs", content, kind),
                vector.to_vec(),
            )
        };
        c.store
            .upsert(vec![
                ctor("as method", "method", &first),
                ctor("as constructor", "constructor", &second),
            ])
            .await
            .unwrap();

        assert_eq!(c.store.count(), 1.0);
        let found: Vec<String> = c
            .store
            .search(&first, 5.0)
            .unwrap()
            .iter()
            .map(content)
            .collect();
        assert_eq!(found, ["as constructor"]);

        c.store.remove_by_file("/test/Big.cs").await.unwrap();
        assert_eq!(c.store.count(), 0.0);
    });
}

fn pair(a: Value, b: Value) -> Value {
    Value::Array(vec![a, b])
}

#[test]
fn removebyfile_drops_the_orphans_an_index_saved_by_an_older_build_still_holds() {
    with_store(|c| async move {
        c.store
            .upsert(vec![
                c.entry("ctor", "/test/Big.cs", "v1 body"),
                c.entry("other", "/test/Big.cs", "v2 body"),
            ])
            .await
            .unwrap();
        c.store.save_index(&c.dir).await.unwrap();
        let metadata_path = format!("{}/metadata.json", c.dir);
        let mut metadata = read_json(&metadata_path);
        let Value::Object(object) = &mut metadata else {
            unreachable!()
        };
        object.insert(
            "indexToId",
            Value::Array(vec![pair(n(0), text("ctor")), pair(n(1), text("ctor"))]),
        );
        object.insert("idToIndex", Value::Array(vec![pair(text("ctor"), n(1))]));
        write_json(&metadata_path, &metadata);

        let reloaded = c.reopen().await;
        assert_eq!(reloaded.count(), 2.0);
        reloaded.remove_by_file("/test/Big.cs").await.unwrap();
        assert_eq!(reloaded.count(), 0.0);
        let query = c.random_vector(DIMENSIONS);
        assert!(reloaded.search(&query, 5.0).unwrap().is_empty());
    });
}

/// The `beforeEach` of `search operations`: ten one-hot vectors.
async fn ten_one_hot(c: &Ctx) {
    c.store.upsert(one_hot_entries("vec", 10)).await.unwrap();
}

#[test]
fn should_search_for_nearest_neighbors() {
    with_store(|c| async move {
        ten_one_hot(&c).await;
        let results = c.store.search(&one_hot(0), 3.0).unwrap();
        assert!(!results.is_empty());
        assert!(results[0].score > 0.0);
    });
}

#[test]
fn should_return_topk_results() {
    with_store(|c| async move {
        ten_one_hot(&c).await;
        let query = c.random_vector(DIMENSIONS);
        assert!(c.store.search(&query, 5.0).unwrap().len() <= 5);
    });
}

#[test]
fn should_return_empty_results_when_store_is_empty() {
    with_store(|c| async move {
        ten_one_hot(&c).await;
        let empty = create_hnsw_vector_store(
            &format!("{}/empty", c.dir),
            &settings(DIMENSIONS, 100, None),
        )
        .await
        .unwrap();
        let query = c.random_vector(DIMENSIONS);
        assert!(empty.search(&query, 5.0).unwrap().is_empty());
        empty.shutdown().await.unwrap();
    });
}

#[test]
fn should_handle_batch_insert_efficiently() {
    with_store(|c| async move {
        let entries = (0..100)
            .map(|i| c.own_file(&format!("batch-{i}"), &format!("Content {i}")))
            .collect();
        let started = Instant::now();
        c.store.upsert_batch(entries).await.unwrap();
        assert_eq!(c.store.count(), 100.0);
        assert!(started.elapsed().as_millis() < 10_000);
    });
}

fn exists(path: &str) -> bool {
    std::path::Path::new(path).exists()
}

#[test]
fn should_save_and_load_index() {
    with_store(|c| async move {
        let entries = vec![c.own_file("test-1", "A"), c.own_file("test-2", "B")];
        c.store.upsert(entries).await.unwrap();
        let saved = format!("{}/saved-index", c.dir);
        c.store.save_index(&saved).await.unwrap();
        assert!(exists(&format!("{saved}/hnsw.index")));
        assert!(exists(&format!("{saved}/metadata.json")));

        let other = HnswVectorStore::new(&saved, &settings(DIMENSIONS, 100, None));
        other.initialize().await.unwrap();
        assert_eq!(other.count(), 2.0);
        assert!(other.has("test-1"));
        assert!(other.has("test-2"));
        other.shutdown().await.unwrap();
    });
}

#[test]
fn resizes_loaded_indexes_before_accepting_new_inserts() {
    with_store(|c| async move {
        let dir = format!("{}/limited-index", c.dir);
        let limited = create_hnsw_vector_store(&dir, &settings(DIMENSIONS, 1, Some("none")))
            .await
            .unwrap();
        limited
            .upsert(vec![c.own_file("seed", "seed content")])
            .await
            .unwrap();
        limited.shutdown().await.unwrap();

        let metadata_path = format!("{dir}/metadata.json");
        let mut metadata = read_json(&metadata_path);
        let Value::Object(object) = &mut metadata else {
            unreachable!()
        };
        let mut stored = object.get("config").unwrap().as_object().unwrap().clone();
        stored.insert("maxElements", n(8));
        object.insert("config", Value::Object(stored));
        write_json(&metadata_path, &metadata);

        let reloaded = HnswVectorStore::new(&dir, &settings(DIMENSIONS, 8, Some("none")));
        reloaded.initialize().await.unwrap();
        reloaded
            .upsert(vec![c.own_file("next", "next content")])
            .await
            .unwrap();
        assert_eq!(reloaded.count(), 2.0);
        reloaded.shutdown().await.unwrap();
    });
}

#[test]
fn should_return_hnsw_statistics() {
    with_store(|c| async move {
        let stats = c.store.get_hnsw_stats().unwrap();
        assert_eq!(stats.element_count, 0.0);
        assert_eq!(stats.max_elements, 1000.0);
        assert_eq!(stats.config.get("dimensions"), Some(&n(DIMENSIONS)));
        assert_eq!(stats.total_searches, 0.0);
    });
}

#[test]
fn should_track_search_times() {
    with_store(|c| async move {
        c.store
            .upsert(vec![c.own_file("test-1", "A")])
            .await
            .unwrap();
        let query = c.random_vector(DIMENSIONS);
        for _ in 0..5 {
            c.store.search(&query, 1.0).unwrap();
        }
        let stats = c.store.get_hnsw_stats().unwrap();
        assert_eq!(stats.total_searches, 5.0);
        assert!(stats.avg_search_time_ms >= 0.0);
    });
}

#[test]
fn should_report_memory_usage() {
    with_store(|c| async move {
        assert!(c.store.get_memory_usage().unwrap() >= 0.0);
    });
}

#[test]
fn a_query_of_another_size_returns_no_hits_and_is_logged_once_not_as_a_failed_search_per_call() {
    with_store(|c| async move {
        let entries = vec![c.own_file("a", "content a"), c.own_file("b", "content b")];
        c.store.upsert(entries).await.unwrap();
        for _ in 0..3 {
            let query = c.random_vector(DIMENSIONS / 2);
            assert!(c.store.search(&query, 2.0).unwrap().is_empty());
        }
        // The lines of this store: the ring buffer is the process's.
        let lines: Vec<String> = sb_log::get_log_ring_buffer()
            .iter()
            .filter(|e| {
                let path = e.meta.as_ref().and_then(|m| m.get("path"));
                path == Some(&text(&c.dir))
            })
            .map(|e| e.message.to_string_lossy())
            .collect();
        let said = |part: &str| lines.iter().filter(|l| l.contains(part)).count();
        assert_eq!(said("Search failed"), 0);
        assert_eq!(said("Query vector size does not match"), 1);
        let query = c.random_vector(DIMENSIONS);
        assert!(!c.store.search(&query, 2.0).unwrap().is_empty());
    });
}

#[test]
fn resetdimensions_empties_the_index_at_the_new_size_which_then_stores_searches_and_persists() {
    with_store(|c| async move {
        let half = DIMENSIONS / 2;
        let sized = |id: &str, size| {
            let chunk = chunk(
                id,
                &format!("/test/{id}.cs"),
                &format!("content {id}"),
                "class",
            );
            entry_of(id, &chunk, c.random_vector(size))
        };
        c.store
            .upsert(vec![sized("a", DIMENSIONS), sized("b", DIMENSIONS)])
            .await
            .unwrap();
        c.store.reset_dimensions(half as f64).unwrap();

        assert_eq!(c.store.count(), 0.0);
        assert_eq!(c.store.dimensions(), half as f64);
        c.store
            .upsert(vec![sized("c", half), sized("d", half)])
            .await
            .unwrap();
        let query = c.random_vector(half);
        let mut ids: Vec<String> = c
            .store
            .search(&query, 2.0)
            .unwrap()
            .into_iter()
            .map(|h| h.id)
            .collect();
        ids.sort();
        assert_eq!(ids, ["c", "d"]);

        c.store.save_index(&c.dir).await.unwrap();
        let rest = [
            ("maxElements", n(1000)),
            ("M", n(8)),
            ("efConstruction", n(50)),
            ("efSearch", n(32)),
        ];
        let reopened = create_hnsw_vector_store(&c.dir, &config(half, &rest))
            .await
            .unwrap();
        assert_eq!(reopened.count(), 2.0);
        assert!(reopened.has("c"));
        reopened.shutdown().await.unwrap();
    });
}

#[test]
fn resetdimensions_refuses_a_size_that_is_not_a_positive_integer() {
    with_store(|c| async move {
        for size in [0.0, 1.5] {
            let error = c.store.reset_dimensions(size).unwrap_err().to_string();
            assert!(error.contains("Invalid vector dimensions"), "{error}");
        }
        assert_eq!(c.store.dimensions(), DIMENSIONS as f64);
    });
}

#[test]
fn should_track_chunks_per_file() {
    with_store(|c| async move {
        c.store
            .upsert(vec![
                c.entry("file1-a", "/test/file1.cs", "A"),
                c.entry("file1-b", "/test/file1.cs", "B"),
                c.entry("file2-a", "/test/file2.cs", "C"),
            ])
            .await
            .unwrap();
        let ids = c.store.get_file_chunk_ids("/test/file1.cs");
        assert!(ids.contains(&"file1-a".to_owned()));
        assert!(ids.contains(&"file1-b".to_owned()));
        assert!(!ids.contains(&"file2-a".to_owned()));
    });
}

/// `chunks.json` and `vectors.bin` as the older store left them.
fn write_legacy(dir: &str, chunks: Vec<Value>, vectors: &[f64]) {
    std::fs::create_dir_all(dir).unwrap();
    write_json(format!("{dir}/chunks.json"), &Value::Array(chunks));
    let bytes: Vec<u8> = vectors
        .iter()
        .flat_map(|&v| (v as f32).to_le_bytes())
        .collect();
    std::fs::write(format!("{dir}/vectors.bin"), bytes).unwrap();
}

#[test]
fn should_migrate_from_legacy_format() {
    with_store(|c| async move {
        let dir = format!("{}/legacy", c.dir);
        let chunks = vec![
            chunk(
                "legacy-1",
                "/test/legacy.cs",
                "public class Legacy {}",
                "class",
            ),
            chunk(
                "legacy-2",
                "/test/legacy.cs",
                "public void Method() {}",
                "method",
            ),
        ];
        let vectors: Vec<f64> = (0..DIMENSIONS * 2)
            .map(|_| c.random.borrow_mut().next() + 0.5)
            .collect();
        write_legacy(&dir, chunks, &vectors);

        let migrating = HnswVectorStore::new(&dir, &settings(DIMENSIONS, 100, None));
        migrating.initialize().await.unwrap();

        assert_eq!(migrating.count(), 2.0);
        assert!(migrating.has("legacy-1"));
        assert!(migrating.has("legacy-2"));
        assert!(!exists(&format!("{dir}/vectors.bin")));
        assert!(!exists(&format!("{dir}/chunks.json")));
        assert!(exists(&format!("{dir}/legacy-backup")));
        migrating.shutdown().await.unwrap();
    });
}

#[test]
fn migrates_a_legacy_id_that_appears_twice_as_one_point_memory_rag_1() {
    with_store(|c| async move {
        let dir = format!("{}/legacy-dup", c.dir);
        let chunks = vec![
            chunk("dup", "/test/Big.cs", "as method", "method"),
            chunk("dup", "/test/Big.cs", "as constructor", "constructor"),
        ];
        let vectors = [c.random_vector(DIMENSIONS), c.random_vector(DIMENSIONS)].concat();
        write_legacy(&dir, chunks, &vectors);

        let migrating = HnswVectorStore::new(&dir, &settings(DIMENSIONS, 100, None));
        migrating.initialize().await.unwrap();

        assert_eq!(migrating.count(), 1.0);
        assert_eq!(migrating.get_file_chunk_ids("/test/Big.cs"), ["dup"]);
        migrating.shutdown().await.unwrap();
    });
}
