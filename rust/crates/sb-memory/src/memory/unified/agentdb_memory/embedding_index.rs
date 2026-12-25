//! The embedding side of the index: size changes, hybrid retrieval, health and re-embedding.

use std::rc::Rc;

use sb_contracts::memory::unified::unified_memory_interface::{HnswHealth, HybridOptions};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_log::log;
use sb_rt::{Task, start, yield_now};

use super::super::agentdb_retrieval::{Hit, VectorSource, retrieve_hybrid};
use super::super::agentdb_sqlite::thrown;
use super::super::agentdb_vector::{
    HasMarker, ReEmbedOptions, ReEmbedResult, SetMarker, count_entries_needing_re_embedding,
    index_provenance, re_embed_hash_entries, rebuild_hnsw_index,
};
use super::{AgentDbMemory, Config};

impl AgentDbMemory {
    pub(super) fn on_query_vector_mismatch(&self, source: VectorSource, dimensions: f64) {
        if source == VectorSource::Provider {
            self.adopt_embedding_size(dimensions);
            return;
        }
        if self.0.caller_vector_warned.replace(true) {
            return;
        }
        log!(
            Warn,
            "[AgentDBMemory] Ignoring caller-supplied query vectors that do not fit this memory's index; queries are embedded with the memory's own embedder",
            "dbPath" => self.0.sqlite.db_path.as_str(),
            "callerDimensions" => dimensions,
            "indexDimensions" => self.config().dimensions,
            "indexProvenance" => index_provenance(self.config())
        );
    }

    /// The provider answered at a size the index was not built for. Vectors of two sizes
    /// cannot share one index: adopt the new size and rebuild in the background.
    pub(super) fn adopt_embedding_size(&self, dimensions: f64) {
        if self.config().embedding_provider.is_none() || self.0.rebuild_in_progress.get() {
            return;
        }
        if !dimensions.is_finite()
            || dimensions.fract() != 0.0
            || dimensions <= 0.0
            || dimensions == self.config().dimensions
        {
            return;
        }
        log!(
            Warn,
            format!(
                "[AgentDBMemory] Embedding size changed from {} to {}; rebuilding the memory index for the new size",
                sb_js::number::number_to_string(self.config().dimensions),
                sb_js::number::number_to_string(dimensions)
            ),
            "dbPath" => self.0.sqlite.db_path.as_str(),
            "entries" => self.0.sqlite.entries.borrow().len() as f64
        );
        let mut config = self.config().clone();
        config.dimensions = dimensions;
        let _ = self.0.config.latest().next.set(Box::new(Config {
            value: config,
            next: Default::default(),
        }));

        let rebuild = start(rebuild_hnsw_index(Rc::new(self.clone())));
        let this = self.clone();
        let chain: Task<()> = Task::pending();
        *self.0.size_rebuild.borrow_mut() = Some(chain.clone());
        start(async move {
            if let Err(error) = rebuild.await {
                log!(
                    Error,
                    "[AgentDBMemory] Rebuilding the memory index for the new embedding size failed",
                    "dbPath" => this.0.sqlite.db_path.as_str(),
                    "error" => error.message.as_str()
                );
            }
            // `.catch(..)` settles, then `.finally(..)` runs.
            yield_now().await;
            *this.0.size_rebuild.borrow_mut() = None;
            // The promise of `.finally(..)` settles two ticks after its callback.
            yield_now().await;
            yield_now().await;
            chain.settle(());
        });
    }

    pub fn retrieve_hybrid(
        &self,
        query: &JsString,
        options: Option<HybridOptions>,
    ) -> LocalFuture<'static, Vec<Hit>> {
        let ctx = Rc::new(self.clone());
        let query = query.clone();
        Box::pin(async move {
            // The method returns the helper's promise: two more ticks.
            let found = start(retrieve_hybrid(ctx, query, options));
            yield_now().await;
            found.await
        })
    }

    pub fn get_index_health(&self) -> Result<HnswHealth, AppError> {
        let mut issues: Vec<JsString> = Vec::new();
        let stats = match self.store() {
            Some(store) => store.hnsw_stats()?,
            None => None,
        };
        let Some(stats) = stats else {
            issues.push("HNSW index not initialized".into());
            return Ok(HnswHealth {
                is_healthy: false,
                issues,
                fill_ratio: 0.0,
                average_connections: 0.0,
                fragmentation_ratio: 0.0,
            });
        };

        let sqlite = &self.0.sqlite;
        if sqlite.sqlite_init_failed.get() {
            issues.push("SQLite initialization failed — persistence unavailable".into());
        }
        // The in-memory fallback lets `initialize` succeed while every write is lost.
        if sqlite.sqlite_volatile.get() == Some(true) {
            issues.push(
                "memory.db could not be opened — running on in-memory SQLite, writes will not survive a restart"
                    .into(),
            );
        }
        if sqlite.sqlite_integrity_failed.get() == Some(true) {
            issues.push(
                "memory.db failed integrity_check and REINDEX did not repair it — rows may be unreadable or silently missing"
                    .into(),
            );
        }
        if stats.element_count == 0.0 && !sqlite.entries.borrow().is_empty() {
            issues.push("HNSW index empty but entries exist".into());
        }
        if stats.element_count > stats.max_elements * 0.9 {
            issues.push("HNSW index near capacity".into());
        }
        if stats.avg_search_time_ms > 10.0 {
            issues.push("Search latency above threshold (>10ms)".into());
        }

        Ok(HnswHealth {
            is_healthy: issues.is_empty(),
            issues,
            fill_ratio: stats.element_count / stats.max_elements,
            average_connections: self.config().hnsw_params.m,
            fragmentation_ratio: 0.0,
        })
    }

    /// Embeds again the rows the provider index cannot hold.
    pub async fn re_embed_hash_entries(
        &self,
        options: ReEmbedOptions,
    ) -> Result<ReEmbedResult, AppError> {
        let this = self.clone();
        let has: HasMarker = Box::new(move |key| {
            let found = this.has_migration_marker(key);
            Box::pin(async move { Ok(found.await) })
        });
        let this = self.clone();
        let set: SetMarker = Box::new(move |key, metadata| {
            let done = this.set_migration_marker(key, Some(metadata));
            Box::pin(async move {
                done.await;
                Ok(())
            })
        });
        // Shutdown ends a pass at its next batch, and a rebuild for a new size embeds every
        // row itself.
        let this = self.clone();
        let asked = options.should_stop.clone();
        let options = ReEmbedOptions {
            should_stop: Some(Rc::new(move || {
                this.0.shutting_down.get()
                    || this.0.rebuild_in_progress.get()
                    || asked.as_ref().is_some_and(|stop| stop())
            })),
            ..options
        };

        let pass = start(re_embed_hash_entries(
            Rc::new(self.clone()),
            has,
            set,
            options,
        ));
        let number = self.0.last_pass.get() + 1;
        self.0.last_pass.set(number);
        self.0
            .re_embed_passes
            .borrow_mut()
            .push((number, pass.clone()));
        let outcome = pass.await;
        self.0
            .re_embed_passes
            .borrow_mut()
            .retain(|(held, _)| *held != number);
        outcome
    }

    /// Rows the configured provider still has to embed again; text search serves them
    /// meanwhile.
    pub fn count_entries_awaiting_re_embed(&self) -> f64 {
        if self.config().embedding_provider.is_none()
            || !self.0.is_initialized.get()
            || self.0.shutting_down.get()
        {
            return 0.0;
        }
        count_entries_needing_re_embedding(self.config(), &self.0.sqlite.entries.borrow())
    }

    /// The error of a failed sweep as `String(error)` writes it.
    pub(super) fn thrown_text(error: &AppError) -> String {
        thrown(&error.name, &error.message)
    }
}
