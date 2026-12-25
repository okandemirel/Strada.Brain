//! Deletion and the rebuild that takes the deleted points out.

use sb_contracts::rag::types::VectorEntry;
use sb_log::{MetaValue, get_logger_safe};
use sb_rt::{Task, set_immediate, start};

use super::js_map::Label;
use super::persist::sidecar::{NO_ID, names};
use super::{HnswVectorStore, config, logged};
use crate::rag::error::{StoreError, meta};

impl HnswVectorStore {
    /// Marks one point deleted and forgets it in every map.
    pub(super) fn drop_index(&self, index: f64) -> Result<(), StoreError> {
        let state = &mut *self.0.state.borrow_mut();
        let Some(exact) = state.index.as_mut() else {
            return Err(StoreError::Type(
                "Cannot read properties of null (reading 'markDelete')".to_owned(),
            ));
        };
        exact.mark_delete(index);
        let label = Label::of(index);
        state.deleted.set(label, ());
        state.chunks.delete(&label);
        state.vectors_by_index.delete(&label);
        state.quantized.delete(&label);
        let id = state.index_to_id.get(&label).cloned();
        state.index_to_id.delete(&label);
        // An id that is undefined keeps its place in the map.
        if let Some(id) = id
            && id != NO_ID
            && state.id_to_index.get(&id) == Some(&index)
        {
            state.id_to_index.delete(&id);
        }
        Ok(())
    }

    /// Past 30 % deleted, one background rebuild is scheduled.
    pub(super) fn schedule_compaction_if_needed(&self) -> Result<(), StoreError> {
        let (deleted, total, scheduled) = {
            let state = self.0.state.borrow();
            let deleted = state.deleted.len();
            (
                deleted,
                state.chunks.len() + deleted,
                state.rebuild_scheduled,
            )
        };
        if total == 0 || deleted as f64 / total as f64 <= 0.3 || scheduled {
            return Ok(());
        }
        logged(get_logger_safe().info(
            "[HNSWVectorStore] Deleted ratio exceeded threshold, scheduling compaction",
            meta([
                ("deleted", MetaValue::from(deleted as f64)),
                ("total", MetaValue::from(total as f64)),
            ]),
        ))?;
        self.0.state.borrow_mut().rebuild_scheduled = true;

        let store = self.clone();
        let run_compaction = move || async move {
            let rebuilding = store.clone();
            let rebuilt = start(async move { rebuilding.rebuild_index().await }).await;
            if let Err(error) = rebuilt {
                // A logger that fails here has nobody to tell.
                let _ = get_logger_safe().error(
                    "[HNSWVectorStore] Background compaction failed",
                    meta([("error", error.to_string().as_str().into())]),
                );
            }
            store.0.state.borrow_mut().rebuild_scheduled = false;
        };

        // Behind the write mutex it cannot interleave with another write. Without one, it
        // runs on a later turn, once no batch is between two of its slices.
        let serializer = self.0.state.borrow().write_serializer.clone();
        match serializer {
            Some(serializer) => {
                start(serializer.with_lock(Box::new(move || Box::pin(run_compaction()))));
            }
            None => {
                let store = self.clone();
                start(async move {
                    loop {
                        set_immediate().await;
                        if store.0.state.borrow().writes_in_flight == 0 {
                            break;
                        }
                    }
                    start(run_compaction());
                });
            }
        }
        Ok(())
    }

    /// Re-adds the live points to a new index.
    pub async fn rebuild_index(&self) -> Result<(), StoreError> {
        if !self.0.state.borrow().initialized {
            return Ok(());
        }
        self.wait_for_index().await;

        let store = self.clone();
        let rebuild = start(async move { store.rebuild_from_live_chunks().await });
        let settled: Task<()> = Task::pending();
        let (waited, settle) = (rebuild.clone(), settled.clone());
        start(async move {
            let _ = waited.await;
            settle.settle(());
        });
        self.0.state.borrow_mut().rebuild_in_flight = Some(settled);
        let rebuilt = rebuild.await;
        self.0.state.borrow_mut().rebuild_in_flight = None;
        rebuilt
    }

    async fn rebuild_from_live_chunks(&self) -> Result<(), StoreError> {
        logged(get_logger_safe().info("[HNSWVectorStore] Rebuilding index", None))?;

        let mut entries = Vec::new();
        let mut missing = Vec::new();
        {
            let state = self.0.state.borrow();
            for (label, chunk) in state.chunks.iter() {
                let Some(id) = state.index_to_id.get(label).filter(|id| names(id)) else {
                    continue;
                };
                let Some(vector) = state.vectors_by_index.get(label) else {
                    missing.push((id.clone(), label.number()));
                    continue;
                };
                entries.push(VectorEntry {
                    id: id.clone(),
                    vector: vector.clone(),
                    chunk: chunk.clone(),
                    added_at: sb_rt::date_now(),
                    access_count: 0.0,
                    last_accessed_at: None,
                });
            }
        }
        for (id, index) in missing {
            logged(get_logger_safe().warn(
                "[HNSWVectorStore] Missing vector for rebuild",
                meta([
                    ("id", id.as_str().into()),
                    ("index", MetaValue::from(index)),
                ]),
            ))?;
        }

        // A rebuild that recovered fewer entries than there are chunks would delete the
        // difference for good.
        let held = self.0.state.borrow().chunks.len();
        if entries.len() < held {
            return logged(get_logger_safe().error(
                "[HNSWVectorStore] Refusing to rebuild: vectors missing for live chunks",
                meta([
                    ("chunks", MetaValue::from(held as f64)),
                    ("recoverable", MetaValue::from(entries.len() as f64)),
                ]),
            ));
        }

        let count = entries.len();
        logged(get_logger_safe().info(
            "[HNSWVectorStore] Rebuilding with entries",
            meta([("count", MetaValue::from(count as f64))]),
        ))?;

        let max_elements = config::number(&self.0.state.borrow().config, "maxElements");
        self.recreate_index(config::js_max(max_elements, count.max(1) as f64));
        if !entries.is_empty() {
            let store = self.clone();
            start(async move { store.insert_entries(entries).await }).await?;
        }

        logged(get_logger_safe().info(
            "[HNSWVectorStore] Index rebuilt",
            meta([("count", MetaValue::from(count as f64))]),
        ))
    }
}
