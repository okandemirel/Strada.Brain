//! Reading the entries: tiers, the index rebuild, loading, saving and migration markers.

use std::cell::RefCell;
use std::future::{Ready, ready};
use std::rc::Rc;

use sb_contracts::memory::unified::unified_memory_interface::MemoryTier;
use sb_contracts::rag::types::VectorEntry;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_js::sort_by;
use sb_log::log;
use sb_rt::memory::unified::hnsw_write_mutex::HnswWriteMutex;
use sb_rt::start;
use sb_sqlite::Handle;

use super::super::agentdb_retrieval::{slice_to, terms_of};
use super::super::agentdb_sqlite::{
    EntryRef, RowError, SharedEntries, db_thrown, default_provenance, entry_from_row, entry_ref,
    has_tier, importance_score, persist_entry, provenance_of, save_all_entries, thrown,
};
use super::super::agentdb_vector::{
    MemoryVectorStore, can_enter_index, embed_entry, index_provenance, infer_provenance,
    vector_entry_of,
};
use super::super::kind_name;
use super::super::memory_store::{AgentStore, as_vector_store};
use super::AgentDbMemory;
use crate::memory::text_index::TextIndex;

/// What the consolidation engine works on.
pub struct ConsolidationInternals {
    pub sqlite_db: Option<Handle>,
    pub entries: SharedEntries,
    pub hnsw_store: Option<Rc<dyn MemoryVectorStore>>,
    pub hnsw_write_mutex: Rc<HnswWriteMutex>,
    /// The engine mirrors its changes of the map here.
    pub text_index: Rc<RefCell<TextIndex>>,
}

/// The vectors of a set of entries that may enter the index, and how many may not.
struct Indexable {
    vectors: Vec<VectorEntry>,
    wrong_size: usize,
    foreign: usize,
}

impl AgentDbMemory {
    /// `with_missing` lets an entry that has no vector through, with an empty one.
    fn indexable(
        &self,
        entries: &[EntryRef],
        vectors: Vec<VectorEntry>,
        with_missing: bool,
    ) -> Indexable {
        let dimensions = self.config().dimensions;
        let mut out = Indexable {
            vectors,
            wrong_size: 0,
            foreign: 0,
        };
        for entry in entries {
            let (embedding, provenance) = {
                let held = entry.borrow();
                (held.base.embedding.clone(), provenance_of(&held))
            };
            let Some(embedding) = embedding else {
                if with_missing {
                    let vector = vector_entry_of(&entry.borrow(), Vec::new());
                    out.vectors.push(vector);
                }
                continue;
            };
            if embedding.len() as f64 != dimensions {
                out.wrong_size += 1;
                continue;
            }
            let provenance = provenance
                .as_ref()
                .and_then(Value::as_str)
                .map(JsString::to_string_lossy);
            if !can_enter_index(self.config(), Some(&embedding), provenance.as_deref()) {
                out.foreign += 1;
                continue;
            }
            out.vectors
                .push(vector_entry_of(&entry.borrow(), embedding));
        }
        out
    }

    fn replace_all(
        &self,
        store: Rc<dyn AgentStore>,
        vectors: Vec<VectorEntry>,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        let mutex = self.0.write_mutex.clone();
        Box::pin(async move { mutex.with_lock(move || store.replace_all(vectors)).await })
    }

    /// Rebuilds the index from the map. `pending` vectors belong to entries that are not in
    /// the map yet.
    pub async fn rebuild_index(&self, pending: Vec<VectorEntry>) -> Result<(), AppError> {
        let Some(store) = self.store() else {
            return Ok(());
        };
        log!(
            Info,
            "[AgentDBMemory] Rebuilding HNSW index",
            "pending" => pending.len() as f64
        );

        let entries = self.0.sqlite.entries.borrow().values();
        // An entry with no vector at all goes to the store too, which stops at it.
        let found = self.indexable(&entries, pending, true);
        if found.wrong_size > 0 {
            log!(
                Warn,
                format!(
                    "[AgentDB] Skipped {} entries with mismatched embedding dimensions (expected {})",
                    found.wrong_size,
                    sb_js::number::number_to_string(self.config().dimensions)
                )
            );
        }
        if found.foreign > 0 {
            log!(
                Warn,
                format!(
                    "[AgentDB] Kept {} entries out of the HNSW index — embedding provenance differs from {}",
                    found.foreign,
                    index_provenance(self.config())
                )
            );
        }

        let count = found.vectors.len();
        start(self.replace_all(store, found.vectors))
            .await
            .map_err(|error| {
                if error.message.starts_with("Invalid vector size: 0 ") {
                    AppError {
                        name: "TypeError".to_owned(),
                        ..AppError::new("Cannot read properties of null (reading 'reduce')")
                    }
                } else {
                    error
                }
            })?;

        log!(
            Info,
            "[AgentDBMemory] Index rebuild complete",
            "count" => count as f64
        );
        Ok(())
    }

    pub fn get_consolidation_internals(&self) -> ConsolidationInternals {
        ConsolidationInternals {
            sqlite_db: self.0.sqlite.connection(),
            entries: self.0.sqlite.entries.clone(),
            hnsw_store: self.store().map(as_vector_store),
            hnsw_write_mutex: self.0.write_mutex.clone(),
            text_index: self.0.text_index.clone(),
        }
    }

    /// The entries of a tier, most important first.
    pub fn get_by_tier(&self, tier: MemoryTier, limit: Option<f64>) -> Ready<Vec<EntryRef>> {
        let mut entries: Vec<EntryRef> = self
            .0
            .sqlite
            .entries
            .borrow()
            .values()
            .into_iter()
            .filter(|e| has_tier(&e.borrow(), &tier))
            .collect();
        sort_by(&mut entries, |a, b| {
            importance_score(&b.borrow()) - importance_score(&a.borrow())
        });
        ready(slice_to(entries, limit))
    }

    /// Loads every row, embedding the ones that have no vector, and builds the index.
    pub(super) async fn load_entries(&self) {
        if self.0.sqlite.connection().is_none() {
            return;
        }
        if let Err(error) = self.load_rows().await {
            log!(
                Error,
                "[AgentDBMemory] Failed to load entries from SQLite",
                "error" => thrown(&error.name, &error.message)
            );
        }
    }

    async fn load_rows(&self) -> Result<(), AppError> {
        let Some((handle, sql)) = self.0.sqlite.statement("getAllMemories") else {
            return Ok(());
        };
        let rows = self
            .0
            .sqlite
            .db
            .with(&handle, move |c| sb_sqlite::all(c, sql, &[]))
            .map_err(|e| AppError {
                name: e.name().to_owned(),
                ..AppError::new(e.message())
            })?;

        let mut loaded = 0.0;
        let mut skipped = 0.0;
        for row in &rows {
            let failed = |error: String| {
                log!(
                    Error,
                    "[AgentDBMemory] Failed to load entry",
                    "id" => row.get("id").cloned().unwrap_or_default(),
                    "error" => error
                );
            };
            let mut entry = match entry_from_row(row) {
                Ok(entry) => entry,
                Err(error) => {
                    failed(match &error {
                        RowError::Json(e) => thrown(kind_name(e.kind), &e.message),
                        RowError::NullValue => thrown("TypeError", &error.to_string()),
                    });
                    skipped += 1.0;
                    continue;
                }
            };
            // Rows written before provenance existed are classified by shape.
            let inferred = infer_provenance(entry.base.embedding.as_deref());
            default_provenance(&mut entry, inferred);
            let embedding_missing = entry.base.embedding.is_none();
            let id = entry.base.id.clone();
            let entry = entry_ref(entry);
            self.0.sqlite.entries.borrow_mut().set(&id, entry.clone());

            if embedding_missing {
                match start(embed_entry(self.config().clone(), entry.clone())).await {
                    Ok(embedded) => {
                        {
                            let mut held = entry.borrow_mut();
                            held.base.embedding = Some(embedded.embedding);
                            held.base.read_from.remove("embeddingProvenance");
                            held.state.embedding_provenance = Some(embedded.provenance);
                        }
                        if persist_entry(&self.0.sqlite, &entry).is_err() {
                            skipped += 1.0;
                        }
                    }
                    // Without a vector the text search still finds it.
                    Err(_) => skipped += 1.0,
                }
            }

            let terms = terms_of(&entry.borrow());
            match terms {
                Ok(terms) => {
                    self.0.text_index.borrow_mut().add_document(&terms);
                    loaded += 1.0;
                }
                Err(error) => {
                    failed(thrown(&error.name, &error.message));
                    skipped += 1.0;
                }
            }
        }

        if let Some(store) = self.store() {
            let entries = self.0.sqlite.entries.borrow().values();
            let found = self.indexable(&entries, Vec::new(), false);
            if found.wrong_size > 0 {
                log!(
                    Warn,
                    format!(
                        "[AgentDB] Skipped {} entries with mismatched embedding dimensions (expected {}). These entries remain in SQLite and will be re-embedded when an embedding provider is available.",
                        found.wrong_size,
                        sb_js::number::number_to_string(self.config().dimensions)
                    )
                );
            }
            if found.foreign > 0 {
                log!(
                    Warn,
                    format!(
                        "[AgentDB] Kept {} entries out of the HNSW index — embedding provenance differs from {}; re-embedding needed (text path still serves them)",
                        found.foreign,
                        index_provenance(self.config())
                    )
                );
            }
            let count = found.vectors.len();
            start(self.replace_all(store, found.vectors)).await?;
            log!(
                Info,
                "[AgentDBMemory] Rebuilt HNSW index from SQLite",
                "count" => count as f64
            );
        }

        log!(
            Info,
            "[AgentDBMemory] Loaded entries from SQLite",
            "loaded" => loaded,
            "skipped" => skipped
        );
        Ok(())
    }

    pub(super) fn save_entries(&self) {
        save_all_entries(&self.0.sqlite);
    }

    /// Whether a migration marker exists.
    pub fn has_migration_marker(&self, key: &str) -> Ready<bool> {
        let Some((handle, sql)) = self.0.sqlite.statement("getMigrationMarker") else {
            return ready(false);
        };
        let params = [Value::from(key)];
        let row = self
            .0
            .sqlite
            .db
            .with(&handle, move |c| sb_sqlite::get(c, sql, &params));
        ready(match row {
            Ok(row) => row.is_some(),
            Err(error) => {
                log!(
                    Warn,
                    "[AgentDB] Failed to check migration marker",
                    "key" => key,
                    "error" => db_thrown(&error)
                );
                false
            }
        })
    }

    /// Records when a migration was completed.
    pub fn set_migration_marker(&self, key: &str, metadata: Option<Object>) -> Ready<()> {
        let Some((handle, sql)) = self.0.sqlite.statement("setMigrationMarker") else {
            return ready(());
        };
        let now = sb_rt::date_now();
        let metadata = metadata.map(|m| json::stringify(&Value::Object(m)));
        let written = match metadata.transpose() {
            Ok(metadata) => {
                let params = [
                    Value::from(key),
                    Value::Number(now),
                    metadata.map_or(Value::Null, Value::from),
                ];
                self.0
                    .sqlite
                    .db
                    .with(&handle, move |c| sb_sqlite::run(c, sql, &params).map(drop))
                    .map_err(|e| db_thrown(&e))
            }
            Err(error) => Err(thrown(kind_name(error.kind), &error.message)),
        };
        if let Err(error) = written {
            log!(
                Warn,
                "[AgentDB] Failed to set migration marker",
                "key" => key,
                "error" => error
            );
        }
        ready(())
    }
}
