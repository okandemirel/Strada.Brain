//! The debounced, serialized save of `memory.json`.

use sb_contracts::AppError;
use sb_js::date;
use sb_js::json::{self, Object, Value};
use sb_log::log;
use sb_rt::common::atomic_file::{AtomicWriteOptions, write_file_atomic};
use sb_rt::{Task, set_timeout, start, yield_now};

use super::FileMemoryManager;
use super::analysis_cache::write_error;
use super::entry::get;
use crate::memory::node_files;
use crate::memory::unified::agentdb_sqlite::{numeric, truthy};
use crate::memory::unified::memory_store::js_thrown;

const FLUSH_DEBOUNCE_MS: f64 = 5000.0;
/// The longest a change waits to be saved.
const MAX_FLUSH_WAIT_MS: f64 = 30000.0;

/// `new Date(ms).toISOString()`.
pub(super) fn iso(ms: f64) -> Result<String, AppError> {
    date::to_iso_string(date::time_clip(ms)).ok_or_else(|| AppError {
        name: "RangeError".to_owned(),
        ..AppError::new("Invalid time value")
    })
}

/// An entry as `memory.json` has it.
fn persisted(entry: &Object) -> Result<Value, AppError> {
    let mut out = Object::new();
    let mut put = |name: &str, value: Value| {
        if value != Value::Undefined {
            out.insert(name, value);
        }
    };
    put("id", get(entry, "id"));
    put("type", get(entry, "type"));
    put("chatId", get(entry, "chatId"));
    put("userId", get(entry, "userId"));
    put("projectId", get(entry, "projectId"));
    if get(entry, "shared") == Value::Bool(true) {
        put("shared", Value::Bool(true));
    }
    put("content", get(entry, "content"));
    put("createdAt", iso(numeric(&get(entry, "createdAt")))?.into());
    put("tags", get(entry, "tags"));
    put("importance", get(entry, "importance"));
    put("accessCount", get(entry, "accessCount"));
    let last_accessed = get(entry, "lastAccessedAt");
    if truthy(&last_accessed) {
        put("lastAccessedAt", iso(numeric(&last_accessed))?.into());
    }
    put("archived", get(entry, "archived"));
    Ok(Value::Object(out))
}

impl FileMemoryManager {
    pub(super) fn schedule_dirty_flush(&self) {
        self.0.dirty.set(true);
        if self.0.pending_flush.replace(true) {
            return;
        }
        if let Some(timer) = self.0.flush_timer.borrow().as_ref() {
            timer.clear();
        }

        let this = self.clone();
        let debounced = set_timeout(FLUSH_DEBOUNCE_MS, move || {
            this.0.flush_timer.borrow_mut().take();
            // The deadline's handle is dropped and not cleared: that timer still fires.
            this.0.deadline_timer.borrow_mut().take();
            this.0.pending_flush.set(false);
            this.flush_in_background();
        });
        *self.0.flush_timer.borrow_mut() = Some(debounced);

        if self.0.deadline_timer.borrow().is_none() {
            let this = self.clone();
            let deadline = set_timeout(MAX_FLUSH_WAIT_MS, move || {
                this.0.deadline_timer.borrow_mut().take();
                if let Some(timer) = this.0.flush_timer.borrow_mut().take() {
                    timer.clear();
                }
                this.0.pending_flush.set(false);
                this.flush_in_background();
            });
            *self.0.deadline_timer.borrow_mut() = Some(deadline);
        }
    }

    /// A save a timer started: its failure is logged.
    fn flush_in_background(&self) {
        let saved = self.flush();
        start(async move {
            if let Err(error) = saved.await {
                log!(
                    Error,
                    "[FileMemoryManager] Failed to save memory.json",
                    "error" => error.message.as_str()
                );
            }
        });
    }

    /// Queues a save behind any in flight, so that two never write `memory.json` at once.
    pub(super) fn flush(&self) -> Task<Result<(), AppError>> {
        let previous = self.0.flush_chain.borrow().clone();
        let this = self.clone();
        let run = start(async move {
            previous.await;
            let saving = start(async move { this.flush_now().await });
            // `then` takes over the promise of `flushNow`.
            yield_now().await;
            saving.await
        });
        let settled = run.clone();
        *self.0.flush_chain.borrow_mut() = start(async move {
            let _ = settled.await;
        });
        run
    }

    async fn flush_now(&self) -> Result<(), AppError> {
        if !self.0.dirty.get() {
            return Ok(());
        }
        let path = node_files::join(&self.0.db_path, "memory.json");
        if self.0.persistence_blocked.get() {
            log!(
                Error,
                "[FileMemoryManager] Not saving: memory.json could not be loaded or moved aside",
                "path" => path.as_str()
            );
            return Ok(());
        }

        let entries = self
            .0
            .entries
            .borrow()
            .iter()
            .map(persisted)
            .collect::<Result<Vec<_>, _>>()?;
        let index = self.0.index.borrow().serialize();
        let mut index_data = Object::new();
        index_data.insert("df", Value::Object(index.df));
        index_data.insert("docCount", Value::Number(index.doc_count));
        let mut data = Object::new();
        data.insert("version", Value::Number(1.0));
        data.insert("entries", Value::Array(entries));
        data.insert("index", Value::Object(index_data));
        let text = json::stringify(&Value::Object(data));

        // The flag is cleared before the write: a change made meanwhile marks the store dirty
        // again.
        self.0.dirty.set(false);
        let written = match text.map_err(js_thrown) {
            Ok(text) => {
                start(async move {
                    write_file_atomic(&path, text.as_bytes(), AtomicWriteOptions::default())
                        .await
                        .map_err(write_error)
                })
                .await
            }
            Err(error) => Err(error),
        };
        if let Err(error) = written {
            self.0.dirty.set(true);
            return Err(error);
        }

        log!(
            Debug,
            "Memory flushed to disk",
            "entries" => self.0.entries.borrow().len() as f64
        );
        Ok(())
    }
}
