//! `src/rag/hnsw/hnsw-integration.test.ts`: the pipeline over an HNSW store it is given.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use std::collections::{BTreeSet, HashSet};
use std::rc::Rc;
use std::time::Instant;

use sb_contracts::AppError;
use sb_contracts::rag::traits::{IEmbeddingProvider, IRAGPipeline};
use sb_contracts::rag::types::{
    ChunkKind, CodeChunkKind, ContextBudget, EmbeddingBatch, EmbeddingUsage, SearchOptions,
    SearchResult, TruncationStrategy,
};
use sb_js::JsString;
use sb_replay::TempDir;
use sb_retrieval::rag::chunker::chunk_csharp_file;
use sb_retrieval::rag::hnsw::hnsw_vector_store::{
    HnswVectorStore, create_hnsw_vector_store, is_hnsw_available,
};
use sb_retrieval::rag::rag_pipeline::{CodeStore, RAGPipeline, RAGPipelineConfig};
use support::{config, n, run, text};

const DIMENSIONS: usize = 128;

/// Deterministic embeddings from the content.
struct Mock;

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Mock {
    fn name(&self) -> String {
        "mock".to_owned()
    }

    fn dimensions(&self) -> f64 {
        DIMENSIONS as f64
    }

    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        let embeddings = texts
            .iter()
            .map(|t| {
                let mut vector = vec![0.0_f64; DIMENSIONS];
                for (i, &unit) in t.units().iter().enumerate() {
                    vector[i % DIMENSIONS] += f64::from(unit) / 255.0;
                }
                let norm = vector.iter().map(|x| x * x).sum::<f64>().sqrt();
                if norm > 0.0 {
                    for x in &mut vector {
                        *x /= norm;
                    }
                }
                vector
            })
            .collect();
        let joined: usize = texts.iter().map(|t| t.units().len()).sum();
        Ok(EmbeddingBatch {
            embeddings,
            usage: EmbeddingUsage {
                total_tokens: (joined + texts.len().saturating_sub(1)) as f64,
                prompt_tokens: None,
            },
            model: None,
            dimensions: None,
        })
    }
}

struct Ctx {
    store: HnswVectorStore,
    pipeline: RAGPipeline,
}

impl Ctx {
    async fn index(&self, file: &str, content: &str) -> f64 {
        self.pipeline.index_file(file, content).await.unwrap()
    }

    async fn search(&self, query: &str, options: Option<SearchOptions>) -> Vec<SearchResult> {
        self.pipeline.search(&query.into(), options).await.unwrap()
    }

    fn format(&self, results: &[SearchResult], max_tokens: Option<f64>) -> JsString {
        let budget = max_tokens.map(|max_tokens| ContextBudget {
            max_tokens,
            truncation_strategy: TruncationStrategy::DropLowest,
            context_lines: 2.0,
            reserve_tokens: None,
        });
        self.pipeline
            .format_context(results, budget.as_ref())
            .unwrap()
    }
}

fn with_hnsw<F: Future<Output = ()> + 'static>(body: impl FnOnce(Rc<Ctx>) -> F + 'static) {
    // The original skips the suite without the native library; the port always has its index.
    assert!(is_hnsw_available());
    let tmp = TempDir::new().unwrap();
    run(async move {
        let settings = config(
            DIMENSIONS,
            &[
                ("maxElements", n(1000)),
                ("M", n(8)),
                ("efConstruction", n(50)),
                ("efSearch", n(32)),
                ("metric", text("cosine")),
                ("quantization", text("none")),
            ],
        );
        let store = create_hnsw_vector_store(&tmp.join("vectors"), &settings)
            .await
            .unwrap();
        let pipeline = RAGPipeline::new(
            Rc::new(Mock),
            CodeStore::Other(Rc::new(store.clone())),
            RAGPipelineConfig::default(),
        );
        pipeline.initialize().await.unwrap();
        let ctx = Rc::new(Ctx { store, pipeline });

        body(ctx.clone()).await;

        ctx.pipeline.shutdown().await.unwrap();
    });
}

fn top(top_k: f64) -> SearchOptions {
    SearchOptions {
        top_k: Some(top_k),
        ..SearchOptions::default()
    }
}

fn min_score(value: f64) -> Option<SearchOptions> {
    Some(SearchOptions {
        min_score: Some(value),
        ..SearchOptions::default()
    })
}

fn any_path(results: &[SearchResult], part: &str) -> bool {
    results
        .iter()
        .any(|r| r.chunk.base.file_path.contains(part))
}

// ─── end-to-end pipeline ─────────────────────────────────────────────────────

#[test]
fn should_index_and_search_code_chunks() {
    with_hnsw(|ctx| async move {
        let code = "
namespace TestProject {
    public class Calculator {
        public int Add(int a, int b) {
            return a + b;
        }
        
        public int Subtract(int a, int b) {
            return a - b;
        }
    }
}
";

        assert!(ctx.index("/test/Calculator.cs", code).await > 0.0);

        let results = ctx.search("addition method", None).await;

        assert!(!results.is_empty());
        assert!(results.iter().any(|r| {
            r.chunk
                .base
                .content
                .to_string_lossy()
                .to_lowercase()
                .contains("add")
        }));
    });
}

#[test]
fn should_handle_multiple_files() {
    with_hnsw(|ctx| async move {
        let user = "
public class UserService {
    public User GetUser(int id) { /* ... */ }
    public void SaveUser(User user) { /* ... */ }
}
";
        let order = "
public class OrderService {
    public Order GetOrder(int id) { /* ... */ }
    public void ProcessOrder(Order order) { /* ... */ }
}
";
        ctx.index("/test/UserService.cs", user).await;
        ctx.index("/test/OrderService.cs", order).await;

        let users = ctx.search("user service", None).await;
        assert!(any_path(&users, "UserService"));

        let orders = ctx.search("order processing", None).await;
        assert!(any_path(&orders, "OrderService"));
    });
}

#[test]
fn should_support_filtering_by_kind() {
    with_hnsw(|ctx| async move {
        let code = "
public class MyClass {
    public void MyMethod() { }
}
";
        ctx.index("/test/MyClass.cs", code).await;

        assert!(!ctx.search("my", Some(top(10.0))).await.is_empty());

        let options = SearchOptions {
            kinds: Some(vec![ChunkKind::Code(CodeChunkKind::Class)]),
            ..top(10.0)
        };
        let classes = ctx.search("my", Some(options)).await;
        assert!(classes.iter().all(|r| r.chunk.kind().as_str() == "class"));
    });
}

#[test]
fn should_support_file_pattern_filtering() {
    with_hnsw(|ctx| async move {
        ctx.index(
            "/test/Services/UserService.cs",
            "public class UserService {}",
        )
        .await;
        ctx.index("/test/Models/User.cs", "public class User {}")
            .await;
        ctx.index(
            "/test/Controllers/UserController.cs",
            "public class UserController {}",
        )
        .await;

        // A glob over the path relative to the project root.
        let options = SearchOptions {
            file_pattern: Some("**/Services/**".into()),
            file_pattern_root: Some("/test".to_owned()),
            min_score: Some(0.0),
            ..top(10.0)
        };
        let results = ctx.search("user", Some(options)).await;

        let paths: BTreeSet<&str> = results
            .iter()
            .map(|r| r.chunk.base.file_path.as_str())
            .collect();
        assert_eq!(paths, BTreeSet::from(["/test/Services/UserService.cs"]));
    });
}

#[test]
fn should_respect_minimum_score_threshold() {
    with_hnsw(|ctx| async move {
        ctx.index("/test/Test.cs", "public class Test {}").await;

        let low = ctx
            .search("completely unrelated query", min_score(0.1))
            .await;
        let high = ctx
            .search("completely unrelated query", min_score(0.9))
            .await;

        assert!(high.len() <= low.len());
    });
}

// ─── a file whose chunks share an id (memory-rag#1) ──────────────────────────

/// Over the chunk limit, so the chunker splits it per member, and the parser reads
/// `public PlayerController(int hp)` both as a method and as a constructor.
fn player_controller(version: u32) -> String {
    let methods: Vec<String> = (0..16)
        .map(|i| {
            format!(
                "    public int Method{i}(int a)\n    {{\n        var total = a * {i} + 12345;\n        return total - {i};\n    }}\n"
            )
        })
        .collect();
    format!(
        "using UnityEngine;\n\npublic class PlayerController : MonoBehaviour\n{{\n    private int _hp;\n\n    public PlayerController(int hp)\n    {{\n        _hp = hp + {version};\n    }}\n\n{}}}\n",
        methods.join("\n")
    )
}

#[test]
fn leaves_nothing_of_the_file_behind_once_it_is_removed_however_often_it_was_edited() {
    with_hnsw(|ctx| async move {
        const FILE: &str = "/test/PlayerController.cs";
        let ids: Vec<String> = chunk_csharp_file(FILE, &player_controller(1).as_str().into())
            .unwrap()
            .into_iter()
            .map(|c| c.base.id)
            .collect();
        let unique = ids.iter().collect::<HashSet<_>>().len();
        // The precondition this case is about: the real chunker repeats an id.
        assert!(unique < ids.len());

        for version in [1, 2, 3] {
            ctx.index(FILE, &player_controller(version)).await;
            assert_eq!(ctx.store.count().to_bits(), (unique as f64).to_bits());
        }

        ctx.pipeline.remove_file(FILE).await.unwrap();

        assert_eq!(ctx.store.count().to_bits(), 0.0_f64.to_bits());
        assert_eq!(ctx.store.get_file_chunk_ids(FILE), Vec::<String>::new());
        let options = SearchOptions {
            min_score: Some(0.0),
            ..top(50.0)
        };
        let hits = ctx.search("PlayerController hp", Some(options)).await;
        let left: Vec<String> = hits
            .iter()
            .filter(|h| h.chunk.base.file_path == FILE)
            .map(|h| h.chunk.base.content.to_string_lossy())
            .collect();
        assert_eq!(left, Vec::<String>::new());
    });
}

// ─── context formatting ──────────────────────────────────────────────────────

/// The `beforeEach` of the context formatting cases.
async fn index_calculator(ctx: &Ctx) {
    let code = "
public class Calculator {
    // Adds two numbers together
    public int Add(int a, int b) {
        return a + b;
    }
}
";
    ctx.index("/test/Calculator.cs", code).await;
}

#[test]
fn should_format_search_results_as_context() {
    with_hnsw(|ctx| async move {
        index_calculator(&ctx).await;

        let results = ctx.search("addition", None).await;
        let context = ctx.format(&results, None).to_string_lossy();

        assert!(context.contains("Calculator"));
        assert!(context.contains("Add"));
        assert!(context.contains("csharp"));
    });
}

#[test]
fn should_respect_context_budget() {
    with_hnsw(|ctx| async move {
        index_calculator(&ctx).await;

        let results = ctx.search("addition", None).await;

        // Both calls answer; only the limited one has a bound to check.
        ctx.format(&results, Some(10_000.0));
        let limited = ctx.format(&results, Some(50.0));

        // About 200 characters of content (50 tokens of 4).
        assert!(limited.len() <= 400);
    });
}

#[test]
fn should_support_drop_lowest_truncation_strategy() {
    with_hnsw(|ctx| async move {
        index_calculator(&ctx).await;
        for i in 0..10 {
            ctx.index(
                &format!("/test/Class{i}.cs"),
                &format!("public class Class{i} {{}}"),
            )
            .await;
        }

        let results = ctx.search("class", Some(top(10.0))).await;
        let context = ctx.format(&results, Some(500.0));

        assert!(!context.is_empty());
    });
}

// ─── indexing operations ─────────────────────────────────────────────────────

#[test]
fn should_not_re_index_unchanged_files() {
    with_hnsw(|ctx| async move {
        let content = "public class Test {}";

        let first = ctx.index("/test/Test.cs", content).await;
        let second = ctx.index("/test/Test.cs", content).await;

        assert!(first >= 0.0);
        assert_eq!(second.to_bits(), 0.0_f64.to_bits());
    });
}

#[test]
fn should_re_index_changed_files() {
    with_hnsw(|ctx| async move {
        ctx.index("/test/Test.cs", "public class Test {}").await;
        let second = ctx
            .index(
                "/test/Test.cs",
                "public class Test { public void Method() {} }",
            )
            .await;

        assert!(second > 0.0);
    });
}

#[test]
fn should_remove_files_from_index() {
    with_hnsw(|ctx| async move {
        ctx.index("/test/TestRemove.cs", "public class TestRemove {}")
            .await;

        assert!(!ctx.search("TestRemove", None).await.is_empty());

        ctx.pipeline
            .remove_file("/test/TestRemove.cs")
            .await
            .unwrap();

        // The statistics are still there to read.
        let stats = ctx.pipeline.get_stats().unwrap();
        assert!(stats.total_files.is_finite());
    });
}

#[test]
fn should_provide_indexing_stats() {
    with_hnsw(|ctx| async move {
        let stats = ctx.pipeline.get_stats().unwrap();

        assert!(stats.total_files.is_finite());
        assert!(stats.total_chunks.is_finite());
        assert!(stats.indexed_at.is_finite());
        assert!(stats.duration_ms.is_finite());
    });
}

// ─── performance characteristics ─────────────────────────────────────────────

#[test]
fn should_handle_large_number_of_chunks_efficiently() {
    with_hnsw(|ctx| async move {
        for i in 0..50 {
            let content = format!(
                "
public class Class{i} {{
    public void Method{i}() {{ }}
}}
"
            );
            ctx.index(&format!("/test/Class{i}.cs"), &content).await;
        }

        let started = Instant::now();
        let results = ctx.search("method", None).await;
        let took = started.elapsed();

        assert!(!results.is_empty());
        assert!(took.as_millis() < 1000);
    });
}
