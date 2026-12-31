//! `src/rag/rag-pipeline-concurrent-index.test.ts`: a full index that runs while something else
//! updates the index. Every case parks the walk inside the embedding of one file, makes the
//! other update, then lets the walk go. The project is an invented greenhouse.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use std::cell::{Cell, RefCell};
use std::fs;
use std::path::Path;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::rag::traits::{IEmbeddingProvider, IRAGPipeline};
use sb_contracts::rag::types::{EmbeddingBatch, EmbeddingUsage, SearchOptions};
use sb_js::JsString;
use sb_replay::TempDir;
use sb_retrieval::rag::rag_pipeline::{CodeStore, RAGPipeline, RAGPipelineConfig};
use sb_retrieval::rag::vector_store::FileVectorStore;
use sb_rt::{Task, set_immediate, start};
use support::run;

const TRAY_REL: &str = "Assets/Scripts/Greenhouse/SeedTray.cs";
const WATER_REL: &str = "Assets/Scripts/Greenhouse/Watering.cs";
const COMPOST_REL: &str = "Assets/Scripts/Greenhouse/CompostBin.cs";
const TRELLIS_REL: &str = "Assets/Scripts/Greenhouse/Trellis.cs";

fn cs_class(name: &str, body: &str) -> String {
    format!(
        "namespace Greenhouse\n{{\n    public static class {name}\n    {{\n{body}\n    }}\n}}\n"
    )
}

fn tray(per_shelf: u32) -> String {
    cs_class(
        "SeedTray",
        &format!(
            "        // Seed trays on one shelf.\n        public const int TraysPerShelf = {per_shelf};"
        ),
    )
}

fn water(litres: u32) -> String {
    cs_class(
        "Watering",
        &format!(
            "        // Litres of water each bed gets per day.\n        public const int LitresPerDay = {litres};"
        ),
    )
}

fn compost() -> String {
    cs_class(
        "CompostBin",
        "        // Weeks the compost rests before it feeds a bed.\n        public const int CompostWeeks = 6;",
    )
}

fn trellis() -> String {
    cs_class(
        "Trellis",
        "        // Vines one trellis holds.\n        public const int VinesPerTrellis = 4;",
    )
}

/// One dimension per domain word, so a search lands on the greenhouse files.
const VOCAB: [&str; 7] = [
    "seed", "tray", "water", "litre", "compost", "trellis", "vine",
];

struct Held {
    marker: &'static str,
    entered: Task<()>,
    opened: Task<()>,
}

/// Holds the next embedding whose text contains the marker until the gate is opened.
struct Gate {
    entered: Task<()>,
    opened: Task<()>,
}

#[derive(Default)]
struct Vocab {
    gate: RefCell<Option<Held>>,
}

impl Vocab {
    fn park_on(&self, marker: &'static str) -> Gate {
        let entered = Task::pending();
        let opened = Task::pending();
        self.gate.replace(Some(Held {
            marker,
            entered: entered.clone(),
            opened: opened.clone(),
        }));
        Gate { entered, opened }
    }
}

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Vocab {
    fn name(&self) -> String {
        "vocab".to_owned()
    }

    fn dimensions(&self) -> f64 {
        VOCAB.len() as f64 + 1.0
    }

    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        let texts: Vec<String> = texts.iter().map(JsString::to_string_lossy).collect();
        let held = self
            .gate
            .borrow_mut()
            .take_if(|held| texts.iter().any(|t| t.contains(held.marker)));
        if let Some(held) = held {
            held.entered.settle(());
            held.opened.await;
        }
        let embeddings = texts
            .iter()
            .map(|t| {
                let lower = sb_js::to_lower_case(t);
                VOCAB
                    .iter()
                    .map(|word| lower.matches(word).count() as f64)
                    .chain([0.1])
                    .collect()
            })
            .collect();
        Ok(EmbeddingBatch {
            embeddings,
            usage: EmbeddingUsage {
                total_tokens: 0.0,
                prompt_tokens: None,
            },
            model: None,
            dimensions: None,
        })
    }
}

/// Gives `update` the event loop until it settles, or for 50 turns if it is waiting on
/// something. An update that does not wait for the parked walk finishes here, before the walk
/// goes on; one that waits for it is still waiting when the gate opens.
async fn run_unless_waiting<T: Clone + 'static>(update: &Task<T>) {
    let settled = Rc::new(Cell::new(false));
    let flag = settled.clone();
    update.react(move |_| flag.set(true));
    for _ in 0..50 {
        if settled.get() {
            break;
        }
        set_immediate().await;
    }
}

struct Ctx {
    _tmp: TempDir,
    checkout: String,
    store: FileVectorStore,
    embedder: Rc<Vocab>,
    rag: RAGPipeline,
}

impl Ctx {
    fn at(&self, rel: &str) -> String {
        sb_js::path::join(&[&self.checkout, rel])
    }

    fn put(&self, rel: &str, body: &str) {
        let path = self.at(rel);
        fs::create_dir_all(Path::new(&path).parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }

    fn remove(&self, rel: &str) {
        fs::remove_file(self.at(rel)).unwrap();
    }

    fn indexed_paths(&self) -> Vec<String> {
        let files = self.store.list_indexed_files();
        let mut paths: Vec<String> = files.into_iter().map(|f| f.file_path).collect();
        paths.sort();
        paths
    }

    fn paths(&self, rels: &[&str]) -> Vec<String> {
        let mut paths: Vec<String> = rels.iter().map(|rel| self.at(rel)).collect();
        paths.sort();
        paths
    }

    async fn indexed_text(&self) -> String {
        let options = SearchOptions {
            top_k: Some(100.0),
            min_score: Some(-1.0),
            ..SearchOptions::default()
        };
        let query = "seed tray water litre compost trellis vine";
        let hits = self.rag.search(&query.into(), Some(options)).await.unwrap();
        let contents: Vec<String> = hits
            .iter()
            .map(|hit| hit.chunk.base.content.to_string_lossy())
            .collect();
        contents.join("\n")
    }

    /// `indexProject`, running from this call.
    fn walk(&self) -> Task<Result<(), String>> {
        let (rag, checkout) = (self.rag.clone(), self.checkout.clone());
        start(async move {
            rag.index_project(&checkout, None)
                .await
                .map(drop)
                .map_err(|e| e.message)
        })
    }

    async fn index_project(&self) {
        self.walk().await.unwrap();
    }

    async fn index_file(&self, rel: &str, content: &str) {
        self.rag.index_file(&self.at(rel), content).await.unwrap();
    }
}

fn greenhouse<F: Future<Output = ()> + 'static>(body: impl FnOnce(Rc<Ctx>) -> F + 'static) {
    let tmp = TempDir::new().unwrap();
    run(async move {
        let checkout = tmp.join("greenhouse");
        let embedder = Rc::new(Vocab::default());
        let store = FileVectorStore::new(&tmp.join("vectors"), embedder.dimensions());
        let rag = RAGPipeline::new(
            embedder.clone(),
            CodeStore::File(store.clone()),
            RAGPipelineConfig {
                use_hnsw: Some(false),
                ..RAGPipelineConfig::default()
            },
        );
        let ctx = Rc::new(Ctx {
            _tmp: tmp,
            checkout,
            store,
            embedder,
            rag,
        });
        ctx.put(TRAY_REL, &tray(24));
        ctx.put(WATER_REL, &water(3));
        ctx.rag.initialize().await.unwrap();

        body(ctx.clone()).await;

        ctx.rag.shutdown().await.unwrap();
    });
}

#[test]
fn a_file_indexed_after_the_walk_s_glob_stays_after_its_sweep_while_a_file_deleted_before_the_walk_is_still_dropped()
 {
    greenhouse(|ctx| async move {
        ctx.put(COMPOST_REL, &compost());
        ctx.index_project().await;
        assert_eq!(
            ctx.indexed_paths(),
            ctx.paths(&[TRAY_REL, WATER_REL, COMPOST_REL])
        );
        // Gone before the walk: the sweep must still drop it.
        ctx.remove(COMPOST_REL);
        // Changed, so the walk embeds it again, and parks there.
        ctx.put(TRAY_REL, &tray(30));
        let parked = ctx.embedder.park_on("TraysPerShelf = 30");

        let walk = ctx.walk();
        parked.entered.await;
        // Published while the walk runs, after its glob.
        ctx.put(TRELLIS_REL, &trellis());
        ctx.index_file(TRELLIS_REL, &trellis()).await;
        parked.opened.settle(());
        walk.await.unwrap();

        assert_eq!(
            ctx.indexed_paths(),
            ctx.paths(&[TRAY_REL, WATER_REL, TRELLIS_REL])
        );
    });
}

#[test]
fn a_file_the_index_had_missing_when_the_walk_globbed_and_published_back_while_it_runs_stays() {
    greenhouse(|ctx| async move {
        ctx.put(TRELLIS_REL, &trellis());
        ctx.index_project().await;
        ctx.remove(TRELLIS_REL);
        ctx.put(TRAY_REL, &tray(30));
        let parked = ctx.embedder.park_on("TraysPerShelf = 30");

        let walk = ctx.walk();
        parked.entered.await;
        // Back with the bytes the index already holds: the update has nothing to embed.
        ctx.put(TRELLIS_REL, &trellis());
        ctx.index_file(TRELLIS_REL, &trellis()).await;
        parked.opened.settle(());
        walk.await.unwrap();

        assert_eq!(
            ctx.indexed_paths(),
            ctx.paths(&[TRAY_REL, WATER_REL, TRELLIS_REL])
        );
    });
}

#[test]
fn the_walk_s_update_of_a_file_read_before_a_newer_version_was_indexed_never_lands_over_it() {
    greenhouse(|ctx| async move {
        ctx.index_project().await;
        ctx.put(WATER_REL, &water(4));
        let parked = ctx.embedder.park_on("LitresPerDay = 4");

        let walk = ctx.walk();
        // The walk has read LitresPerDay = 4 and is embedding it.
        parked.entered.await;
        ctx.put(WATER_REL, &water(6));
        let newer = {
            let ctx = ctx.clone();
            start(async move { ctx.index_file(WATER_REL, &water(6)).await })
        };
        run_unless_waiting(&newer).await;
        parked.opened.settle(());
        walk.await.unwrap();
        newer.await;

        let text = ctx.indexed_text().await;
        assert!(text.contains("LitresPerDay = 6"));
        assert!(!text.contains("LitresPerDay = 4"));
    });
}

#[test]
fn a_file_removed_from_the_index_while_the_walk_is_embedding_it_does_not_come_back() {
    greenhouse(|ctx| async move {
        ctx.index_project().await;
        ctx.put(WATER_REL, &water(4));
        let parked = ctx.embedder.park_on("LitresPerDay = 4");

        let walk = ctx.walk();
        parked.entered.await;
        // An undo removes the file the walk is embedding.
        ctx.remove(WATER_REL);
        let removal = {
            let (rag, path) = (ctx.rag.clone(), ctx.at(WATER_REL));
            start(async move { rag.remove_file(&path).await.map_err(|e| e.message) })
        };
        run_unless_waiting(&removal).await;
        parked.opened.settle(());
        walk.await.unwrap();
        removal.await.unwrap();

        assert_eq!(ctx.indexed_paths(), ctx.paths(&[TRAY_REL]));
        assert!(!ctx.indexed_text().await.contains("LitresPerDay"));
    });
}
