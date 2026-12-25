//! Start and end, loading, and `storeConversation`.

use std::future::ready;

use sb_contracts::AppError;
use sb_contracts::memory::memory_interface::{
    MemoryImportance, MemoryResult, StoreConversationOptions,
};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_log::log;
use sb_log::secret_patterns::sanitize_secrets;
use sb_rt::common::atomic_file::move_aside_corrupt_file;
use sb_rt::{start, yield_now};

use super::FileMemoryManager;
use super::entry::{content_of, id_of, loaded};
use crate::memory::node_files;
use crate::memory::text_index::{TextIndex, extract_terms};
use crate::memory::unified::ids::random_uuid;
use crate::memory::unified::memory_store::js_thrown;

/// The records of a `memory.json` of the known format.
fn records(data: &Value) -> Option<&[Value]> {
    if data.get("version") != Some(&Value::Number(1.0)) {
        return None;
    }
    let entries = data.get("entries")?.as_array()?;
    entries
        .iter()
        .all(|e| {
            e.get("id").and_then(Value::as_str).is_some()
                && e.get("content").and_then(Value::as_str).is_some()
        })
        .then_some(entries)
}

impl FileMemoryManager {
    pub(super) async fn start_up(&self) -> MemoryResult<()> {
        ready(node_files::make_dirs(&self.0.db_path).map_err(node_files::fs_error)).await?;

        // Only a missing file means "start fresh": one that cannot be read or parsed would
        // otherwise be overwritten by the first flush.
        let this = self.clone();
        let data = start(async move { this.load_persisted_memory().await }).await?;
        if let Some(data) = data {
            let mut entries = Vec::new();
            for record in records(&data).unwrap_or_default() {
                entries.push(loaded(record)?);
            }
            let mut index = TextIndex::new();
            for entry in &entries {
                index.add_document(&extract_terms(&content_of(entry).to_string_lossy()));
            }
            *self.0.entries.borrow_mut() = entries;
            *self.0.index.borrow_mut() = index;
        }

        self.load_analysis().await;

        log!(
            Info,
            "Memory manager initialized",
            "entries" => self.0.entries.borrow().len() as f64,
            "hasAnalysis" => self.0.cached_analysis.borrow().is_some()
        );
        Ok(())
    }

    /// The content of `memory.json`, when there is something to load. A file that cannot be
    /// read or is of no known format is moved aside.
    async fn load_persisted_memory(&self) -> Result<Option<Value>, AppError> {
        let path = node_files::join(&self.0.db_path, "memory.json");
        let cause = match ready(node_files::read_text(&path)).await {
            Err(error) if error.code == "ENOENT" => return Ok(None),
            Err(error) => error.message,
            Ok(raw) => match json::parse(&raw) {
                Ok(data) if records(&data).is_some() => return Ok(Some(data)),
                Ok(_) => "unrecognized memory.json format".to_owned(),
                Err(error) => error.message,
            },
        };
        let this = self.clone();
        let quarantined = start(async move { this.quarantine(path, cause).await });
        // Returned from an `async` function: its promise is taken over.
        yield_now().await;
        quarantined.await?;
        Ok(None)
    }

    async fn quarantine(&self, path: String, cause: String) -> Result<(), AppError> {
        let target = path.clone();
        let moved = start(async move {
            move_aside_corrupt_file(&target)
                .await
                .map_err(|e| AppError {
                    name: "RangeError".to_owned(),
                    ..AppError::new(e.to_string())
                })
        });
        let aside = moved.await?;
        let (name, what) = match aside {
            Some(aside) => ("preservedAs", aside),
            None => {
                self.0.persistence_blocked.set(true);
                (
                    "note",
                    "the file could not be moved aside either; saving is disabled so it is not overwritten"
                        .to_owned(),
                )
            }
        };
        log!(
            Error,
            "[FileMemoryManager] memory.json could not be loaded — starting empty",
            "path" => path.as_str(),
            "error" => cause.as_str(),
            name => what.as_str()
        );
        Ok(())
    }

    pub(super) async fn close(&self) -> MemoryResult<()> {
        if let Some(timer) = self.0.flush_timer.borrow_mut().take() {
            timer.clear();
        }
        if let Some(timer) = self.0.deadline_timer.borrow_mut().take() {
            timer.clear();
        }
        if self.0.dirty.get() {
            self.flush().await?;
        }
        Ok(())
    }

    pub(super) fn add_conversation(
        &self,
        chat_id: &str,
        summary: &JsString,
        options: StoreConversationOptions,
    ) -> MemoryResult<String> {
        let id = random_uuid().map_err(|e| AppError::new(e.to_string()))?;

        // Free text is redacted before it is stored; the ids and the turn number pass through.
        let clean = |text: &JsString| sanitize_secrets(text.clone()).map_err(js_thrown);
        let safe_summary = clean(summary)?;
        let safe_user = clean(options.user_message.as_ref().unwrap_or(summary))?;
        let safe_assistant = options.assistant_message.as_ref().map(clean).transpose()?;

        let mut entry = Object::new();
        entry.insert("id", id.as_str());
        entry.insert("type", "conversation");
        entry.insert("chatId", chat_id);
        if let Some(user) = options.user_id.as_ref().filter(|u| !u.is_empty()) {
            entry.insert("userId", user.as_str());
        }
        entry.insert("content", Value::String(safe_summary.clone()));
        entry.insert("userMessage", Value::String(safe_user));
        entry.insert(
            "assistantMessage",
            safe_assistant.map_or(Value::Undefined, Value::String),
        );
        entry.insert(
            "turnNumber",
            options.turn_number.map_or(Value::Undefined, Value::Number),
        );
        entry.insert("createdAt", Value::Number(sb_rt::date_now()));
        entry.insert(
            "tags",
            Value::Array(
                options
                    .tags
                    .unwrap_or_default()
                    .into_iter()
                    .map(Value::String)
                    .collect(),
            ),
        );
        let importance = options.importance.unwrap_or(MemoryImportance::Medium);
        entry.insert("importance", importance.as_str());
        entry.insert("accessCount", Value::Number(0.0));
        entry.insert("archived", Value::Bool(false));
        entry.insert("metadata", Value::Object(Object::new()));

        let terms = extract_terms(&safe_summary.to_string_lossy());
        self.0.index.borrow_mut().add_document(&terms);

        let stored_id = id_of(&entry);
        self.0.entries.borrow_mut().push(entry);
        self.0.access.borrow_mut().set(stored_id, sb_rt::date_now());

        self.evict_if_needed();
        self.schedule_dirty_flush();
        Ok(id)
    }
}
