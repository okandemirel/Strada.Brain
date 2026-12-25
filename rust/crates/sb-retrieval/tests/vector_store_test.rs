//! `src/rag/vector-store.test.ts`. The store's graph is left out: every search is the exact
//! scan, so what the original counts of graph insertions has no counterpart, and what it asks
//! of the answers is asked of the scan.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::Path;
use std::rc::Rc;

use sb_contracts::rag::types::VectorEntry;
use sb_js::json::Value;
use sb_replay::TempDir;
use sb_retrieval::rag::vector_store::FileVectorStore;
use support::{Random, chunk, entry, entry_of, run, text};

const DIMS: usize = 8;

/// `tmpDir` of a test and the random vectors of its entries.
struct Ctx {
    dir: String,
    random: RefCell<Random>,
}

impl Ctx {
    fn random_vector(&self) -> Vec<f64> {
        let mut random = self.random.borrow_mut();
        (0..DIMS).map(|_| random.next() * 2.0).collect()
    }

    fn entry(&self, id: &str, file: &str) -> VectorEntry {
        entry(id, file, &format!("// chunk {id}"), self.random_vector())
    }

    fn foo(&self, id: &str) -> VectorEntry {
        self.entry(id, "/src/Foo.cs")
    }

    fn path(&self, name: &str) -> String {
        format!("{}/{name}", self.dir)
    }
}

fn with_dir<F: Future<Output = ()> + 'static>(body: impl FnOnce(Rc<Ctx>) -> F + 'static) {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().to_string();
    run(async move {
        body(Rc::new(Ctx {
            dir,
            random: RefCell::new(Random::new(11)),
        }))
        .await;
    });
}

fn open(dir: &str, dimensions: usize) -> FileVectorStore {
    let store = FileVectorStore::new(dir, dimensions as f64);
    store.initialize().unwrap();
    store
}

fn vec_entry(id: &str, file: &str, vector: &[f64]) -> VectorEntry {
    entry(id, file, &format!("// chunk {id}"), vector.to_vec())
}

fn axis(i: usize) -> Vec<f64> {
    let mut v = vec![0.0; DIMS];
    v[i] = 1.0;
    v
}

fn close(actual: f64, expected: f64) {
    // `toBeCloseTo(expected, 5)`.
    assert!(
        (actual - expected).abs() < 5e-6,
        "{actual} is not {expected}"
    );
}

fn owned(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|&s| s.to_owned()).collect()
}

#[test]
fn creates_the_store_directory_if_it_does_not_exist() {
    with_dir(|c| async move {
        let path = c.path("new-store");
        open(&path, DIMS);
        assert!(Path::new(&path).exists());
    });
}

#[test]
fn starts_with_an_empty_store_when_the_directory_is_freshly_created() {
    with_dir(|c| async move {
        assert_eq!(open(&c.path("empty"), DIMS).count(), 0.0);
    });
}

#[test]
fn adds_entries_and_increases_count() {
    with_dir(|c| async move {
        let store = open(&c.dir, DIMS);
        store
            .upsert(vec![c.foo("a"), c.foo("b"), c.foo("c")])
            .await
            .unwrap();
        assert_eq!(store.count(), 3.0);
        store.shutdown().unwrap();
    });
}

#[test]
fn does_nothing_for_an_empty_upsert_array() {
    with_dir(|c| async move {
        let store = open(&c.dir, DIMS);
        store.upsert(Vec::new()).await.unwrap();
        assert_eq!(store.count(), 0.0);
        store.shutdown().unwrap();
    });
}

#[test]
fn returns_the_correct_top_k_results_sorted_by_cosine_similarity_descending() {
    with_dir(|c| async move {
        let store = open(&c.dir, DIMS);
        store
            .upsert(vec![
                vec_entry("a", "/src/A.cs", &axis(0)),
                vec_entry("b", "/src/B.cs", &axis(1)),
                vec_entry("c", "/src/C.cs", &axis(2)),
            ])
            .await
            .unwrap();
        let results = store.search(&axis(0), 2.0).unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].chunk.base.id, "a");
        assert!(results[0].score > results[1].score);
        store.shutdown().unwrap();
    });
}

#[test]
fn returns_score_1_0_when_querying_with_the_identical_stored_vector() {
    with_dir(|c| async move {
        let store = open(&c.dir, DIMS);
        let vector = c.random_vector();
        store
            .upsert(vec![vec_entry("x", "/src/X.cs", &vector)])
            .await
            .unwrap();
        let results = store.search(&vector, 1.0).unwrap();
        assert_eq!(results.len(), 1);
        close(results[0].score, 1.0);
        store.shutdown().unwrap();
    });
}

#[test]
fn returns_score_0_0_for_orthogonal_vectors() {
    with_dir(|c| async move {
        let store = open(&c.dir, DIMS);
        store
            .upsert(vec![vec_entry("p", "/src/P.cs", &axis(0))])
            .await
            .unwrap();
        let results = store.search(&axis(1), 1.0).unwrap();
        assert_eq!(results.len(), 1);
        close(results[0].score, 0.0);
        store.shutdown().unwrap();
    });
}

#[test]
fn returns_an_empty_array_when_the_store_is_empty() {
    with_dir(|c| async move {
        let store = open(&c.dir, DIMS);
        assert!(store.search(&c.random_vector(), 5.0).unwrap().is_empty());
        store.shutdown().unwrap();
    });
}

#[test]
fn clamps_results_to_the_available_count_when_topk_exceeds_count() {
    with_dir(|c| async move {
        let store = open(&c.dir, DIMS);
        store.upsert(vec![c.foo("only")]).await.unwrap();
        assert_eq!(store.search(&c.random_vector(), 10.0).unwrap().len(), 1);
        store.shutdown().unwrap();
    });
}

#[test]
fn updates_the_chunk_and_vector_without_adding_a_duplicate_entry() {
    with_dir(|c| async move {
        let store = open(&c.dir, DIMS);
        store
            .upsert(vec![vec_entry("u", "/src/U.cs", &axis(0))])
            .await
            .unwrap();
        assert_eq!(store.count(), 1.0);
        let updated = entry("u", "/src/U.cs", "// updated", axis(7));
        store.upsert(vec![updated]).await.unwrap();
        assert_eq!(store.count(), 1.0);
        let results = store.search(&axis(7), 1.0).unwrap();
        assert_eq!(support::content(&results[0]), "// updated");
        close(results[0].score, 1.0);
        store.shutdown().unwrap();
    });
}

#[test]
fn deletes_entries_by_id() {
    with_dir(|c| async move {
        let store = open(&c.dir, DIMS);
        store
            .upsert(vec![c.foo("r1"), c.foo("r2"), c.foo("r3")])
            .await
            .unwrap();
        assert_eq!(store.count(), 3.0);
        store.remove(owned(&["r1", "r3"])).unwrap();
        assert_eq!(store.count(), 1.0);
        assert!(!store.has("r1"));
        assert!(store.has("r2"));
        assert!(!store.has("r3"));
        store.shutdown().unwrap();
    });
}

#[test]
fn does_nothing_when_passed_an_empty_array() {
    with_dir(|c| async move {
        let store = open(&c.dir, DIMS);
        store.upsert(vec![c.foo("keep")]).await.unwrap();
        store.remove(Vec::new()).unwrap();
        assert_eq!(store.count(), 1.0);
        store.shutdown().unwrap();
    });
}

#[test]
fn removes_all_chunks_belonging_to_the_given_file() {
    with_dir(|c| async move {
        let store = open(&c.dir, DIMS);
        store
            .upsert(vec![
                c.entry("f1-a", "/src/File1.cs"),
                c.entry("f1-b", "/src/File1.cs"),
                c.entry("f2-a", "/src/File2.cs"),
            ])
            .await
            .unwrap();
        assert_eq!(store.count(), 3.0);
        store.remove_by_file("/src/File1.cs").await.unwrap();
        assert_eq!(store.count(), 1.0);
        assert!(!store.has("f1-a"));
        assert!(!store.has("f1-b"));
        assert!(store.has("f2-a"));
        store.shutdown().unwrap();
    });
}

#[test]
fn does_nothing_for_an_unknown_file_path() {
    with_dir(|c| async move {
        let store = open(&c.dir, DIMS);
        store.upsert(vec![c.foo("x")]).await.unwrap();
        store.remove_by_file("/no/such/file.cs").await.unwrap();
        assert_eq!(store.count(), 1.0);
        store.shutdown().unwrap();
    });
}

#[test]
fn persists_data_across_shutdown_and_re_initialization() {
    with_dir(|c| async move {
        let path = c.path("persist");
        let first = open(&path, DIMS);
        let vector = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8];
        first
            .upsert(vec![vec_entry("p1", "/src/P.cs", &vector)])
            .await
            .unwrap();
        first.shutdown().unwrap();

        let second = open(&path, DIMS);
        assert_eq!(second.count(), 1.0);
        assert!(second.has("p1"));
        let results = second.search(&vector, 1.0).unwrap();
        assert_eq!(results[0].chunk.base.id, "p1");
        close(results[0].score, 1.0);
        second.shutdown().unwrap();
    });
}

fn names(dir: &str) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn refuses_a_chunks_json_and_vectors_bin_from_different_saves_instead_of_mispairing_them_mem_13() {
    with_dir(|c| async move {
        let path = c.path("torn");
        let first = open(&path, DIMS);
        first
            .upsert(vec![c.entry("a", "/src/A.cs"), c.entry("b", "/src/B.cs")])
            .await
            .unwrap();
        first.shutdown().unwrap();
        let older = std::fs::read(format!("{path}/chunks.json")).unwrap();

        // Re-index A: its chunk leaves and comes back at the end.
        let second = open(&path, DIMS);
        second.remove_by_file("/src/A.cs").await.unwrap();
        second
            .upsert(vec![c.entry("a2", "/src/A.cs")])
            .await
            .unwrap();
        second.shutdown().unwrap();

        // A crash between the two file writes: new vectors, old chunk list.
        std::fs::write(format!("{path}/chunks.json"), older).unwrap();

        let third = open(&path, DIMS);
        assert_eq!(third.count(), 0.0);
        let found = names(&path);
        assert!(found.iter().any(|n| n.starts_with("chunks.json.corrupt-")));
        assert!(found.iter().any(|n| n.starts_with("vectors.bin.corrupt-")));
        third.shutdown().unwrap();
    });
}

#[test]
fn refuses_a_vectors_bin_whose_size_does_not_match_the_chunk_count_and_keeps_the_files() {
    with_dir(|c| async move {
        let path = c.path("short");
        let first = open(&path, DIMS);
        first.upsert(vec![c.foo("a"), c.foo("b")]).await.unwrap();
        first.shutdown().unwrap();
        let vectors = std::fs::read(format!("{path}/vectors.bin")).unwrap();
        std::fs::write(format!("{path}/vectors.bin"), &vectors[..DIMS * 4]).unwrap();

        let second = open(&path, DIMS);
        assert_eq!(second.count(), 0.0);
        let aside = names(&path)
            .into_iter()
            .find(|n| n.starts_with("vectors.bin.corrupt-"))
            .unwrap();
        assert_eq!(
            std::fs::read(format!("{path}/{aside}")).unwrap().len(),
            DIMS * 4
        );
        second.shutdown().unwrap();
    });
}

#[test]
fn reports_each_indexed_file_with_the_file_hash_its_chunks_carry_across_a_restart_d46() {
    with_dir(|c| async move {
        let path = c.path("indexed-files");
        let stamped = |id: &str| {
            let mut value = chunk(id, "/src/A.cs", &format!("// chunk {id}"), "class");
            let Value::Object(object) = &mut value else {
                unreachable!()
            };
            object.insert("fileContentHash", text("aaaa111122223333"));
            entry_of(id, &value, c.random_vector())
        };
        let first = open(&path, DIMS);
        first
            .upsert(vec![
                stamped("a1"),
                stamped("a2"),
                c.entry("b1", "/src/B.cs"),
            ])
            .await
            .unwrap();
        first.shutdown().unwrap();

        let second = open(&path, DIMS);
        let mut indexed: Vec<(String, Option<String>)> = second
            .list_indexed_files()
            .into_iter()
            .map(|f| (f.file_path, f.file_content_hash))
            .collect();
        indexed.sort();
        assert_eq!(
            indexed,
            [
                ("/src/A.cs".to_owned(), Some("aaaa111122223333".to_owned())),
                ("/src/B.cs".to_owned(), None),
            ]
        );
        second.shutdown().unwrap();
    });
}

#[test]
fn has_returns_true_for_inserted_ids_and_false_for_unknown_ones() {
    with_dir(|c| async move {
        let store = open(&c.dir, DIMS);
        store.upsert(vec![c.foo("known")]).await.unwrap();
        assert!(store.has("known"));
        assert!(!store.has("unknown"));
        store.shutdown().unwrap();
    });
}

#[test]
fn getfilechunkids_returns_all_ids_for_a_given_file() {
    with_dir(|c| async move {
        let store = open(&c.dir, DIMS);
        store
            .upsert(vec![
                c.entry("id-1", "/src/Target.cs"),
                c.entry("id-2", "/src/Target.cs"),
                c.entry("id-3", "/src/Other.cs"),
            ])
            .await
            .unwrap();
        let ids = store.get_file_chunk_ids("/src/Target.cs");
        assert_eq!(ids.len(), 2);
        assert!(ids.contains(&"id-1".to_owned()));
        assert!(ids.contains(&"id-2".to_owned()));
        assert_eq!(store.get_file_chunk_ids("/src/Other.cs"), ["id-3"]);
        assert!(store.get_file_chunk_ids("/src/NoSuch.cs").is_empty());
        store.shutdown().unwrap();
    });
}

#[test]
fn does_not_crash_when_searching_after_the_entry_point_neighbors_are_removed() {
    with_dir(|c| async move {
        let store = open(&c.dir, DIMS);
        let entries = (0..200)
            .map(|i| c.entry(&format!("v{i}"), "/src/Big.cs"))
            .collect();
        store.upsert(entries).await.unwrap();
        store.search(&c.random_vector(), 10.0).unwrap();
        store
            .remove((0..50).map(|i| format!("v{i}")).collect())
            .unwrap();
        assert_eq!(store.count(), 150.0);
        for _ in 0..5 {
            for found in store.search(&c.random_vector(), 10.0).unwrap() {
                assert!(store.has(&found.id));
            }
        }
        store.shutdown().unwrap();
    });
}

const K: usize = 8;
const QUERIES: usize = 40;

/// The original's generator, in (-1, 1).
fn seeded(mut seed: f64) -> impl FnMut() -> f64 {
    move || {
        seed = (seed * 1_103_515_245.0 + 12_345.0) % 2_147_483_648.0;
        (seed / 2_147_483_648.0) * 2.0 - 1.0
    }
}

fn cosine(a: &[f64], b: &[f64]) -> f64 {
    let (mut dot, mut na, mut nb) = (0.0, 0.0, 0.0);
    for (a, b) in a.iter().zip(b) {
        dot += a * b;
        na += a * a;
        nb += b * b;
    }
    dot / (na * nb).sqrt()
}

fn recall(
    store: &FileVectorStore,
    live: &[VectorEntry],
    mut next_query: impl FnMut() -> Vec<f64>,
) -> f64 {
    let mut found = 0;
    for _ in 0..QUERIES {
        let query = next_query();
        let mut exact: Vec<(&str, f64)> = live
            .iter()
            .map(|e| (e.id.as_str(), cosine(&query, &e.vector)))
            .collect();
        exact.sort_by(|a, b| b.1.total_cmp(&a.1));
        exact.truncate(K);
        let hits = store.search(&query, K as f64).unwrap();
        let ids: HashSet<&str> = hits.iter().map(|h| h.id.as_str()).collect();
        found += exact.iter().filter(|(id, _)| ids.contains(id)).count();
    }
    found as f64 / (QUERIES * K) as f64
}

fn finds_the_exact_top_8(count: usize, dims: usize) {
    with_dir(move |c| async move {
        let store = open(&c.dir, dims);
        let mut next = seeded(11.0);
        let entries: Vec<VectorEntry> = (0..count)
            .map(|i| {
                let vector: Vec<f64> = (0..dims).map(|_| next()).collect();
                vec_entry(&format!("v{i}"), &format!("/src/F{}.cs", i % 50), &vector)
            })
            .collect();
        store.upsert(entries.clone()).await.unwrap();
        let found = recall(&store, &entries, || (0..dims).map(|_| next()).collect());
        assert!(found >= 0.9, "{found}");
        store.shutdown().unwrap();
    });
}

#[test]
fn finds_the_exact_top_8_among_400_chunks_at_8_dims() {
    finds_the_exact_top_8(400, 8);
}

#[test]
fn finds_the_exact_top_8_among_2000_chunks_at_8_dims() {
    finds_the_exact_top_8(2000, 8);
}

#[test]
fn finds_the_exact_top_8_among_2000_chunks_at_64_dims() {
    finds_the_exact_top_8(2000, 64);
}

/// Cluster centres and vectors near them, from the original's generator.
struct Clusters {
    next: Box<dyn FnMut() -> f64>,
    centers: Vec<Vec<f64>>,
}

impl Clusters {
    fn new(seed: f64, count: usize) -> Self {
        let mut next = Box::new(seeded(seed));
        let centers = (0..count)
            .map(|_| (0..DIMS).map(|_| next()).collect())
            .collect();
        Clusters { next, centers }
    }

    fn near(&mut self, file: usize, spread: f64) -> Vec<f64> {
        let next = &mut self.next;
        self.centers[file]
            .iter()
            .map(|c| c + spread * next())
            .collect()
    }

    /// The chunks of one file as one round of indexing makes them.
    fn file_chunks(&mut self, file: usize, round: usize) -> Vec<VectorEntry> {
        (0..100)
            .map(|i| {
                let vector = self.near(file, 0.15);
                vec_entry(
                    &format!("r{round}-f{file}-{i}"),
                    &format!("/src/F{file}.cs"),
                    &vector,
                )
            })
            .collect()
    }
}

#[test]
fn finds_the_exact_top_8_among_4000_chunks_of_40_files_indexed_file_by_file() {
    with_dir(|c| async move {
        let store = open(&c.dir, DIMS);
        let mut clusters = Clusters::new(5.0, 40);
        let entries: Vec<VectorEntry> = (0..4000)
            .map(|i| {
                let file = i / 100;
                let vector = clusters.near(file, 0.15);
                vec_entry(&format!("v{i}"), &format!("/src/F{file}.cs"), &vector)
            })
            .collect();
        store.upsert(entries.clone()).await.unwrap();
        let mut q = 0;
        let found = recall(&store, &entries, || {
            q += 1;
            clusters.near((q - 1) % 40, 0.2)
        });
        assert!(found >= 0.95, "{found}");
        store.shutdown().unwrap();
    });
}

fn file_of(e: &VectorEntry) -> usize {
    let path = &e.chunk.base.file_path;
    path.trim_start_matches("/src/F")
        .trim_end_matches(".cs")
        .parse()
        .unwrap()
}

#[test]
fn keeps_its_recall_as_files_are_removed_and_chunks_re_vectored() {
    with_dir(|c| async move {
        let store = open(&c.dir, DIMS);
        let mut clusters = Clusters::new(23.0, 40);
        let entries: Vec<VectorEntry> = (0..3000)
            .map(|i| {
                let file = i / 75;
                let vector = clusters.near(file, 0.15);
                vec_entry(&format!("v{i}"), &format!("/src/F{file}.cs"), &vector)
            })
            .collect();
        store.upsert(entries.clone()).await.unwrap();
        let mut q = 0;
        let mut near_a_file = move |clusters: &mut Clusters| {
            q += 1;
            clusters.near((q - 1) % 40, 0.2)
        };
        store.search(&near_a_file(&mut clusters), K as f64).unwrap();

        for f in 0..16 {
            store
                .remove_by_file(&format!("/src/F{f}.cs"))
                .await
                .unwrap();
        }
        let moved: Vec<VectorEntry> = entries[1200..]
            .iter()
            .step_by(20)
            .enumerate()
            .map(|(j, e)| {
                let vector = clusters.near((j * 7) % 40, 0.15);
                vec_entry(&e.id, &e.chunk.base.file_path, &vector)
            })
            .collect();
        store.upsert(moved.clone()).await.unwrap();

        let mut live: Vec<VectorEntry> = entries[1200..].to_vec();
        for e in &moved {
            let at = live.iter().position(|l| l.id == e.id).unwrap();
            live[at] = e.clone();
        }
        assert_eq!(store.count(), live.len() as f64);
        let found = recall(&store, &live, || near_a_file(&mut clusters));
        assert!(found >= 0.95, "{found}");
        let moved_found = moved
            .iter()
            .take(40)
            .filter(|e| {
                let hits = store.search(&e.vector, K as f64).unwrap();
                hits.iter().any(|h| h.id == e.id)
            })
            .count();
        assert!(moved_found >= 36, "{moved_found}");

        for f in 16..30 {
            store
                .remove_by_file(&format!("/src/F{f}.cs"))
                .await
                .unwrap();
        }
        let rest: Vec<VectorEntry> = live.into_iter().filter(|e| file_of(e) >= 30).collect();
        assert_eq!(store.count(), rest.len() as f64);
        let found = recall(&store, &rest, || near_a_file(&mut clusters));
        assert!(found >= 0.95, "{found}");
        store.shutdown().unwrap();
    });
}

#[test]
fn never_rebuilds_the_graph_inside_a_write_and_still_answers_after_the_writes() {
    with_dir(|c| async move {
        let store = open(&c.dir, DIMS);
        let mut clusters = Clusters::new(17.0, 20);
        let mut live: Vec<Vec<VectorEntry>> = (0..20).map(|f| clusters.file_chunks(f, 0)).collect();
        store.upsert(live.concat()).await.unwrap();

        for round in 1..=2 {
            for (f, held) in live.iter_mut().enumerate() {
                let chunks = clusters.file_chunks(f, round);
                store
                    .remove_by_file(&format!("/src/F{f}.cs"))
                    .await
                    .unwrap();
                store.upsert(chunks.clone()).await.unwrap();
                *held = chunks;
            }
            store.search(&clusters.near(0, 0.2), K as f64).unwrap();
        }

        // A wholesale removal.
        let doomed = live[..18].concat().iter().map(|e| e.id.clone()).collect();
        store.remove(doomed).unwrap();

        let rest = live[18..].concat();
        assert_eq!(store.count(), rest.len() as f64);
        let mut r = 0;
        let found = recall(&store, &rest, || {
            r += 1;
            clusters.near(18 + ((r - 1) % 2), 0.2)
        });
        assert!(found >= 0.95, "{found}");
        store.shutdown().unwrap();
    });
}

#[test]
fn keeps_the_graph_until_removed_nodes_outnumber_live_ones_then_builds_it_once_from_the_live_chunks()
 {
    with_dir(|c| async move {
        let store = open(&c.dir, DIMS);
        let mut clusters = Clusters::new(29.0, 10);
        let mut live: Vec<Vec<VectorEntry>> = (0..10).map(|f| clusters.file_chunks(f, 0)).collect();
        store.upsert(live.concat()).await.unwrap();

        for (f, held) in live.iter_mut().enumerate().take(9) {
            store
                .remove_by_file(&format!("/src/F{f}.cs"))
                .await
                .unwrap();
            let chunks = clusters.file_chunks(f, 1);
            store.upsert(chunks.clone()).await.unwrap();
            *held = chunks;
        }
        store.remove_by_file("/src/F9.cs").await.unwrap();
        let chunks = clusters.file_chunks(9, 1);
        store.upsert(chunks.clone()).await.unwrap();
        live[9] = chunks;

        let mut revector = |files: std::ops::Range<usize>| -> Vec<VectorEntry> {
            let mut out = Vec::new();
            for f in files {
                for e in &live[f] {
                    let vector = clusters.near(f, 0.15);
                    out.push(vec_entry(&e.id, &e.chunk.base.file_path, &vector));
                }
            }
            out
        };
        let all = revector(0..10);
        let again = revector(0..1);
        store.upsert(all.clone()).await.unwrap();
        store.upsert(again.clone()).await.unwrap();

        let mut by_id = all;
        for e in again {
            let at = by_id.iter().position(|l| l.id == e.id).unwrap();
            by_id[at] = e;
        }
        assert_eq!(store.count(), by_id.len() as f64);
        let mut q = 0;
        let found = recall(&store, &by_id, || {
            q += 1;
            clusters.near((q - 1) % 10, 0.2)
        });
        assert!(found >= 0.95, "{found}");
        store.shutdown().unwrap();
    });
}

#[test]
fn answers_a_store_under_the_scan_budget_exactly() {
    with_dir(|c| async move {
        let dims = 64;
        let store = open(&c.dir, dims);
        let mut next = seeded(31.0);
        let entries: Vec<VectorEntry> = (0..2000)
            .map(|i| {
                let vector: Vec<f64> = (0..dims).map(|_| next()).collect();
                vec_entry(&format!("v{i}"), &format!("/src/F{}.cs", i % 50), &vector)
            })
            .collect();
        store.upsert(entries.clone()).await.unwrap();
        let found = recall(&store, &entries, || (0..dims).map(|_| next()).collect());
        assert_eq!(found, 1.0);
        store.shutdown().unwrap();
    });
}

fn returns_all_chunks_best_first(count: usize) {
    with_dir(move |c| async move {
        let store = open(&c.dir, DIMS);
        let mut next = seeded(7.0);
        let entries: Vec<VectorEntry> = (0..count)
            .map(|i| {
                let vector: Vec<f64> = (0..DIMS).map(|_| next()).collect();
                vec_entry(&format!("v{i}"), &format!("/src/F{i}.cs"), &vector)
            })
            .collect();
        store.upsert(entries.clone()).await.unwrap();
        let hits = store.search(&entries[23].vector, store.count()).unwrap();
        assert_eq!(hits.len(), count);
        let ids: HashSet<&str> = hits.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(ids.len(), count);
        assert_eq!(hits[0].id, "v23");
        assert!(hits.windows(2).all(|w| w[0].score >= w[1].score));
        store.shutdown().unwrap();
    });
}

#[test]
fn returns_all_40_chunks_best_first() {
    returns_all_chunks_best_first(40);
}

#[test]
fn returns_all_400_chunks_best_first() {
    returns_all_chunks_best_first(400);
}
