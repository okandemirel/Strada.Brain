//! `learning/pipeline/embedding-queue.ts`: instinct texts embedded in one batch after a short
//! window. A failure is logged and goes no further.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_js::JsString;
use sb_log::{Meta, get_logger_safe};
use sb_rt::{TimerHandle, detach, set_timeout, start};

use crate::learning::storage::learning_storage::LearningStorage;

const BATCH_WINDOW_MS: f64 = 500.0;
const MAX_PENDING_ITEMS: usize = 1000;

struct PendingItem {
    instinct_id: String,
    text: JsString,
}

struct State {
    provider: Rc<dyn IEmbeddingProvider>,
    storage: LearningStorage,
    pending: RefCell<Vec<PendingItem>>,
    timer: RefCell<Option<TimerHandle>>,
    stopped: Cell<bool>,
}

/// `EmbeddingQueue`.
#[derive(Clone)]
pub struct EmbeddingQueue {
    state: Rc<State>,
}

impl EmbeddingQueue {
    pub fn new(provider: Rc<dyn IEmbeddingProvider>, storage: LearningStorage) -> Self {
        EmbeddingQueue {
            state: Rc::new(State {
                provider,
                storage,
                pending: RefCell::default(),
                timer: RefCell::new(None),
                stopped: Cell::new(false),
            }),
        }
    }

    /// Holds the instinct for the batch that is embedded after the window.
    pub fn enqueue(&self, instinct_id: &str, text: JsString) {
        let state = &self.state;
        if state.stopped.get() {
            return;
        }
        {
            let mut pending = state.pending.borrow_mut();
            // The oldest is dropped to keep the list bounded.
            if pending.len() >= MAX_PENDING_ITEMS {
                pending.remove(0);
            }
            pending.push(PendingItem {
                instinct_id: instinct_id.to_owned(),
                text,
            });
        }
        if state.timer.borrow().is_none() {
            let queue = self.clone();
            let timer = set_timeout(BATCH_WINDOW_MS, move || {
                queue.state.timer.replace(None);
                let flushed = queue.flush();
                detach("embedding-queue flush", async move {
                    flushed.await;
                    Ok(())
                });
            });
            timer.unref();
            state.timer.replace(Some(timer));
        }
    }

    /// Embeds what is pending in one call and writes the vectors. The future is `async`: start
    /// it. The batch is taken when it first runs.
    pub fn flush(&self) -> impl Future<Output = ()> + 'static {
        let state = self.state.clone();
        async move {
            let batch: Vec<PendingItem> = std::mem::take(&mut *state.pending.borrow_mut());
            if batch.is_empty() {
                return;
            }
            let count = batch.len();
            let (ids, texts): (Vec<String>, Vec<JsString>) = batch
                .into_iter()
                .map(|item| (item.instinct_id, item.text))
                .unzip();
            if let Err(error) = embed_and_store(&state, ids, texts).await {
                let mut meta = Meta::new();
                meta.insert("count", count as f64);
                meta.insert("error", error.message.as_str());
                let _ =
                    get_logger_safe().debug("EmbeddingQueue: batch embedding failed", Some(meta));
            }
        }
    }

    /// Stops the timer and discards what is pending.
    pub fn shutdown(&self) {
        self.state.stopped.set(true);
        if let Some(timer) = self.state.timer.take() {
            timer.clear();
        }
        self.state.pending.borrow_mut().clear();
    }
}

async fn embed_and_store(
    state: &Rc<State>,
    ids: Vec<String>,
    texts: Vec<JsString>,
) -> Result<(), AppError> {
    let provider = state.provider.clone();
    let result = start(async move { provider.embed(texts).await }).await?;
    for (i, id) in ids.iter().enumerate() {
        if let Some(embedding) = result.embeddings.get(i) {
            state.storage.update_instinct_embedding(id, embedding)?;
        }
    }
    Ok(())
}
