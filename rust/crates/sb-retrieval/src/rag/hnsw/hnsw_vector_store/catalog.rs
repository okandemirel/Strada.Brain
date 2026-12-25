//! What goes into the store and what is read of it.

use sb_contracts::rag::types::{Chunk, IndexedFile, VectorEntry, collect_indexed_files};
use sb_js::json::{Object, Value};
use sb_js::number::number_to_string;
use sb_log::{MetaValue, get_logger_safe};
use sb_rt::{set_immediate, start, yield_now};

use super::exact_index::ExactVectorIndex;
use super::js_map::{JsMap, Label};
use super::persist::sidecar::names;
use super::{HnswVectorStore, config, logged};
use crate::rag::error::{StoreError, meta};
use crate::rag::hnsw::quantization::{QuantizationType, copy_length};

/// Entries added between two turns of the event loop during a build.
const HNSW_YIELD_EVERY: usize = 128;

#[derive(Clone, Debug, PartialEq)]
pub struct QuantizationStats {
    pub kind: QuantizationType,
    pub compression_ratio: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HnswStats {
    pub element_count: f64,
    pub max_elements: f64,
    pub config: Object,
    pub avg_search_time_ms: f64,
    pub total_searches: f64,
    pub memory_usage_bytes: f64,
    pub quantization: Option<QuantizationStats>,
}

fn not_initialized() -> StoreError {
    StoreError::Failed("HNSWVectorStore not initialized".to_owned())
}

/// Counts a write until it is dropped.
struct Writing<'a>(&'a HnswVectorStore);

impl<'a> Writing<'a> {
    fn of(store: &'a HnswVectorStore) -> Self {
        store.0.state.borrow_mut().writes_in_flight += 1;
        Writing(store)
    }
}

impl Drop for Writing<'_> {
    fn drop(&mut self) {
        let mut state = self.0.0.state.borrow_mut();
        state.writes_in_flight = state.writes_in_flight.saturating_sub(1);
    }
}

impl HnswVectorStore {
    /// `while (this.rebuildInFlight || this.saveInFlight) await ...`.
    pub(super) async fn wait_for_index(&self) {
        loop {
            let running = {
                let state = self.0.state.borrow();
                state
                    .rebuild_in_flight
                    .clone()
                    .or_else(|| state.save_in_flight.clone())
            };
            match running {
                Some(task) => task.await,
                None => break,
            }
        }
    }

    fn ready(&self) -> bool {
        let state = self.0.state.borrow();
        state.initialized && state.index.is_some()
    }

    /// Adds entries, or replaces those whose id is held.
    pub async fn upsert(&self, entries: Vec<VectorEntry>) -> Result<(), StoreError> {
        if !self.ready() {
            return Err(not_initialized());
        }
        if entries.is_empty() {
            return Ok(());
        }
        self.wait_for_index().await;

        let _writing = Writing::of(self);
        let store = self.clone();
        start(async move { store.apply_upsert(entries).await }).await
    }

    async fn apply_upsert(&self, entries: Vec<VectorEntry>) -> Result<(), StoreError> {
        if self.0.state.borrow().index.is_none() {
            return Err(StoreError::Failed("HNSW index not initialized".to_owned()));
        }

        let (updates, inserts): (Vec<VectorEntry>, Vec<VectorEntry>) = {
            let state = self.0.state.borrow();
            entries
                .into_iter()
                .partition(|entry| state.id_to_index.contains(&entry.id))
        };
        let (updated, inserted) = (updates.len(), inserts.len());

        for entry in updates {
            let old = self.0.state.borrow().id_to_index.get(&entry.id).copied();
            // An id an earlier update of this call dropped is `undefined` there.
            self.drop_index(old.unwrap_or(f64::NAN))?;
            self.add_entry(&entry)?;
            let index = config::js_number(Some(&self.0.state.borrow().next_index)) - 1.0;
            if let Some(kind) = self.quantizing() {
                // Where the original loads its quantizer.
                quantization_module_loaded().await;
                let length = copy_length(&kind, entry.vector.len())
                    .map_err(|message| StoreError::Failed(message.to_owned()))?;
                self.0
                    .state
                    .borrow_mut()
                    .quantized
                    .set(Label::of(index), length);
            }
        }

        if !inserts.is_empty() {
            let store = self.clone();
            start(async move { store.insert_entries(inserts).await }).await?;
        }

        logged(get_logger_safe().debug(
            "[HNSWVectorStore] Upsert complete",
            meta([
                ("inserted", MetaValue::from(inserted as f64)),
                ("updated", MetaValue::from(updated as f64)),
                ("total", MetaValue::from(self.count())),
            ]),
        ))
    }

    /// Takes the next index and puts the entry there.
    fn add_entry(&self, entry: &VectorEntry) -> Result<(), StoreError> {
        let vector = {
            let state = self.0.state.borrow();
            super::search::normalize_vector(&state.config, &entry.vector)
        };
        self.add_point(entry.id.clone(), entry.chunk.clone(), vector)
    }

    fn add_point(&self, id: String, chunk: Chunk, vector: Vec<f64>) -> Result<(), StoreError> {
        let state = &mut *self.0.state.borrow_mut();
        let index = config::js_number(Some(&state.next_index));
        state.next_index = Value::Number(index + 1.0);
        let Some(exact) = state.index.as_mut() else {
            return Err(StoreError::Type(
                "Cannot read properties of null (reading 'addPoint')".to_owned(),
            ));
        };
        exact.add_point(&vector, index)?;
        let label = Label::of(index);
        state.chunks.set(label, chunk);
        state.id_to_index.set(id.clone(), index);
        state.index_to_id.set(label, id);
        state.vectors_by_index.set(label, vector);
        Ok(())
    }

    /// One row of the older format; a repeated id was appended there, and the last is kept.
    pub(super) fn add_legacy_entry(
        &self,
        id: String,
        chunk: Chunk,
        vector: &[f64],
    ) -> Result<(), StoreError> {
        let vector = super::search::normalize_vector(&self.0.state.borrow().config, vector);
        let previous = self.0.state.borrow().id_to_index.get(&id).copied();
        if let Some(previous) = previous {
            self.drop_index(previous)?;
        }
        self.add_point(id, chunk, vector)
    }

    /// Adds in a batch, giving the event loop a turn between slices.
    pub async fn upsert_batch(&self, entries: Vec<VectorEntry>) -> Result<(), StoreError> {
        self.wait_for_index().await;
        let store = self.clone();
        start(async move { store.insert_entries(entries).await }).await
    }

    /// `upsertBatch` without waiting for a rebuild, which itself adds through here.
    pub(super) async fn insert_entries(&self, entries: Vec<VectorEntry>) -> Result<(), StoreError> {
        {
            let state = self.0.state.borrow();
            if state.index.is_none() {
                return Err(StoreError::Failed("HNSW index not initialized".to_owned()));
            }
            if entries.is_empty() {
                return Ok(());
            }
            let needed = plus(&state.next_index, entries.len());
            if config::js_number(Some(&needed)) > config::number(&state.config, "maxElements") {
                return Err(StoreError::Failed(format!(
                    "Index capacity exceeded: {} > {}",
                    js_text(&needed),
                    config::shown(&state.config, "maxElements"),
                )));
            }
        }

        {
            let _writing = Writing::of(self);
            for (i, entry) in entries.iter().enumerate() {
                // An id already held, from before this batch or earlier in it, is remapped:
                // unless its old point goes now, nothing can name it to remove it.
                let previous = self.0.state.borrow().id_to_index.get(&entry.id).copied();
                if let Some(previous) = previous {
                    self.drop_index(previous)?;
                }
                self.add_entry(entry)?;
                if (i + 1) % HNSW_YIELD_EVERY == 0 && i + 1 < entries.len() {
                    set_immediate().await;
                }
            }
        }

        if let Some(kind) = self.quantizing() {
            quantization_module_loaded().await;
            let lengths: Vec<usize> = entries
                .iter()
                .map(|entry| copy_length(&kind, entry.vector.len()))
                .collect::<Result<_, _>>()
                .map_err(|message| StoreError::Failed(message.to_owned()))?;
            let state = &mut *self.0.state.borrow_mut();
            let first = config::js_number(Some(&state.next_index)) - entries.len() as f64;
            for (i, length) in lengths.into_iter().enumerate() {
                let label = Label::of(first + i as f64);
                // A later entry of this batch with the same id already retired it.
                if state.chunks.contains(&label) {
                    state.quantized.set(label, length);
                }
            }
        }
        Ok(())
    }

    /// The quantization asked for, unless it is "none".
    pub(super) fn quantizing(&self) -> Option<QuantizationType> {
        config::quantization(&self.0.state.borrow().config)
            .filter(|kind| *kind != QuantizationType::None)
    }

    /// Replaces the whole index with the entries.
    pub async fn replace_all(&self, entries: Vec<VectorEntry>) -> Result<(), StoreError> {
        if !self.0.state.borrow().initialized {
            return Err(not_initialized());
        }
        self.wait_for_index().await;

        let max_elements = config::number(&self.0.state.borrow().config, "maxElements");
        self.recreate_index(config::js_max(max_elements, entries.len().max(1) as f64));
        if !entries.is_empty() {
            let store = self.clone();
            start(async move { store.insert_entries(entries).await }).await?;
        }
        Ok(())
    }

    pub async fn remove(&self, ids: Vec<String>) -> Result<(), StoreError> {
        if !self.ready() {
            return Ok(());
        }
        self.wait_for_index().await;

        for id in &ids {
            let index = self.0.state.borrow().id_to_index.get(id).copied();
            if let Some(index) = index {
                self.drop_index(index)?;
            }
        }

        self.schedule_compaction_if_needed()?;
        logged(get_logger_safe().debug(
            "[HNSWVectorStore] Removed entries",
            meta([("count", MetaValue::from(ids.len() as f64))]),
        ))
    }

    pub async fn remove_by_file(&self, file_path: &str) -> Result<(), StoreError> {
        if !self.ready() {
            return Ok(());
        }
        let file_path = file_path.to_owned();
        self.wait_for_index().await;

        // By index, not by id: an index saved by an older version can hold several points
        // under one id.
        let held: Vec<f64> = self
            .0
            .state
            .borrow()
            .chunks
            .iter()
            .filter(|(_, chunk)| chunk.base.file_path == file_path)
            .map(|(label, _)| label.number())
            .collect();
        for &index in &held {
            self.drop_index(index)?;
        }

        self.schedule_compaction_if_needed()?;
        logged(get_logger_safe().debug(
            "[HNSWVectorStore] Removed entries",
            meta([("count", MetaValue::from(held.len() as f64))]),
        ))
    }

    pub fn count(&self) -> f64 {
        self.0.state.borrow().chunks.len() as f64
    }

    /// Size of the vectors this index holds.
    pub fn dimensions(&self) -> f64 {
        config::number(&self.0.state.borrow().config, "dimensions")
    }

    /// Discards every vector and restarts, empty, at `dimensions`: for an owner whose embedder
    /// changed size. The caller serializes this with its other writes.
    pub fn reset_dimensions(&self, dimensions: f64) -> Result<(), StoreError> {
        if !self.ready() {
            return Err(not_initialized());
        }
        if !dimensions.is_finite() || dimensions.fract() != 0.0 || dimensions <= 0.0 {
            return Err(StoreError::Failed(format!(
                "Invalid vector dimensions: {}",
                number_to_string(dimensions)
            )));
        }
        let (from, discarded, max_elements) = {
            let state = self.0.state.borrow();
            if state.writes_in_flight > 0 {
                return Err(StoreError::Failed(
                    "HNSWVectorStore cannot reset its dimensions while a write is in flight"
                        .to_owned(),
                ));
            }
            (
                state.config.get("dimensions").cloned().unwrap_or_default(),
                state.chunks.len() as f64,
                config::number(&state.config, "maxElements"),
            )
        };
        logged(get_logger_safe().info(
            "[HNSWVectorStore] Resetting index for a new vector size",
            meta([
                ("from", MetaValue::Data(from)),
                ("to", MetaValue::from(dimensions)),
                ("discarded", MetaValue::from(discarded)),
                ("path", self.0.store_path.as_str().into()),
            ]),
        ))?;
        self.0
            .state
            .borrow_mut()
            .config
            .insert("dimensions", Value::Number(dimensions));
        self.recreate_index(max_elements);
        self.0.state.borrow_mut().warned_query_dimensions = None;
        Ok(())
    }

    pub fn has(&self, id: &str) -> bool {
        self.0.state.borrow().id_to_index.contains(&id.to_owned())
    }

    pub fn list_indexed_files(&self) -> Vec<IndexedFile> {
        collect_indexed_files(self.0.state.borrow().chunks.iter().map(|(_, c)| &c.base))
    }

    pub fn get_file_chunk_ids(&self, file_path: &str) -> Vec<String> {
        let state = self.0.state.borrow();
        state
            .chunks
            .iter()
            .filter(|(_, chunk)| chunk.base.file_path == file_path)
            .filter_map(|(label, _)| state.index_to_id.get(label))
            .filter(|id| names(id))
            .cloned()
            .collect()
    }

    pub fn get_hnsw_stats(&self) -> Result<HnswStats, StoreError> {
        let memory_usage_bytes = self.get_memory_usage()?;
        let state = self.0.state.borrow();
        let searches = state.search_times.len();
        let avg_search_time_ms = if searches > 0 {
            state.search_times.iter().sum::<f64>() / searches as f64
        } else {
            0.0
        };
        let quantization = config::quantization(&state.config).map(|kind| {
            let original =
                state.chunks.len() as f64 * config::number(&state.config, "dimensions") * 4.0;
            let compressed: f64 = state.quantized.iter().map(|(_, &n)| n as f64).sum();
            QuantizationStats {
                kind,
                compression_ratio: if compressed > 0.0 {
                    original / compressed
                } else {
                    1.0
                },
            }
        });
        Ok(HnswStats {
            element_count: state.chunks.len() as f64,
            max_elements: config::number(&state.config, "maxElements"),
            config: state.config.clone(),
            avg_search_time_ms,
            total_searches: searches as f64,
            memory_usage_bytes,
            quantization,
        })
    }

    /// A new, empty index of the configured space and size.
    pub(super) fn create_index(&self) -> ExactVectorIndex {
        let state = self.0.state.borrow();
        ExactVectorIndex::new(
            &config::space_name(&state.config),
            config::number(&state.config, "dimensions"),
        )
    }

    pub(super) fn recreate_index(&self, required_capacity: f64) {
        let capacity = config::js_max(required_capacity, 1.0);
        self.0
            .state
            .borrow_mut()
            .config
            .insert("maxElements", Value::Number(capacity));
        let mut index = self.create_index();
        index.init_index(capacity);

        let state = &mut *self.0.state.borrow_mut();
        state.index = Some(index);
        state.chunks = JsMap::default();
        state.id_to_index = JsMap::default();
        state.index_to_id = JsMap::default();
        state.deleted = JsMap::default();
        state.vectors_by_index = JsMap::default();
        state.quantized = JsMap::default();
        state.next_index = Value::Number(0.0);
    }
}

/// `String(value)`.
fn js_text(value: &Value) -> String {
    match value {
        Value::Undefined => "undefined".to_owned(),
        Value::Null => "null".to_owned(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => number_to_string(*n),
        Value::String(s) => s.to_string_lossy(),
        Value::Array(items) => items
            .iter()
            .map(|item| match item {
                Value::Undefined | Value::Null => String::new(),
                item => js_text(item),
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".to_owned(),
    }
}

/// `value + count`: a value that is no primitive number is joined as text.
fn plus(value: &Value, count: usize) -> Value {
    match value {
        Value::String(_) | Value::Array(_) | Value::Object(_) => {
            Value::String(format!("{}{count}", js_text(value)).as_str().into())
        }
        value => Value::Number(config::js_number(Some(value)) + count as f64),
    }
}

/// Where the original awaits `import("./quantization.js")`: an already loaded module resumes
/// after 7 microtasks.
pub(super) async fn quantization_module_loaded() {
    for _ in 0..7 {
        yield_now().await;
    }
}
