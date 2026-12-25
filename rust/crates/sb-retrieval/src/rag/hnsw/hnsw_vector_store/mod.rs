//! `rag/hnsw/hnsw-vector-store.ts`. The index is the exact one: there is no `hnswlib`, so it is
//! always there, and files an `hnswlib` index wrote are rebuilt from their vectors.

mod catalog;
mod compaction;
mod config;
mod exact_index;
mod js_map;
mod persist;
mod search;
mod writer;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::rag::traits::IVectorStore;
use sb_contracts::rag::types::{Chunk, IndexedFile, VectorEntry, VectorSearchHit};
use sb_js::json::{Object, Value};

use crate::rag::chunk_json::length_of;
use sb_log::{MetaValue, get_logger_safe};
use sb_rt::{Task, start};

use self::exact_index::ExactVectorIndex;
use self::js_map::{JsMap, Label};
use crate::rag::error::{StoreError, meta};
use crate::rag::fsx;

pub use self::catalog::{HnswStats, QuantizationStats};
pub use self::config::default_hnsw_config;
pub use self::writer::HnswWriteSerializer;

/// Always: the index is this crate's own.
pub fn is_hnsw_available() -> bool {
    true
}

/// What a failing logger call throws.
fn logged(result: Result<(), sb_js::JsError>) -> Result<(), StoreError> {
    Ok(result?)
}

/// What a test makes the save wait for once `hnsw.index` is written.
#[cfg(any(test, feature = "test-hooks"))]
pub type IndexWriteHold = Rc<dyn Fn() -> sb_contracts::LocalFuture<'static, ()>>;

struct State {
    #[cfg(any(test, feature = "test-hooks"))]
    write_hold: Option<IndexWriteHold>,
    config: Object,
    index: Option<ExactVectorIndex>,
    chunks: JsMap<Label, Chunk>,
    id_to_index: JsMap<String, f64>,
    index_to_id: JsMap<Label, String>,
    /// Whatever `metadata.json` held until the next add makes it a number.
    next_index: Value,
    search_times: VecDeque<f64>,
    vectors_by_index: JsMap<Label, Vec<f64>>,
    /// Batches now changing the maps; a batch waits between slices.
    writes_in_flight: u32,
    /// The length of the copy the original would hold for a point; the statistics count it.
    quantized: JsMap<Label, usize>,
    initialized: bool,
    deleted: JsMap<Label, ()>,
    write_serializer: Option<Rc<dyn HnswWriteSerializer>>,
    rebuild_scheduled: bool,
    /// The rebuild now re-adding the index; public writes wait it out.
    rebuild_in_flight: Option<Task<()>>,
    /// The save now writing the files; rebuilds and public writes wait it out.
    save_in_flight: Option<Task<()>>,
    /// "<query>:<index>" of the last size mismatch logged.
    warned_query_dimensions: Option<String>,
}

struct Inner {
    store_path: String,
    state: RefCell<State>,
}

/// A handle; clones are one store.
#[derive(Clone)]
pub struct HnswVectorStore(Rc<Inner>);

impl HnswVectorStore {
    /// `config` holds what the caller sets of `HNSWConfig`.
    pub fn new(store_path: &str, overrides: &Object) -> Self {
        let mut config = default_hnsw_config();
        config::spread(&mut config, overrides);
        HnswVectorStore(Rc::new(Inner {
            store_path: store_path.to_owned(),
            state: RefCell::new(State {
                #[cfg(any(test, feature = "test-hooks"))]
                write_hold: None,
                config,
                index: None,
                chunks: JsMap::default(),
                id_to_index: JsMap::default(),
                index_to_id: JsMap::default(),
                next_index: Value::Number(0.0),
                search_times: VecDeque::new(),
                vectors_by_index: JsMap::default(),
                writes_in_flight: 0,
                quantized: JsMap::default(),
                initialized: false,
                deleted: JsMap::default(),
                write_serializer: None,
                rebuild_scheduled: false,
                rebuild_in_flight: None,
                save_in_flight: None,
                warned_query_dimensions: None,
            }),
        }))
    }

    /// Holds every later save open between `hnsw.index` and the rest of the files.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn hold_index_writes(&self, hold: IndexWriteHold) {
        self.0.state.borrow_mut().write_hold = Some(hold);
    }

    /// Loads the index in the folder, migrates the older format there, or starts empty.
    pub async fn initialize(&self) -> Result<(), StoreError> {
        if self.0.state.borrow().initialized {
            return Ok(());
        }
        match self.open_store().await {
            Ok(()) => {
                self.0.state.borrow_mut().initialized = true;
                Ok(())
            }
            Err(error) => {
                logged(get_logger_safe().error(
                    "[HNSWVectorStore] Failed to initialize",
                    meta([("error", error.meta_value())]),
                ))?;
                Err(StoreError::Failed(format!(
                    "HNSW initialization failed: {}: {error}",
                    error.name()
                )))
            }
        }
    }

    async fn open_store(&self) -> Result<(), StoreError> {
        let store_path = self.0.store_path.as_str();
        if !fsx::exists(store_path) {
            fsx::make_dirs(store_path)?;
        }
        {
            let mut state = self.0.state.borrow_mut();
            let space = config::space_name(&state.config);
            let dimensions = config::number(&state.config, "dimensions");
            state.index = Some(ExactVectorIndex::new(&space, dimensions));
        }

        let index_path = fsx::join(&[store_path, "hnsw.index"]);
        let metadata_path = fsx::join(&[store_path, "metadata.json"]);
        if fsx::exists(&index_path) && fsx::exists(&metadata_path) {
            let store = self.clone();
            start(async move { store.load_index(&store.0.store_path).await }).await?;
            logged(get_logger_safe().info(
                "[HNSWVectorStore] Loaded existing index",
                meta([
                    ("elements", MetaValue::from(self.count())),
                    ("path", store_path.into()),
                ]),
            ))?;
            return Ok(());
        }

        let legacy_vectors = fsx::join(&[store_path, "vectors.bin"]);
        let legacy_chunks = fsx::join(&[store_path, "chunks.json"]);
        if fsx::exists(&legacy_vectors) && fsx::exists(&legacy_chunks) {
            logged(
                get_logger_safe().info("[HNSWVectorStore] Found legacy format, migrating...", None),
            )?;
            let store = self.clone();
            start(async move { store.migrate_from_legacy(&store.0.store_path).await }).await?;
            return Ok(());
        }

        let max_elements = config::number(&self.0.state.borrow().config, "maxElements");
        self.recreate_index(max_elements);
        let found = {
            let state = self.0.state.borrow();
            ["dimensions", "maxElements", "M"].map(|key| {
                let value = state.config.get(key).cloned().unwrap_or_default();
                (key, MetaValue::Data(value))
            })
        };
        logged(get_logger_safe().info("[HNSWVectorStore] Initialized new index", meta(found)))?;
        Ok(())
    }

    /// Forgets everything held, without touching the files.
    pub fn clear(&self) {
        let state = &mut *self.0.state.borrow_mut();
        state.chunks.clear();
        state.id_to_index.clear();
        state.index_to_id.clear();
        state.deleted.clear();
        state.vectors_by_index.clear();
        state.quantized.clear();
        state.next_index = Value::Number(0.0);
        state.search_times.clear();
        state.index = None;
        state.initialized = false;
    }

    /// An estimate of the bytes held.
    pub fn get_memory_usage(&self) -> Result<f64, StoreError> {
        let state = self.0.state.borrow();
        let size = state.chunks.len() as f64;
        let mut usage = 0.0;
        usage += size * config::number(&state.config, "dimensions") * 4.0;
        usage += size * config::number(&state.config, "M") * 2.0 * 4.0;
        for (_, chunk) in state.chunks.iter() {
            usage += length_of(chunk, "content")? * 2.0;
            usage += length_of(chunk, "filePath")? * 2.0;
            usage += 200.0;
        }
        for (_, &length) in state.quantized.iter() {
            usage += length as f64;
        }
        Ok(usage)
    }
}

/// `createHNSWVectorStore`: a store, initialized.
pub async fn create_hnsw_vector_store(
    store_path: &str,
    config: &Object,
) -> Result<HnswVectorStore, StoreError> {
    let store = HnswVectorStore::new(store_path, config);
    let opening = store.clone();
    start(async move { opening.initialize().await }).await?;
    Ok(store)
}

/// `IHNSWVectorStore`.
#[async_trait::async_trait(?Send)]
pub trait IHnswVectorStore: IVectorStore {
    fn get_hnsw_stats(&self) -> Result<HnswStats, AppError>;
    async fn upsert_batch(&self, entries: Vec<VectorEntry>) -> Result<(), AppError>;
    async fn replace_all(&self, entries: Vec<VectorEntry>) -> Result<(), AppError>;
    fn get_memory_usage(&self) -> Result<f64, AppError>;
    async fn save_index(&self, path: &str) -> Result<(), AppError>;
    async fn load_index(&self, path: &str) -> Result<(), AppError>;
    async fn migrate_from_legacy(&self, legacy_path: &str) -> Result<bool, AppError>;
}

#[async_trait::async_trait(?Send)]
impl IHnswVectorStore for HnswVectorStore {
    fn get_hnsw_stats(&self) -> Result<HnswStats, AppError> {
        Ok(HnswVectorStore::get_hnsw_stats(self)?)
    }

    async fn upsert_batch(&self, entries: Vec<VectorEntry>) -> Result<(), AppError> {
        Ok(HnswVectorStore::upsert_batch(self, entries).await?)
    }

    async fn replace_all(&self, entries: Vec<VectorEntry>) -> Result<(), AppError> {
        Ok(HnswVectorStore::replace_all(self, entries).await?)
    }

    fn get_memory_usage(&self) -> Result<f64, AppError> {
        Ok(HnswVectorStore::get_memory_usage(self)?)
    }

    async fn save_index(&self, path: &str) -> Result<(), AppError> {
        Ok(HnswVectorStore::save_index(self, path).await?)
    }

    async fn load_index(&self, path: &str) -> Result<(), AppError> {
        Ok(HnswVectorStore::load_index(self, path).await?)
    }

    async fn migrate_from_legacy(&self, legacy_path: &str) -> Result<bool, AppError> {
        Ok(HnswVectorStore::migrate_from_legacy(self, legacy_path).await?)
    }
}

#[async_trait::async_trait(?Send)]
impl IVectorStore for HnswVectorStore {
    async fn initialize(&self) -> Result<(), AppError> {
        Ok(HnswVectorStore::initialize(self).await?)
    }

    async fn shutdown(&self) -> Result<(), AppError> {
        Ok(HnswVectorStore::shutdown(self).await?)
    }

    async fn upsert(&self, entries: Vec<VectorEntry>) -> Result<(), AppError> {
        Ok(HnswVectorStore::upsert(self, entries).await?)
    }

    async fn remove(&self, ids: Vec<String>) -> Result<(), AppError> {
        Ok(HnswVectorStore::remove(self, ids).await?)
    }

    async fn remove_by_file(&self, file_path: &str) -> Result<(), AppError> {
        Ok(HnswVectorStore::remove_by_file(self, file_path).await?)
    }

    async fn search(
        &self,
        query_vector: &[f64],
        top_k: f64,
    ) -> Result<Vec<VectorSearchHit>, AppError> {
        Ok(HnswVectorStore::search(self, query_vector, top_k)?)
    }

    fn count(&self) -> Result<f64, AppError> {
        Ok(HnswVectorStore::count(self))
    }

    fn has(&self, id: &str) -> Result<bool, AppError> {
        Ok(HnswVectorStore::has(self, id))
    }

    fn get_file_chunk_ids(&self, file_path: &str) -> Result<Vec<String>, AppError> {
        Ok(HnswVectorStore::get_file_chunk_ids(self, file_path))
    }

    fn list_indexed_files(&self) -> Option<Result<Vec<IndexedFile>, AppError>> {
        Some(Ok(HnswVectorStore::list_indexed_files(self)))
    }
}
