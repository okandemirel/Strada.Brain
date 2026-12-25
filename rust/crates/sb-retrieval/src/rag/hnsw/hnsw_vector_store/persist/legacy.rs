//! The older format, `vectors.bin` (float32 rows) beside `chunks.json`.

use sb_js::JsString;
use sb_js::json::{Value, parse};
use sb_js::number::number_to_string;
use sb_log::{MetaValue, get_logger_safe};
use sb_rt::start;

use crate::rag::chunk_json::chunk_from_value;
use crate::rag::error::{StoreError, meta};
use crate::rag::fsx;
use crate::rag::hnsw::hnsw_vector_store::persist::sidecar::id_text;
use crate::rag::hnsw::hnsw_vector_store::{HnswVectorStore, config, logged};

fn falsy(value: &Value) -> bool {
    match value {
        Value::Undefined | Value::Null => true,
        Value::Bool(b) => !b,
        Value::Number(n) => *n == 0.0 || n.is_nan(),
        Value::String(s) => s.is_empty(),
        Value::Array(_) | Value::Object(_) => false,
    }
}

impl HnswVectorStore {
    /// Moves the older format into the index, keeping a copy of its files. `false` when there
    /// is nothing to move or it failed.
    pub async fn migrate_from_legacy(&self, legacy_path: &str) -> Result<bool, StoreError> {
        let legacy_path = legacy_path.to_owned();
        match self.migrate(&legacy_path).await {
            Ok(migrated) => Ok(migrated),
            Err(error) => {
                logged(get_logger_safe().error(
                    "[HNSWVectorStore] Migration failed",
                    meta([("error", error.meta_value())]),
                ))?;
                Ok(false)
            }
        }
    }

    async fn migrate(&self, legacy_path: &str) -> Result<bool, StoreError> {
        let chunks_path = fsx::join(&[legacy_path, "chunks.json"]);
        let vectors_path = fsx::join(&[legacy_path, "vectors.bin"]);
        if !fsx::exists(&chunks_path) || !fsx::exists(&vectors_path) {
            logged(get_logger_safe().warn("[HNSWVectorStore] Legacy files not found", None))?;
            return Ok(false);
        }

        logged(get_logger_safe().info(
            "[HNSWVectorStore] Starting migration from legacy format",
            None,
        ))?;

        let chunks_raw = fsx::read_text(&chunks_path)?;
        let chunks = parse(&chunks_raw)?;
        let vectors_bytes = fsx::read(&vectors_path)?;
        let vectors: Vec<f32> = vectors_bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();

        // `chunks.length`, which what is no list does not have.
        let (items, length): (Vec<Value>, f64) = match &chunks {
            Value::Array(items) => (items.clone(), items.len() as f64),
            // A string is read a UTF-16 unit at a time.
            Value::String(text) => {
                let units: Vec<Value> = text
                    .units()
                    .iter()
                    .map(|&u| Value::String(JsString::from_units(vec![u])))
                    .collect();
                let length = units.len() as f64;
                (units, length)
            }
            Value::Null => {
                return Err(StoreError::Type(
                    "Cannot read properties of null (reading 'length')".to_owned(),
                ));
            }
            _ => (Vec::new(), f64::NAN),
        };
        if length == 0.0 {
            logged(get_logger_safe().info("[HNSWVectorStore] No data to migrate", None))?;
            return Ok(false);
        }

        let max_elements = config::number(&self.0.state.borrow().config, "maxElements");
        let capacity = config::js_max(max_elements, length + 1000.0);
        let mut index = self.create_index();
        index.init_index(capacity);
        let dimensions = {
            let state = &mut *self.0.state.borrow_mut();
            state.index = Some(index);
            // The vectors and the copies the maps held are not cleared.
            state.chunks.clear();
            state.id_to_index.clear();
            state.index_to_id.clear();
            state.deleted.clear();
            state.next_index = Value::Number(0.0);
            config::number(&state.config, "dimensions")
        };

        for (i, item) in items.iter().enumerate() {
            if falsy(item) {
                continue;
            }
            let start_at = i as f64 * dimensions;
            let end_at = start_at + dimensions;
            if end_at > vectors.len() as f64 {
                logged(get_logger_safe().warn(
                    "[HNSWVectorStore] Vector data incomplete, skipping remaining entries",
                    None,
                ))?;
                break;
            }
            // `subarray` counts a negative end from the back and cuts fractions off.
            let at = |n: f64| {
                let len = vectors.len() as f64;
                let n = if n.is_nan() { 0.0 } else { n.trunc() };
                let n = if n < 0.0 { len + n } else { n };
                n.clamp(0.0, len) as usize
            };
            let row = vectors.get(at(start_at)..at(end_at)).unwrap_or_default();
            let vector: Vec<f64> = row.iter().map(|&v| f64::from(v)).collect();
            let id = id_text(item.as_object().and_then(|o| o.get("id")));
            self.add_legacy_entry(id, chunk_from_value(item), &vector)?;
        }

        let store = self.clone();
        start(async move { store.save_index(&store.0.store_path).await }).await?;

        let backup_dir = fsx::join(&[legacy_path, "legacy-backup"]);
        if !fsx::exists(&backup_dir) {
            fsx::make_dirs(&backup_dir)?;
        }
        let timestamp = number_to_string(sb_rt::date_now());
        fsx::write(
            &fsx::join(&[&backup_dir, &format!("chunks-{timestamp}.json")]),
            chunks_raw.as_bytes(),
        )?;
        fsx::write(
            &fsx::join(&[&backup_dir, &format!("vectors-{timestamp}.bin")]),
            &vectors_bytes,
        )?;

        fsx::remove(&chunks_path)?;
        fsx::remove(&vectors_path)?;

        logged(get_logger_safe().info(
            "[HNSWVectorStore] Migration complete",
            meta([
                ("migratedCount", MetaValue::from(self.count())),
                ("backupDir", backup_dir.as_str().into()),
            ]),
        ))?;
        Ok(true)
    }
}
