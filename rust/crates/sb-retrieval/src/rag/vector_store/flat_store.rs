//! `FileVectorStore`: the chunks as a list, their vectors in one float32 row each.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::rag::traits::IVectorStore;
use sb_contracts::rag::types::{
    Chunk, DistanceMetric, IndexedFile, VectorEntry, VectorSearchHit, collect_indexed_files,
};
use sb_js::json::{Value, parse};
use sb_log::{Logger, MetaValue, get_logger};
use sb_rt::common::atomic_file::move_aside_corrupt_file_sync;
use sb_rt::yield_now;

use super::flush_scheduler::FlushScheduler;
use super::simmath::batch_cosine_similarity;
use super::store_files::{
    CHUNKS_FILE, MANIFEST_FILE, VECTORS_FILE, assert_consistent_pair, write_store,
};
use crate::rag::chunk_json::{chunk_from_value, chunk_to_value};
use crate::rag::error::{StoreError, meta};
use crate::rag::fsx;

fn logger() -> Result<&'static Logger, StoreError> {
    get_logger().map_err(|error| StoreError::Failed(error.to_string()))
}

/// A `Set` of ids: the order they were first added in.
#[derive(Default)]
struct IdSet(Vec<String>);

impl IdSet {
    fn add(&mut self, id: &str) {
        if !self.0.iter().any(|held| held == id) {
            self.0.push(id.to_owned());
        }
    }

    fn delete(&mut self, id: &str) {
        self.0.retain(|held| held != id);
    }
}

#[derive(Default)]
struct State {
    chunks: Vec<Chunk>,
    vectors: Vec<f32>,
    /// Chunk id to position in `chunks` and `vectors`.
    id_index: HashMap<String, usize>,
    /// File path to the ids of its chunks.
    file_index: HashMap<String, IdSet>,
}

struct Inner {
    store_path: String,
    dimensions: f64,
    state: RefCell<State>,
    flush: FlushScheduler,
}

/// A handle; clones are one store.
#[derive(Clone)]
pub struct FileVectorStore(Rc<Inner>);

/// `new Float32Array(length)`.
fn zeros(length: f64) -> Result<Vec<f32>, StoreError> {
    if length.is_nan() {
        return Ok(Vec::new());
    }
    let whole = length.trunc();
    if whole != length || length < 0.0 || length > f64::from(u32::MAX) {
        return Err(StoreError::Range(format!(
            "Invalid typed array length: {}",
            sb_js::number::number_to_string(length)
        )));
    }
    Ok(vec![0.0; whole as usize])
}

fn out_of_bounds() -> StoreError {
    StoreError::Range("offset is out of bounds".to_owned())
}

impl Inner {
    /// Where row `idx` starts and ends, cut to what there is, as `subarray` cuts.
    fn row_bounds(&self, idx: usize, len: usize) -> (usize, usize) {
        let at = |row: usize| (row as f64 * self.dimensions).clamp(0.0, len as f64) as usize;
        let start = at(idx);
        (start, at(idx + 1).max(start))
    }

    /// `vectors.set(vector, idx * dimensions)`.
    fn set_vector(
        &self,
        vectors: &mut [f32],
        idx: usize,
        vector: &[f64],
    ) -> Result<(), StoreError> {
        let offset = (idx as f64 * self.dimensions).trunc();
        let offset = if offset.is_nan() { 0.0 } else { offset };
        if offset < 0.0 || offset + vector.len() as f64 > vectors.len() as f64 {
            return Err(out_of_bounds());
        }
        for (slot, &value) in vectors.iter_mut().skip(offset as usize).zip(vector) {
            *slot = value as f32;
        }
        Ok(())
    }

    fn upsert_batch(&self, entries: &[VectorEntry]) -> Result<(), StoreError> {
        let state = &mut *self.state.borrow_mut();
        let (updates, inserts): (Vec<&VectorEntry>, Vec<&VectorEntry>) = entries
            .iter()
            .partition(|entry| state.id_index.contains_key(&entry.id));

        for entry in updates {
            let Some(&idx) = state.id_index.get(&entry.id) else {
                continue;
            };
            let Some(slot) = state.chunks.get_mut(idx) else {
                return Err(StoreError::Type(
                    "Cannot read properties of undefined (reading 'filePath')".to_owned(),
                ));
            };
            let old_path = std::mem::replace(slot, entry.chunk.clone()).base.file_path;
            self.set_vector(&mut state.vectors, idx, &entry.vector)?;
            if old_path != entry.chunk.base.file_path {
                if let Some(set) = state.file_index.get_mut(&old_path) {
                    set.delete(&entry.id);
                }
                add_to_file_index(state, &entry.chunk.base.file_path, &entry.id);
            }
        }

        if !inserts.is_empty() {
            let old_count = state.chunks.len();
            let new_count = old_count + inserts.len();
            let mut grown = zeros(new_count as f64 * self.dimensions)?;
            if state.vectors.len() > grown.len() {
                return Err(out_of_bounds());
            }
            for (slot, &value) in grown.iter_mut().zip(&state.vectors) {
                *slot = value;
            }
            state.vectors = grown;

            for (i, entry) in inserts.into_iter().enumerate() {
                let idx = old_count + i;
                state.chunks.push(entry.chunk.clone());
                self.set_vector(&mut state.vectors, idx, &entry.vector)?;
                state.id_index.insert(entry.id.clone(), idx);
                add_to_file_index(state, &entry.chunk.base.file_path, &entry.id);
            }
        }
        Ok(())
    }

    fn remove(&self, ids: &[String]) -> Result<(), StoreError> {
        let state = &mut *self.state.borrow_mut();
        let to_remove: HashSet<&str> = ids.iter().map(String::as_str).collect();
        // As many rows as there are chunks less the ids asked for, found or not.
        let keep = state.chunks.len().saturating_sub(to_remove.len());
        let mut keep_vectors = zeros(keep as f64 * self.dimensions)?;
        let mut keep_chunks = Vec::new();
        let mut new_id_index = HashMap::new();

        for (i, chunk) in state.chunks.iter().enumerate() {
            if to_remove.contains(chunk.base.id.as_str()) {
                if let Some(set) = state.file_index.get_mut(&chunk.base.file_path) {
                    set.delete(&chunk.base.id);
                }
                continue;
            }
            let write = keep_chunks.len();
            keep_chunks.push(chunk.clone());
            let (from, to) = self.row_bounds(i, state.vectors.len());
            let row = state.vectors.get(from..to).unwrap_or_default();
            let offset = (write as f64 * self.dimensions).trunc() as usize;
            keep_vectors
                .get_mut(offset..offset.saturating_add(row.len()))
                .ok_or_else(out_of_bounds)?
                .copy_from_slice(row);
            new_id_index.insert(chunk.base.id.clone(), write);
        }

        state.chunks = keep_chunks;
        state.vectors = keep_vectors;
        state.id_index = new_id_index;
        Ok(())
    }

    fn flush(&self) -> Result<(), StoreError> {
        let written = {
            let state = self.state.borrow();
            let chunks = Value::Array(state.chunks.iter().map(chunk_to_value).collect());
            write_store(
                &self.store_path,
                &chunks,
                state.chunks.len(),
                &state.vectors,
                self.dimensions,
            )
            .and_then(|()| {
                self.flush.dirty.set(false);
                logger()?.debug(
                    "[FileVectorStore] Flushed to disk",
                    meta([
                        ("storePath", self.store_path.as_str().into()),
                        ("count", MetaValue::from(state.chunks.len() as f64)),
                    ]),
                )?;
                Ok(())
            })
        };
        if let Err(error) = written {
            logger()?.error(
                "[FileVectorStore] Failed to flush to disk",
                meta([
                    ("storePath", self.store_path.as_str().into()),
                    ("err", error.meta_value()),
                ]),
            )?;
        }
        Ok(())
    }

    fn load(&self, chunks_path: &str, vectors_path: &str) -> Result<usize, StoreError> {
        let chunks_bytes = fsx::read(chunks_path)?;
        let vectors_bytes = fsx::read(vectors_path)?;
        let chunks = parse(&String::from_utf8_lossy(&chunks_bytes))?;
        assert_consistent_pair(
            &self.store_path,
            &chunks,
            &chunks_bytes,
            &vectors_bytes,
            self.dimensions,
        )?;
        let Value::Array(items) = &chunks else {
            return Ok(0);
        };
        let mut state = State {
            chunks: items.iter().map(chunk_from_value).collect(),
            vectors: vectors_bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .collect(),
            ..State::default()
        };
        for (i, item) in items.iter().enumerate() {
            if matches!(item, Value::Null) {
                return Err(StoreError::Type(
                    "Cannot read properties of null (reading 'id')".to_owned(),
                ));
            }
            let Some(chunk) = state.chunks.get(i) else {
                continue;
            };
            let (id, path) = (chunk.base.id.clone(), chunk.base.file_path.clone());
            state.id_index.insert(id.clone(), i);
            add_to_file_index(&mut state, &path, &id);
        }
        let count = state.chunks.len();
        *self.state.borrow_mut() = state;
        Ok(count)
    }
}

fn add_to_file_index(state: &mut State, file_path: &str, id: &str) {
    state
        .file_index
        .entry(file_path.to_owned())
        .or_default()
        .add(id);
}

impl FileVectorStore {
    pub fn new(store_path: &str, dimensions: f64) -> Self {
        FileVectorStore(Rc::new(Inner {
            store_path: store_path.to_owned(),
            dimensions,
            state: RefCell::default(),
            flush: FlushScheduler::default(),
        }))
    }

    pub fn store_path(&self) -> &str {
        &self.0.store_path
    }

    /// Creates the folder, or loads what is in it. Files that do not fit together are moved
    /// aside and the store starts empty.
    pub fn initialize(&self) -> Result<(), StoreError> {
        let store_path = self.0.store_path.as_str();
        if !fsx::exists(store_path) {
            fsx::make_dirs(store_path)?;
            logger()?.info(
                "[FileVectorStore] Created store directory",
                meta([("storePath", store_path.into())]),
            )?;
            return Ok(());
        }

        let chunks_path = fsx::join(&[store_path, CHUNKS_FILE]);
        let vectors_path = fsx::join(&[store_path, VECTORS_FILE]);
        if !fsx::exists(&chunks_path) || !fsx::exists(&vectors_path) {
            logger()?.info(
                "[FileVectorStore] No existing data found, starting empty",
                meta([("storePath", store_path.into())]),
            )?;
            return Ok(());
        }

        let loaded = self.0.load(&chunks_path, &vectors_path).and_then(|count| {
            logger()?.info(
                "[FileVectorStore] Loaded from disk",
                meta([
                    ("storePath", store_path.into()),
                    ("count", MetaValue::from(count as f64)),
                ]),
            )?;
            Ok(())
        });
        if let Err(error) = loaded {
            // The files are kept for a look rather than overwritten by the next save.
            let manifest_path = fsx::join(&[store_path, MANIFEST_FILE]);
            let mut preserved = Vec::new();
            for path in [&chunks_path, &vectors_path, &manifest_path] {
                if !fsx::exists(path) {
                    continue;
                }
                preserved.push(MetaValue::from(
                    move_aside_corrupt_file_sync(path)?
                        .unwrap_or_else(|| format!("{path} (could not be moved aside)")),
                ));
            }
            logger()?.error(
                "[FileVectorStore] Stored index is unusable, starting empty",
                meta([
                    ("storePath", store_path.into()),
                    ("error", error.to_string().as_str().into()),
                    ("preserved", MetaValue::Array(preserved)),
                ]),
            )?;
            *self.0.state.borrow_mut() = State::default();
        }
        Ok(())
    }

    pub fn shutdown(&self) -> Result<(), StoreError> {
        self.0.flush.cancel();
        if self.0.flush.dirty.get() {
            self.0.flush()?;
        }
        Ok(())
    }

    fn mark_dirty(&self) {
        let inner = self.0.clone();
        self.0.flush.mark_dirty(move || {
            inner.flush.fired();
            // Only a missing logger gets out of `flush`.
            if let Err(error) = inner.flush() {
                sb_rt::uncaught(sb_rt::Thrown(error.to_string()));
            }
        });
    }

    /// Adds or updates, a thousand entries at a time.
    pub async fn upsert(&self, entries: Vec<VectorEntry>) -> Result<(), StoreError> {
        if entries.is_empty() {
            return Ok(());
        }
        for batch in entries.chunks(1000) {
            let done = self.0.upsert_batch(batch);
            yield_now().await;
            done?;
        }
        self.mark_dirty();
        Ok(())
    }

    /// Fails with `offset is out of bounds` where the rows to keep do not fit, as when an id
    /// is not held.
    pub fn remove(&self, ids: Vec<String>) -> Result<(), StoreError> {
        if ids.is_empty() {
            return Ok(());
        }
        self.0.remove(&ids)?;
        self.mark_dirty();
        Ok(())
    }

    pub async fn remove_by_file(&self, file_path: &str) -> Result<(), StoreError> {
        let ids = self.get_file_chunk_ids(file_path);
        if ids.is_empty() {
            return Ok(());
        }
        let done = self.remove(ids);
        yield_now().await;
        done
    }

    /// The exact scan of every vector.
    pub fn search(
        &self,
        query_vector: &[f64],
        top_k: f64,
    ) -> Result<Vec<VectorSearchHit>, StoreError> {
        let state = self.0.state.borrow();
        let n = state.chunks.len();
        if n == 0 || top_k <= 0.0 {
            return Ok(Vec::new());
        }
        let query: Vec<f32> = query_vector.iter().map(|&v| v as f32).collect();
        let rows = (0..n).map(|i| {
            let (from, to) = self.0.row_bounds(i, state.vectors.len());
            state.vectors.get(from..to).unwrap_or_default()
        });
        Ok(batch_cosine_similarity(&query, rows, top_k)
            .into_iter()
            .filter_map(|hit| {
                state.chunks.get(hit.idx).map(|chunk| VectorSearchHit {
                    id: chunk.base.id.clone(),
                    chunk: chunk.clone(),
                    score: hit.score,
                    distance_metric: Some(DistanceMetric::Cosine),
                })
            })
            .collect())
    }

    pub fn count(&self) -> f64 {
        self.0.state.borrow().chunks.len() as f64
    }

    pub fn has(&self, id: &str) -> bool {
        self.0.state.borrow().id_index.contains_key(id)
    }

    pub fn list_indexed_files(&self) -> Vec<IndexedFile> {
        collect_indexed_files(self.0.state.borrow().chunks.iter().map(|c| &c.base))
    }

    pub fn get_file_chunk_ids(&self, file_path: &str) -> Vec<String> {
        self.0
            .state
            .borrow()
            .file_index
            .get(file_path)
            .map(|set| set.0.clone())
            .unwrap_or_default()
    }
}

#[async_trait::async_trait(?Send)]
impl IVectorStore for FileVectorStore {
    async fn initialize(&self) -> Result<(), AppError> {
        Ok(FileVectorStore::initialize(self)?)
    }

    async fn shutdown(&self) -> Result<(), AppError> {
        Ok(FileVectorStore::shutdown(self)?)
    }

    async fn upsert(&self, entries: Vec<VectorEntry>) -> Result<(), AppError> {
        Ok(FileVectorStore::upsert(self, entries).await?)
    }

    async fn remove(&self, ids: Vec<String>) -> Result<(), AppError> {
        Ok(FileVectorStore::remove(self, ids)?)
    }

    async fn remove_by_file(&self, file_path: &str) -> Result<(), AppError> {
        Ok(FileVectorStore::remove_by_file(self, file_path).await?)
    }

    async fn search(
        &self,
        query_vector: &[f64],
        top_k: f64,
    ) -> Result<Vec<VectorSearchHit>, AppError> {
        Ok(FileVectorStore::search(self, query_vector, top_k)?)
    }

    fn count(&self) -> Result<f64, AppError> {
        Ok(FileVectorStore::count(self))
    }

    fn has(&self, id: &str) -> Result<bool, AppError> {
        Ok(FileVectorStore::has(self, id))
    }

    fn get_file_chunk_ids(&self, file_path: &str) -> Result<Vec<String>, AppError> {
        Ok(FileVectorStore::get_file_chunk_ids(self, file_path))
    }

    fn list_indexed_files(&self) -> Option<Result<Vec<IndexedFile>, AppError>> {
        Some(Ok(FileVectorStore::list_indexed_files(self)))
    }
}
