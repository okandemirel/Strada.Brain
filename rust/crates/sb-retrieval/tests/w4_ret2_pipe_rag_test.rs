//! `src/rag/rag-pipeline.test.ts`. The original mocks the chunker; here the real one runs, over
//! sources it cuts into as many chunks as the original's mock gave. A type declared under a blank
//! first line is one chunk (on the first line it would be a file header too).

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fs;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_contracts::AppError;
use sb_contracts::rag::traits::{IEmbeddingProvider, IRAGPipeline, IVectorStore};
use sb_contracts::rag::types::{
    ChunkKind, CodeChunkKind, ContextBudget, EmbeddingBatch, EmbeddingUsage, IndexedFile,
    SearchOptions, SearchResult, TruncationStrategy, VectorEntry, VectorSearchHit,
};
use sb_js::JsString;
use sb_js::json::Value;
use sb_replay::{TempDir, object};
use sb_retrieval::rag::chunk_json::chunk_from_value;
use sb_retrieval::rag::chunker::chunk_csharp_file;
use sb_retrieval::rag::rag_pipeline::{CodeStore, RAGPipeline, RAGPipelineConfig};
use support::{run, text};

/// Each text gets the unit vector of its place in the batch.
#[derive(Default)]
struct Embedder {
    calls: Cell<usize>,
}

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Embedder {
    fn name(&self) -> String {
        "mock-embedder".to_owned()
    }

    fn dimensions(&self) -> f64 {
        4.0
    }

    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        self.calls.set(self.calls.get() + 1);
        let embeddings = (0..texts.len())
            .map(|i| {
                let mut vector = vec![0.0; 4];
                vector[i % 4] = 1.0;
                vector
            })
            .collect();
        Ok(EmbeddingBatch {
            embeddings,
            usage: EmbeddingUsage {
                total_tokens: texts.len() as f64 * 10.0,
                prompt_tokens: None,
            },
            model: None,
            dimensions: None,
        })
    }
}

#[derive(Default)]
struct Store {
    held: RefCell<LinkedHashMap<String, VectorEntry>>,
    /// Hits the next search answers with, whatever the store holds.
    once: RefCell<VecDeque<Vec<VectorSearchHit>>>,
    /// Hits every search answers with.
    always: RefCell<Option<Vec<VectorSearchHit>>>,
    /// Whether the answer of `always` is cut to `topK`.
    sliced: Cell<bool>,
    count: Cell<Option<f64>>,
    removed_files: RefCell<Vec<String>>,
    upserts: Cell<usize>,
}

impl Store {
    fn answer_once(&self, hits: Vec<VectorSearchHit>) {
        self.once.borrow_mut().push_back(hits);
    }

    fn answer_always(&self, hits: Vec<VectorSearchHit>) {
        self.always.replace(Some(hits));
    }

    fn removed(&self, file: &str) -> bool {
        self.removed_files.borrow().iter().any(|f| f == file)
    }

    fn file_ids(&self, file: &str) -> Vec<String> {
        self.get_file_chunk_ids(file).unwrap()
    }
}

#[async_trait::async_trait(?Send)]
impl IVectorStore for Store {
    async fn initialize(&self) -> Result<(), AppError> {
        Ok(())
    }

    async fn shutdown(&self) -> Result<(), AppError> {
        Ok(())
    }

    async fn upsert(&self, entries: Vec<VectorEntry>) -> Result<(), AppError> {
        self.upserts.set(self.upserts.get() + 1);
        let mut held = self.held.borrow_mut();
        for e in entries {
            held.replace(e.id.clone(), e);
        }
        Ok(())
    }

    async fn remove(&self, ids: Vec<String>) -> Result<(), AppError> {
        for id in ids {
            self.held.borrow_mut().remove(&id);
        }
        Ok(())
    }

    async fn remove_by_file(&self, file_path: &str) -> Result<(), AppError> {
        self.removed_files.borrow_mut().push(file_path.to_owned());
        for id in self.file_ids(file_path) {
            self.held.borrow_mut().remove(&id);
        }
        Ok(())
    }

    async fn search(&self, _v: &[f64], top_k: f64) -> Result<Vec<VectorSearchHit>, AppError> {
        if let Some(hits) = self.once.borrow_mut().pop_front() {
            return Ok(hits);
        }
        if let Some(mut hits) = self.always.borrow().clone() {
            if self.sliced.get() {
                hits.truncate(top_k as usize);
            }
            return Ok(hits);
        }
        Ok(self
            .held
            .borrow()
            .values()
            .enumerate()
            .take(top_k as usize)
            .map(|(i, e)| VectorSearchHit {
                id: e.id.clone(),
                chunk: e.chunk.clone(),
                score: 1.0 - i as f64 * 0.05,
                distance_metric: None,
            })
            .collect())
    }

    fn count(&self) -> Result<f64, AppError> {
        Ok(self.count.get().unwrap_or(self.held.borrow().len() as f64))
    }

    fn has(&self, id: &str) -> Result<bool, AppError> {
        Ok(self.held.borrow().contains_key(id))
    }

    fn get_file_chunk_ids(&self, file_path: &str) -> Result<Vec<String>, AppError> {
        Ok(self
            .held
            .borrow()
            .values()
            .filter(|e| e.chunk.base.file_path == file_path)
            .map(|e| e.id.clone())
            .collect())
    }

    fn list_indexed_files(&self) -> Option<Result<Vec<IndexedFile>, AppError>> {
        // Per file, the hash and whether its chunks disagree.
        let mut files: LinkedHashMap<String, (Option<String>, bool)> = LinkedHashMap::new();
        for e in self.held.borrow().values() {
            let hash = e.chunk.base.file_content_hash.clone();
            match files.get_mut(&e.chunk.base.file_path) {
                None => {
                    files.insert(e.chunk.base.file_path.clone(), (hash, false));
                }
                Some(seen) => seen.1 |= seen.0 != hash,
            }
        }
        Some(Ok(files
            .into_iter()
            .map(|(file_path, (hash, conflicting))| IndexedFile {
                file_path,
                file_content_hash: hash.filter(|_| !conflicting),
            })
            .collect()))
    }
}

struct Ctx {
    embedder: Rc<Embedder>,
    store: Rc<Store>,
    pipeline: RAGPipeline,
}

impl Ctx {
    /// A new pipeline over the same embedder and store.
    fn pipeline_with(&self, context_max_tokens: Option<f64>) -> RAGPipeline {
        RAGPipeline::new(
            self.embedder.clone(),
            CodeStore::Other(self.store.clone()),
            RAGPipelineConfig {
                context_max_tokens,
                ..RAGPipelineConfig::default()
            },
        )
    }

    async fn search(&self, query: &str, options: Option<SearchOptions>) -> Vec<SearchResult> {
        self.pipeline.search(&query.into(), options).await.unwrap()
    }

    async fn index(&self, file: &str, content: &str) -> f64 {
        self.pipeline.index_file(file, content).await.unwrap()
    }
}

fn with_pipeline<F: Future<Output = ()> + 'static>(body: impl FnOnce(Ctx) -> F + 'static) {
    run(async move {
        let embedder = Rc::new(Embedder::default());
        let store = Rc::new(Store::default());
        let pipeline = RAGPipeline::new(
            embedder.clone(),
            CodeStore::Other(store.clone()),
            RAGPipelineConfig::default(),
        );
        body(Ctx {
            embedder,
            store,
            pipeline,
        })
        .await;
    });
}

/// `makeChunk`.
fn chunk_value(overrides: &[(&str, &str)]) -> Value {
    let mut chunk = object([
        ("id", text("chunk-1")),
        ("filePath", text("Assets/Foo.cs")),
        ("content", text("public class Foo { }")),
        ("startLine", Value::Number(1.0)),
        ("endLine", Value::Number(5.0)),
        ("kind", text("class")),
        ("contentHash", text("abc123")),
        ("indexedAt", Value::Number(1_700_000_000_000.0)),
        ("language", text("csharp")),
    ]);
    let Value::Object(members) = &mut chunk else {
        unreachable!("an object")
    };
    for (key, value) in overrides {
        members.insert(*key, text(value));
    }
    chunk
}

fn hit(score: f64, overrides: &[(&str, &str)]) -> VectorSearchHit {
    let chunk = chunk_from_value(&chunk_value(overrides));
    VectorSearchHit {
        id: chunk.base.id.clone(),
        chunk,
        score,
        distance_metric: None,
    }
}

fn result(vector_score: f64, final_score: f64, overrides: &[(&str, &str)]) -> SearchResult {
    SearchResult {
        chunk: chunk_from_value(&chunk_value(overrides)),
        vector_score,
        rerank_score: None,
        final_score,
        matched_keywords: None,
        match_explanation: None,
    }
}

fn ids(results: &[SearchResult]) -> Vec<&str> {
    results.iter().map(|r| r.chunk.base.id.as_str()).collect()
}

fn min_score(value: f64) -> Option<SearchOptions> {
    Some(SearchOptions {
        min_score: Some(value),
        ..SearchOptions::default()
    })
}

fn scoped(pattern: &str, root: &str) -> SearchOptions {
    SearchOptions {
        file_pattern: Some(pattern.into()),
        file_pattern_root: Some(root.to_owned()),
        min_score: Some(0.0),
        ..SearchOptions::default()
    }
}

/// The ids the chunker gives a source.
/// `path.join`, as the pipeline names the files under a project.
fn native(dir: &TempDir, rel: &str) -> String {
    sb_js::path::join(&[&dir.path(), rel])
}

fn chunk_ids(file: &str, content: &str) -> Vec<String> {
    chunk_csharp_file(file, &content.into())
        .unwrap()
        .into_iter()
        .map(|c| c.base.id)
        .collect()
}

/// A folder with an `Assets` folder.
fn project() -> TempDir {
    let dir = TempDir::new().unwrap();
    fs::create_dir_all(dir.join("Assets")).unwrap();
    dir
}

// ─── search ──────────────────────────────────────────────────────────────────

#[test]
fn returns_reranked_results_from_the_vector_store() {
    with_pipeline(|ctx| async move {
        ctx.store.answer_once(vec![
            hit(0.9, &[("id", "a"), ("content", "damage system")]),
            hit(
                0.5,
                &[
                    ("id", "b"),
                    ("content", "movement logic"),
                    ("kind", "method"),
                ],
            ),
        ]);

        let results = ctx.search("damage system", None).await;

        assert!(!results.is_empty());
        assert_eq!(results[0].chunk.base.id, "a");
        assert_eq!(results[0].vector_score.to_bits(), 0.9_f64.to_bits());
        assert!(results[0].final_score.is_finite());
    });
}

#[test]
fn filters_out_results_below_min_score() {
    with_pipeline(|ctx| async move {
        ctx.store.answer_once(vec![
            hit(0.9, &[("id", "a"), ("content", "health component")]),
            // Below any reasonable minScore after reranking.
            hit(
                0.01,
                &[
                    ("id", "b"),
                    ("content", "input handler"),
                    ("kind", "method"),
                ],
            ),
        ]);

        let results = ctx.search("health", min_score(0.5)).await;

        for r in &results {
            assert!(r.final_score >= 0.5);
        }
        assert!(!ids(&results).contains(&"b"));
    });
}

#[test]
fn filters_candidates_by_kinds_before_reranking() {
    with_pipeline(|ctx| async move {
        ctx.store.answer_once(vec![
            hit(0.8, &[("id", "cls"), ("content", "public class Foo {}")]),
            hit(
                0.75,
                &[
                    ("id", "mth"),
                    ("content", "void Update() {}"),
                    ("kind", "method"),
                ],
            ),
        ]);

        let options = SearchOptions {
            kinds: Some(vec![ChunkKind::Code(CodeChunkKind::Class)]),
            ..SearchOptions::default()
        };
        let results = ctx.search("foo", Some(options)).await;

        assert!(results.iter().all(|r| r.chunk.kind().as_str() == "class"));
        assert!(!ids(&results).contains(&"mth"));
    });
}

#[test]
fn slices_results_to_top_k() {
    with_pipeline(|ctx| async move {
        let hits = (0..20)
            .map(|i| {
                hit(
                    1.0 - f64::from(i) * 0.04,
                    &[
                        ("id", &format!("chunk-{i}")),
                        ("content", &format!("content {i}")),
                    ],
                )
            })
            .collect();
        ctx.store.answer_once(hits);

        let options = SearchOptions {
            top_k: Some(3.0),
            min_score: Some(0.0),
            ..SearchOptions::default()
        };
        let results = ctx.search("query", Some(options)).await;

        assert!(results.len() <= 3);
    });
}

// ─── search: filePattern ─────────────────────────────────────────────────────

fn ui(score: f64) -> VectorSearchHit {
    hit(
        score,
        &[
            ("id", "ui"),
            ("filePath", "/proj/Assets/Scripts/UI/Hud.cs"),
            ("content", "damage text"),
        ],
    )
}

fn combat(score: f64) -> VectorSearchHit {
    hit(
        score,
        &[
            ("id", "combat"),
            ("filePath", "/proj/Assets/Scripts/Combat/Damage.cs"),
            ("content", "damage calc"),
        ],
    )
}

#[test]
fn is_matched_as_a_glob_against_the_path_relative_to_file_pattern_root() {
    with_pipeline(|ctx| async move {
        ctx.store.answer_always(vec![ui(0.9), combat(0.8)]);

        let by_glob = ctx
            .search("damage", Some(scoped("**/Combat/**", "/proj")))
            .await;
        assert_eq!(ids(&by_glob), ["combat"]);

        let anchored = ctx
            .search("damage", Some(scoped("Assets/**/*.cs", "/proj")))
            .await;
        let mut found = ids(&anchored);
        found.sort_unstable();
        assert_eq!(found, ["combat", "ui"]);

        // A directory restricts the search to the files under it.
        let directory = ctx
            .search("damage", Some(scoped("Assets/Scripts/Combat", "/proj")))
            .await;
        assert_eq!(ids(&directory), ["combat"]);
    });
}

#[test]
fn never_matches_a_file_outside_the_root() {
    with_pipeline(|ctx| async move {
        ctx.store.answer_always(vec![hit(
            0.9,
            &[
                ("id", "elsewhere"),
                ("filePath", "/other/Assets/Combat/Damage.cs"),
                ("content", "damage"),
            ],
        )]);

        let results = ctx
            .search("damage", Some(scoped("**/Combat/**", "/proj")))
            .await;
        assert_eq!(ids(&results), Vec::<&str>::new());
    });
}

#[test]
fn searches_past_the_unfiltered_top_k_window_so_an_in_scope_hit_is_not_lost_behind_out_of_scope_ones()
 {
    with_pipeline(|ctx| async move {
        let mut ranked: Vec<VectorSearchHit> = (0..30)
            .map(|i| {
                hit(
                    0.9 - f64::from(i) * 0.01,
                    &[
                        ("id", &format!("ui-{i}")),
                        ("filePath", &format!("/proj/Assets/Scripts/UI/Hud{i}.cs")),
                        ("content", "damage"),
                    ],
                )
            })
            .collect();
        ranked.push(combat(0.5));
        ctx.store.count.set(Some(ranked.len() as f64));
        ctx.store.sliced.set(true);
        ctx.store.answer_always(ranked);

        let options = SearchOptions {
            top_k: Some(2.0),
            ..scoped("**/Combat/**", "/proj")
        };
        let results = ctx.search("damage", Some(options)).await;
        assert_eq!(ids(&results), ["combat"]);
    });
}

#[test]
fn also_matches_against_the_root_the_index_was_built_from() {
    with_pipeline(|ctx| async move {
        let dir = TempDir::new().unwrap();
        fs::create_dir_all(dir.join("Assets/Combat")).unwrap();
        let file = native(&dir, "Assets/Combat/Damage.cs");
        let content = "\npublic class Damage {}";
        fs::write(&file, content).unwrap();
        ctx.pipeline.index_project(&dir.path(), None).await.unwrap();

        let results = ctx
            .search(
                "Damage",
                Some(scoped("Assets/Combat/**", "/tmp/some-lease-of-it")),
            )
            .await;
        assert_eq!(ids(&results), chunk_ids(&file, content));
        assert_eq!(results.len(), 1);
    });
}

// ─── formatContext ───────────────────────────────────────────────────────────

fn budget(max_tokens: f64) -> ContextBudget {
    ContextBudget {
        max_tokens,
        truncation_strategy: TruncationStrategy::DropLowest,
        context_lines: 2.0,
        reserve_tokens: None,
    }
}

fn format(
    pipeline: &RAGPipeline,
    results: &[SearchResult],
    budget: Option<ContextBudget>,
) -> String {
    pipeline
        .format_context(results, budget.as_ref())
        .unwrap()
        .to_string_lossy()
}

/// The `high` and `low` results of a budget that holds one of them.
fn high_and_low() -> [SearchResult; 2] {
    let long = "x".repeat(500);
    [
        result(
            0.9,
            0.9,
            &[
                ("id", "high"),
                ("symbol", "HighScoreSystem"),
                ("content", &long),
            ],
        ),
        result(
            0.4,
            0.4,
            &[
                ("id", "low"),
                ("symbol", "LowScoreHelper"),
                ("content", &long),
            ],
        ),
    ]
}

#[test]
fn produces_markdown_with_fenced_code_blocks_for_each_result() {
    with_pipeline(|ctx| async move {
        let results = [result(
            0.9,
            0.85,
            &[
                ("id", "c1"),
                ("symbol", "Foo"),
                ("content", "public class Foo {}"),
            ],
        )];

        let output = format(&ctx.pipeline, &results, None);

        assert!(output.contains("```csharp"));
        assert!(output.contains("```"));
        assert!(output.contains("public class Foo {}"));
        assert!(output.contains("Assets/Foo.cs"));
    });
}

#[test]
fn respects_token_budget_and_drops_lowest_scored_chunks_when_over_budget() {
    with_pipeline(|ctx| async move {
        // 150 tokens are 600 characters: the first chunk of 500 fits, the second does not.
        let output = format(&ctx.pipeline, &high_and_low(), Some(budget(150.0)));

        assert!(output.contains("HighScoreSystem"));
        assert!(!output.contains("LowScoreHelper"));
    });
}

#[test]
fn falls_back_to_the_top_result_truncated_when_the_single_top_chunk_exceeds_the_budget_l1() {
    with_pipeline(|ctx| async move {
        let long = "x".repeat(500);
        let results = [result(
            0.9,
            0.9,
            &[("id", "big"), ("symbol", "BigSystem"), ("content", &long)],
        )];

        let output = format(&ctx.pipeline, &results, Some(budget(10.0)));

        assert_ne!(output, "");
        assert!(output.contains("BigSystem"));
        assert!(output.contains("```csharp"));
        assert!(!output.contains(&long));
    });
}

#[test]
fn reports_the_spans_it_actually_included_and_the_ones_it_dropped_d48() {
    with_pipeline(|ctx| async move {
        let results = high_and_low();
        let budget = budget(150.0);

        let formatted = ctx
            .pipeline
            .format_context_with_spans(&results, Some(&budget))
            .unwrap()
            .unwrap();

        assert_eq!(ids(&formatted.included), ["high"]);
        assert_eq!(ids(&formatted.dropped), ["low"]);
        assert_eq!(
            formatted.text.to_string_lossy(),
            format(&ctx.pipeline, &results, Some(budget))
        );
    });
}

#[test]
fn reports_the_truncated_content_it_rendered_not_the_span_it_was_handed_d48() {
    with_pipeline(|ctx| async move {
        let long = "x".repeat(500);
        let results = [result(
            0.9,
            0.9,
            &[("id", "big"), ("symbol", "BigSystem"), ("content", &long)],
        )];

        let formatted = ctx
            .pipeline
            .format_context_with_spans(&results, Some(&budget(10.0)))
            .unwrap()
            .unwrap();

        assert_eq!(formatted.included.len(), 1);
        let shown = &formatted.included[0].chunk.base.content;
        assert_eq!(shown.len(), 40);
        assert!(
            formatted
                .text
                .to_string_lossy()
                .contains(&shown.to_string_lossy())
        );
        assert!(formatted.dropped.is_empty());
    });
}

#[test]
fn returns_an_empty_string_for_an_empty_results_array() {
    with_pipeline(|ctx| async move {
        assert_eq!(format(&ctx.pipeline, &[], None), "");
    });
}

#[test]
fn includes_score_annotation_in_the_output_header() {
    with_pipeline(|ctx| async move {
        let results = [result(
            0.75,
            0.82,
            &[("id", "c1"), ("content", "public class Bar {}")],
        )];

        assert!(format(&ctx.pipeline, &results, None).contains("0.820"));
    });
}

#[test]
fn budgets_an_unbudgeted_call_by_rag_context_max_tokens_not_a_fixed_4000() {
    with_pipeline(|ctx| async move {
        let capped = ctx.pipeline_with(Some(500.0));
        let long = "x".repeat(1500);
        let results = [
            result(
                0.9,
                0.9,
                &[("id", "a"), ("symbol", "First"), ("content", &long)],
            ),
            result(
                0.8,
                0.8,
                &[("id", "b"), ("symbol", "Second"), ("content", &long)],
            ),
        ];

        let formatted = capped
            .format_context_with_spans(&results, None)
            .unwrap()
            .unwrap();

        assert_eq!(capped.context_max_tokens().to_bits(), 500.0_f64.to_bits());
        // 2000 characters: the first span of 1500 fits, the second does not.
        assert_eq!(ids(&formatted.included), ["a"]);
        assert_eq!(ids(&formatted.dropped), ["b"]);
        // Unconfigured, the documented default holds.
        assert_eq!(
            ctx.pipeline.context_max_tokens().to_bits(),
            4000.0_f64.to_bits()
        );
    });
}

// ─── indexProject ────────────────────────────────────────────────────────────

#[test]
fn counts_only_the_files_it_can_actually_index_not_every_file_it_globbed_audited_2026_09_02() {
    with_pipeline(|ctx| async move {
        let dir = project();
        fs::write(native(&dir, "Assets/Foo.cs"), "\npublic class Foo {}").unwrap();
        // The C# chunker can never index these, so they must not count.
        fs::write(native(&dir, "a.ts"), "export const a = 1;").unwrap();
        fs::write(native(&dir, "README.md"), "# readme").unwrap();
        fs::write(native(&dir, "package.json"), "{}").unwrap();
        fs::write(native(&dir, "ci.yml"), "on: push").unwrap();

        let stats = ctx.pipeline.index_project(&dir.path(), None).await.unwrap();

        assert_eq!(stats.total_files.to_bits(), 1.0_f64.to_bits());
        assert_eq!(stats.changed_files.to_bits(), 1.0_f64.to_bits());
        assert_eq!(stats.total_chunks.to_bits(), 1.0_f64.to_bits());
        assert!(stats.errors.is_empty());
    });
}

#[test]
fn drops_the_vectors_of_files_that_are_gone() {
    with_pipeline(|ctx| async move {
        let dir = project();
        let gone = native(&dir, "Assets/Save.cs");
        fs::write(&gone, "\npublic class Save {}").unwrap();
        ctx.pipeline.index_project(&dir.path(), None).await.unwrap();
        assert!(!ctx.search("Save", None).await.is_empty());

        fs::remove_file(&gone).unwrap();
        ctx.pipeline.index_project(&dir.path(), None).await.unwrap();
        assert!(ctx.store.removed(&gone));
        assert_eq!(ctx.search("Save", None).await.len(), 0);
    });
}

// ─── initialize (D46) ────────────────────────────────────────────────────────

#[test]
fn rebuilds_the_file_hash_map_from_the_store_so_a_restart_neither_re_embeds_nor_keeps_deleted_files_d46()
 {
    with_pipeline(|ctx| async move {
        let dir = project();
        let kept = native(&dir, "Assets/Keep.cs");
        let gone = native(&dir, "Assets/Gone.cs");
        fs::write(&kept, "\npublic class Keep { void Stay() {} }").unwrap();
        fs::write(&gone, "\npublic class Gone { void Vanish() {} }").unwrap();

        // Boot 1: index both files.
        ctx.pipeline.initialize().await.unwrap();
        ctx.pipeline.index_project(&dir.path(), None).await.unwrap();
        assert_eq!(ctx.store.count().unwrap().to_bits(), 2.0_f64.to_bits());

        // Boot 2: a new pipeline over the same store.
        let rebooted = ctx.pipeline_with(None);
        rebooted.initialize().await.unwrap();

        // Gone.cs disappeared while the process was down.
        fs::remove_file(&gone).unwrap();
        ctx.embedder.calls.set(0);
        ctx.store.removed_files.borrow_mut().clear();

        rebooted.index_project(&dir.path(), None).await.unwrap();

        assert!(ctx.store.removed(&gone));
        assert_eq!(ctx.store.file_ids(&gone).len(), 0);
        // The surviving file is not embedded again.
        assert_eq!(ctx.embedder.calls.get(), 0);
        assert_eq!(ctx.store.file_ids(&kept).len(), 1);
        assert_eq!(ctx.store.count().unwrap().to_bits(), 1.0_f64.to_bits());
    });
}

#[test]
fn re_embeds_a_file_that_changed_while_the_process_was_down_d46_guard() {
    with_pipeline(|ctx| async move {
        let dir = project();
        let file = native(&dir, "Assets/Edited.cs");
        fs::write(&file, "\npublic class Edited { void One() {} }").unwrap();

        ctx.pipeline.initialize().await.unwrap();
        ctx.pipeline.index_project(&dir.path(), None).await.unwrap();

        let rebooted = ctx.pipeline_with(None);
        rebooted.initialize().await.unwrap();

        fs::write(
            &file,
            "\npublic class Edited { void One() {} }\npublic class Two {}",
        )
        .unwrap();
        ctx.embedder.calls.set(0);

        let stats = rebooted.index_project(&dir.path(), None).await.unwrap();

        assert!(ctx.embedder.calls.get() > 0);
        assert_eq!(stats.changed_files.to_bits(), 1.0_f64.to_bits());
        assert_eq!(ctx.store.file_ids(&file).len(), 2);
    });
}

// ─── indexFile ───────────────────────────────────────────────────────────────

fn count(value: f64) -> u64 {
    value.to_bits()
}

#[test]
fn skips_non_c_files_instead_of_feeding_them_through_the_c_chunker() {
    with_pipeline(|ctx| async move {
        // Text the C# chunker would cut a chunk out of.
        let indexed = ctx.index("src/a.ts", "\npublic class A {}").await;

        assert_eq!(count(indexed), count(0.0));
        assert_eq!(ctx.embedder.calls.get(), 0);
    });
}

#[test]
fn skips_indexing_when_the_file_content_has_not_changed_same_hash() {
    with_pipeline(|ctx| async move {
        let content = "\npublic class Foo {}";

        assert_eq!(count(ctx.index("Assets/Foo.cs", content).await), count(1.0));
        assert_eq!(count(ctx.index("Assets/Foo.cs", content).await), count(0.0));
        // Nothing was embedded or written the second time.
        assert_eq!(ctx.embedder.calls.get(), 1);
        assert_eq!(ctx.store.upserts.get(), 1);
    });
}

#[test]
fn re_indexes_when_the_file_content_changes() {
    with_pipeline(|ctx| async move {
        let original = "\npublic class Foo {}";
        let updated = "\npublic class Foo { void NewMethod() {} }\npublic class Bar {}";

        assert_eq!(
            count(ctx.index("Assets/Foo.cs", original).await),
            count(1.0)
        );
        assert_eq!(count(ctx.index("Assets/Foo.cs", updated).await), count(2.0));
        // The stale vectors were cleared.
        assert!(ctx.store.removed("Assets/Foo.cs"));
    });
}

#[test]
fn drops_a_file_s_vectors_when_it_now_chunks_to_nothing() {
    with_pipeline(|ctx| async move {
        let indexed = ctx
            .index("Assets/Save.cs", "\nclass Save { void Run() {} }")
            .await;
        assert_eq!(count(indexed), count(1.0));
        assert!(!ctx.search("Run", None).await.is_empty());

        ctx.store.removed_files.borrow_mut().clear();
        assert_eq!(count(ctx.index("Assets/Save.cs", "").await), count(0.0));
        assert!(ctx.store.removed("Assets/Save.cs"));
        assert_eq!(ctx.search("Run", None).await.len(), 0);
    });
}
