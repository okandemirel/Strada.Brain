//! The write serializer and the shutdown.

use std::rc::Rc;

use sb_contracts::LocalFuture;
use sb_log::{MetaValue, get_logger_safe};
use sb_rt::memory::unified::hnsw_write_mutex::HnswWriteMutex;
use sb_rt::{set_immediate, start};

use super::{HnswVectorStore, logged};
use crate::rag::error::{StoreError, meta};

/// What `HnswWriteMutex.withLock` offers, so a background rebuild runs through the same line as
/// every other write. A call runs the function when the writes before it are done.
pub trait HnswWriteSerializer {
    fn with_lock(
        self: Rc<Self>,
        run: Box<dyn FnOnce() -> LocalFuture<'static, ()>>,
    ) -> LocalFuture<'static, ()>;
}

impl HnswWriteSerializer for HnswWriteMutex {
    fn with_lock(
        self: Rc<Self>,
        run: Box<dyn FnOnce() -> LocalFuture<'static, ()>>,
    ) -> LocalFuture<'static, ()> {
        Box::pin(async move { HnswWriteMutex::with_lock(&self, run).await })
    }
}

impl HnswVectorStore {
    /// Sets the serializer that background compaction goes through.
    pub fn set_write_serializer(&self, serializer: Option<Rc<dyn HnswWriteSerializer>>) {
        self.0.state.borrow_mut().write_serializer = serializer;
    }

    /// Saves and closes; a failed save is logged.
    pub async fn shutdown(&self) -> Result<(), StoreError> {
        if !self.0.state.borrow().initialized {
            return Ok(());
        }
        let store = self.clone();
        let saved = start(async move { store.save_index(&store.0.store_path).await })
            .await
            .and_then(|()| {
                logged(get_logger_safe().info(
                    "[HNSWVectorStore] Saved index to disk",
                    meta([("elements", MetaValue::from(self.count()))]),
                ))
            });
        if let Err(error) = saved {
            logged(get_logger_safe().error(
                "[HNSWVectorStore] Failed to save index",
                meta([("error", error.meta_value())]),
            ))?;
        }
        self.0.state.borrow_mut().initialized = false;
        Ok(())
    }

    /// Waits until no batch is between two of its slices.
    pub(super) async fn drain_writes(&self) {
        while self.0.state.borrow().writes_in_flight > 0 {
            set_immediate().await;
        }
    }
}
