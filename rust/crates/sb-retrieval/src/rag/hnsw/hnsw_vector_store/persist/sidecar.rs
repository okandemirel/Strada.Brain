//! `metadata.json`, the index marker and the binary file of the vectors.

use sb_js::json::{Object, Value, parse, stringify};
use sb_js::number::number_to_string;
use sb_log::{MetaValue, get_logger_safe};
use sb_rt::{Task, start, yield_now};

use crate::rag::chunk_json::{chunk_from_value, chunk_to_value};
use crate::rag::error::{StoreError, meta};
use crate::rag::fsx;
use crate::rag::hnsw::hnsw_vector_store::catalog::quantization_module_loaded;
use crate::rag::hnsw::hnsw_vector_store::exact_index::EXACT_INDEX_FORMAT;
use crate::rag::hnsw::hnsw_vector_store::js_map::{JsMap, Label};
use crate::rag::hnsw::hnsw_vector_store::{HnswVectorStore, config, logged};
use crate::rag::hnsw::quantization::copy_length;

/// Not `vectors.bin`, which is the older format's and triggers its migration.
const VECTOR_SIDECAR_FILE: &str = "vectors.f64";
const VECTOR_SIDECAR_FORMAT: &str = "f64v1";
/// "SVF1".
const VECTOR_SIDECAR_MAGIC: u32 = 0x5356_4631;
/// Magic, dimensions, count.
const VECTOR_SIDECAR_HEADER_BYTES: usize = 12;

/// What `writeUInt32LE` takes: a fraction is cut off and NaN is 0.
fn uint32(value: f64) -> Result<u32, StoreError> {
    if value < 0.0 || value > f64::from(u32::MAX) {
        return Err(StoreError::Range(format!(
            "The value of \"value\" is out of range. It must be >= 0 and <= 4294967295. Received {}",
            number_to_string(value)
        )));
    }
    Ok(value as u32)
}

fn write_vector_sidecar(
    file: &str,
    vectors: &JsMap<Label, Vec<f64>>,
    dimensions: f64,
) -> Result<(), StoreError> {
    let mut buffer = Vec::new();
    buffer.extend(VECTOR_SIDECAR_MAGIC.to_le_bytes());
    buffer.extend(uint32(dimensions)?.to_le_bytes());
    buffer.extend(uint32(vectors.len() as f64)?.to_le_bytes());

    for (label, vector) in vectors.iter() {
        if vector.len() as f64 != dimensions {
            // A row of another width would shift every entry after it.
            return Err(StoreError::Failed(format!(
                "Vector for index {} has {} dimensions, expected {}",
                number_to_string(label.number()),
                vector.len(),
                number_to_string(dimensions)
            )));
        }
        buffer.extend(uint32(label.number())?.to_le_bytes());
        for &value in vector {
            buffer.extend(value.to_le_bytes());
        }
    }

    fsx::write(file, &buffer)
}

/// Nothing only when there is no file: one that does not parse fails, as an empty map would
/// make the next compaction discard the index.
fn read_vector_sidecar(
    file: &str,
    expected_dimensions: f64,
) -> Result<Option<JsMap<Label, Vec<f64>>>, StoreError> {
    if !fsx::exists(file) {
        return Ok(None);
    }
    let fail = |reason: String| {
        StoreError::Failed(format!(
            "HNSW vector sidecar at {file} is unusable ({reason}). Delete the index directory and reindex — continuing would load an empty vector map and the next compaction would discard the index."
        ))
    };

    let buffer = fsx::read(file)?;
    let word = |at: usize| {
        buffer
            .get(at..at + 4)
            .and_then(|b| b.try_into().ok())
            .map(u32::from_le_bytes)
    };
    let (Some(magic), Some(dimensions), Some(count)) = (word(0), word(4), word(8)) else {
        return Err(fail("shorter than its header".to_owned()));
    };
    if magic != VECTOR_SIDECAR_MAGIC {
        return Err(fail("bad magic".to_owned()));
    }
    if f64::from(dimensions) != expected_dimensions {
        return Err(fail(format!(
            "written for {dimensions} dimensions, store is configured for {}",
            number_to_string(expected_dimensions)
        )));
    }
    let entry_bytes = 4 + u128::from(dimensions) * 8;
    let expected = VECTOR_SIDECAR_HEADER_BYTES as u128 + u128::from(count) * entry_bytes;
    if buffer.len() as u128 != expected {
        return Err(fail(format!(
            "truncated: {} bytes, expected {}",
            buffer.len(),
            number_to_string(expected as f64)
        )));
    }

    let mut vectors = JsMap::default();
    let body = buffer
        .get(VECTOR_SIDECAR_HEADER_BYTES..)
        .unwrap_or_default();
    // The length check above bounds `entry_bytes` by the file's size whenever there is an entry.
    let entry_bytes = usize::try_from(entry_bytes).unwrap_or(usize::MAX);
    for entry in body.chunks_exact(entry_bytes) {
        let (head, values) = entry.split_at(4);
        let index = head.try_into().map(u32::from_le_bytes).unwrap_or_default();
        let vector = values
            .as_chunks::<8>()
            .0
            .iter()
            .map(|b| quiet(f64::from_le_bytes(*b)))
            .collect();
        vectors.set(Label::of(f64::from(index)), vector);
    }
    Ok(Some(vectors))
}

/// What an array of the original holds of a NaN: a signalling one is made quiet.
fn quiet(value: f64) -> f64 {
    if value.is_nan() {
        f64::from_bits(value.to_bits() | 0x0008_0000_0000_0000)
    } else {
        value
    }
}

/// `metadata.<key>`.
fn member<'a>(metadata: &'a Value, key: &str) -> Option<&'a Value> {
    metadata.as_object().and_then(|object| object.get(key))
}

fn not_iterable(value: &Value) -> StoreError {
    let what = match value {
        Value::Number(n) => format!("number {}", number_to_string(*n)),
        Value::Bool(b) => format!("boolean {b}"),
        _ => "object".to_owned(),
    };
    StoreError::Type(format!(
        "{what} is not iterable (cannot read property Symbol(Symbol.iterator))"
    ))
}

/// The items `new Map(value)` and `new Set(value)` go through.
fn iterate(value: Option<&Value>) -> Result<Vec<Value>, StoreError> {
    match value {
        None | Some(Value::Undefined | Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => Ok(items.clone()),
        Some(Value::String(text)) => Ok(char::decode_utf16(text.units().iter().copied())
            .map(|c| match c {
                Ok(c) => Value::String(c.to_string().as_str().into()),
                Err(lone) => {
                    Value::String(sb_js::JsString::from_units(vec![lone.unpaired_surrogate()]))
                }
            })
            .collect()),
        Some(other) => Err(not_iterable(other)),
    }
}

/// The `[key, value]` pairs of `new Map(value)`.
fn pairs(value: Option<&Value>) -> Result<Vec<(Value, Value)>, StoreError> {
    iterate(value)?
        .into_iter()
        .map(|item| match &item {
            Value::Array(pair) => Ok((
                pair.first().cloned().unwrap_or(Value::Undefined),
                pair.get(1).cloned().unwrap_or(Value::Undefined),
            )),
            Value::Object(object) => Ok((
                object.get("0").cloned().unwrap_or(Value::Undefined),
                object.get("1").cloned().unwrap_or(Value::Undefined),
            )),
            other => Err(StoreError::Type(format!(
                "Iterator value {} is not an entry object",
                match other {
                    Value::Number(n) => number_to_string(*n),
                    Value::String(s) => s.to_string_lossy(),
                    Value::Bool(b) => b.to_string(),
                    Value::Null => "null".to_owned(),
                    _ => "undefined".to_owned(),
                }
            ))),
        })
        .collect()
}

fn label(value: &Value) -> Label {
    match value {
        Value::Null => Label::NULL,
        value => Label::of(config::js_number(Some(value))),
    }
}

pub(super) fn id_text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.to_string_lossy(),
        Some(Value::Number(n)) => number_to_string(*n),
        Some(Value::Null) => NULL_ID.to_owned(),
        _ => NO_ID.to_owned(),
    }
}

/// The id `null`, as the files hold [`NO_ID`].
const NULL_ID: &str = "\u{0}null";

/// The id of a chunk that named none: written as `null`, and searched as its label.
pub(in crate::rag::hnsw::hnsw_vector_store) const NO_ID: &str = "\u{0}none";

/// `id ?? other` takes the other.
pub(in crate::rag::hnsw::hnsw_vector_store) fn nullish(id: &str) -> bool {
    id == NO_ID || id == NULL_ID
}

/// An id that is truthy.
pub(in crate::rag::hnsw::hnsw_vector_store) fn names(id: &str) -> bool {
    !id.is_empty() && !nullish(id)
}

fn id_value(id: &str) -> Value {
    if nullish(id) {
        Value::Null
    } else {
        Value::String(id.into())
    }
}

fn numbers(value: &Value) -> Vec<f64> {
    match value {
        Value::Array(items) => items.iter().map(|v| config::js_number(Some(v))).collect(),
        _ => Vec::new(),
    }
}

fn pair(key: Value, value: Value) -> Value {
    Value::Array(vec![key, value])
}

impl HnswVectorStore {
    /// Writes the index, after any rebuild and save before it and once no batch is half done.
    pub async fn save_index(&self, path: &str) -> Result<(), StoreError> {
        {
            let state = self.0.state.borrow();
            if !state.initialized || state.index.is_none() {
                return Ok(());
            }
        }
        let path = path.to_owned();
        self.wait_for_index().await;

        let draining = self.clone();
        let drained = start(async move { draining.drain_writes().await });
        let store = self.clone();
        // `drained.then(() => this.writeIndexFiles(path))`: a promise returned from `then`
        // takes a turn to be followed.
        let save = start(async move {
            drained.await;
            let writing = start(async move { store.write_index_files(&path).await });
            yield_now().await;
            writing.await
        });
        let settled: Task<()> = Task::pending();
        let (waited, settle) = (save.clone(), settled.clone());
        start(async move {
            let _ = waited.await;
            settle.settle(());
        });
        self.0.state.borrow_mut().save_in_flight = Some(settled);
        let saved = save.await;
        self.0.state.borrow_mut().save_in_flight = None;
        saved
    }

    async fn write_index_files(&self, path: &str) -> Result<(), StoreError> {
        if self.0.state.borrow().index.is_none() {
            return Ok(());
        }
        if !fsx::exists(path) {
            fsx::make_dirs(path)?;
        }

        let index_path = fsx::join(&[path, "hnsw.index"]);
        let marked = match self.0.state.borrow().index.as_ref() {
            Some(index) => index.write_index(&index_path),
            None => Ok(()),
        };
        yield_now().await;
        #[cfg(any(test, feature = "test-hooks"))]
        {
            let hold = self.0.state.borrow().write_hold.clone();
            if let Some(hold) = hold {
                hold().await;
            }
        }
        marked?;

        let state = self.0.state.borrow();
        let mut metadata = Object::new();
        metadata.insert("config", Value::Object(state.config.clone()));
        metadata.insert("nextIndex", state.next_index.clone());
        let entries = |values: Vec<Value>| Value::Array(values);
        metadata.insert(
            "chunks",
            entries(
                state
                    .chunks
                    .iter()
                    .map(|(l, c)| pair(Value::Number(l.number()), chunk_to_value(c)))
                    .collect(),
            ),
        );
        metadata.insert(
            "idToIndex",
            entries(
                state
                    .id_to_index
                    .iter()
                    .map(|(id, &i)| pair(id_value(id), Value::Number(i)))
                    .collect(),
            ),
        );
        metadata.insert(
            "indexToId",
            entries(
                state
                    .index_to_id
                    .iter()
                    .map(|(l, id)| pair(Value::Number(l.number()), id_value(id)))
                    .collect(),
            ),
        );
        metadata.insert(
            "deletedIndices",
            entries(
                state
                    .deleted
                    .iter()
                    .map(|(l, ())| Value::Number(l.number()))
                    .collect(),
            ),
        );
        // The vectors are in the file beside this one.
        metadata.insert("vectorsByIndex", Value::Array(Vec::new()));
        metadata.insert("vectorsFormat", Value::String(VECTOR_SIDECAR_FORMAT.into()));
        metadata.insert("indexFormat", Value::String(EXACT_INDEX_FORMAT.into()));

        write_vector_sidecar(
            &fsx::join(&[path, VECTOR_SIDECAR_FILE]),
            &state.vectors_by_index,
            config::number(&state.config, "dimensions"),
        )?;

        let metadata = stringify(&Value::Object(metadata))?;
        fsx::write(&fsx::join(&[path, "metadata.json"]), metadata.as_bytes())
    }

    /// Reads the files of `path` into the store.
    pub async fn load_index(&self, path: &str) -> Result<(), StoreError> {
        if self.0.state.borrow().index.is_none() {
            return Err(StoreError::Failed("HNSW index not initialized".to_owned()));
        }

        let index_path = fsx::join(&[path, "hnsw.index"]);
        let metadata_path = fsx::join(&[path, "metadata.json"]);
        if !fsx::exists(&index_path) || !fsx::exists(&metadata_path) {
            return Err(StoreError::Failed("Index files not found".to_owned()));
        }

        let metadata = parse(&fsx::read_text(&metadata_path)?)?;
        if matches!(metadata, Value::Null) {
            return Err(StoreError::Type(
                "Cannot read properties of null (reading 'config')".to_owned(),
            ));
        }
        let at_runtime = self.0.state.borrow().config.clone();
        let stored = member(&metadata, "config")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        // An index read at another width would answer with garbage.
        let stored_dimensions = config::number(&stored, "dimensions");
        let dimensions = at_runtime.get("dimensions").cloned().unwrap_or_default();
        if stored_dimensions.is_finite()
            && !matches!(dimensions, Value::Number(n) if n == stored_dimensions)
        {
            return Err(StoreError::Failed(format!(
                "HNSW index at {path} was built for {} dimensions, store is configured for {}",
                number_to_string(stored_dimensions),
                config::shown(&at_runtime, "dimensions")
            )));
        }
        let stored_max = match stored.get("maxElements") {
            None | Some(Value::Null | Value::Undefined) => 0.0,
            value => config::js_number(value),
        };
        let max_elements = config::js_max(config::number(&at_runtime, "maxElements"), stored_max);
        let mut merged = stored;
        config::spread(&mut merged, &at_runtime);
        merged.insert("dimensions", dimensions);
        merged.insert("maxElements", Value::Number(max_elements));

        {
            let state = &mut *self.0.state.borrow_mut();
            state.config = merged;
            state.next_index = member(&metadata, "nextIndex")
                .cloned()
                .unwrap_or(Value::Undefined);
            let mut chunks = JsMap::default();
            for (key, value) in pairs(member(&metadata, "chunks"))? {
                chunks.set(label(&key), chunk_from_value(&value));
            }
            state.chunks = chunks;
            let mut id_to_index = JsMap::default();
            for (key, value) in pairs(member(&metadata, "idToIndex"))? {
                id_to_index.set(id_text(Some(&key)), config::js_number(Some(&value)));
            }
            state.id_to_index = id_to_index;
            let mut index_to_id = JsMap::default();
            for (key, value) in pairs(member(&metadata, "indexToId"))? {
                index_to_id.set(label(&key), id_text(Some(&value)));
            }
            state.index_to_id = index_to_id;

            // The vectors an older version wrote inline are read when there is no file.
            let sidecar = read_vector_sidecar(
                &fsx::join(&[path, VECTOR_SIDECAR_FILE]),
                config::number(&state.config, "dimensions"),
            )?;
            state.vectors_by_index = match sidecar {
                Some(vectors) => vectors,
                None => {
                    let mut vectors = JsMap::default();
                    for (key, value) in pairs(member(&metadata, "vectorsByIndex"))? {
                        vectors.set(label(&key), numbers(&value));
                    }
                    vectors
                }
            };

            if let Some(deleted) = member(&metadata, "deletedIndices").filter(|v| truthy(v)) {
                let mut set = JsMap::default();
                for value in iterate(Some(deleted))? {
                    set.set(label(&value), ());
                }
                state.deleted = set;
            }
        }

        state_of_copies(self).await?;

        // `hnsw.index` holds no vectors this index can read: it is built from them.
        let index = self.create_index();
        {
            let state = &mut *self.0.state.borrow_mut();
            let max_elements = config::number(&state.config, "maxElements");
            let capacity =
                config::js_max(config::js_max(max_elements, state.chunks.len() as f64), 1.0);
            let index = state.index.insert(index);
            index.init_index(capacity);
            for (l, vector) in state.vectors_by_index.iter() {
                if state.chunks.contains(l) && !state.deleted.contains(l) {
                    index.add_point(vector, l.number())?;
                }
            }
        }

        let (stale, next_index, max_elements) = {
            let state = self.0.state.borrow();
            (
                state.chunks.len() == 0 && config::js_number(Some(&state.next_index)) > 0.0,
                state.next_index.clone(),
                config::number(&state.config, "maxElements"),
            )
        };
        if stale {
            logged(get_logger_safe().warn(
                "[HNSWVectorStore] Loaded stale empty index metadata, recreating empty index",
                meta([
                    ("nextIndex", MetaValue::from(next_index)),
                    ("maxElements", MetaValue::from(max_elements)),
                ]),
            ))?;
            self.recreate_index(max_elements);
        }

        let max_elements = config::number(&self.0.state.borrow().config, "maxElements");
        logged(get_logger_safe().info(
            "[HNSWVectorStore] Loaded index from disk",
            meta([
                ("elements", MetaValue::from(self.count())),
                ("maxElements", MetaValue::from(max_elements)),
            ]),
        ))
    }
}

/// The copies the statistics count: one for each live vector, re-derived on every load.
async fn state_of_copies(store: &HnswVectorStore) -> Result<(), StoreError> {
    store.0.state.borrow_mut().quantized = JsMap::default();
    let Some(kind) = store.quantizing() else {
        return Ok(());
    };
    let live = {
        let state = store.0.state.borrow();
        state
            .vectors_by_index
            .iter()
            .filter(|(l, _)| state.chunks.contains(l) && !state.deleted.contains(l))
            .map(|(l, v)| (*l, v.len()))
            .collect::<Vec<_>>()
    };
    if live.is_empty() {
        return Ok(());
    }
    quantization_module_loaded().await;
    let state = &mut *store.0.state.borrow_mut();
    for (label, length) in live {
        let length =
            copy_length(&kind, length).map_err(|message| StoreError::Failed(message.to_owned()))?;
        state.quantized.set(label, length);
    }
    Ok(())
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Undefined | Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}
