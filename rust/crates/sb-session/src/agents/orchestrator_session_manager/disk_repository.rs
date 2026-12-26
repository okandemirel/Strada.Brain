//! Session files: written beside the memory store, restored when a chat comes back.

use std::cell::RefCell;
use std::fs;
use std::io;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::UNIX_EPOCH;

use hashlink::LinkedHashMap;
use sb_js::json::Value;
use sb_log::node_fs;
use sb_rt::common::atomic_file::{AtomicWriteOptions, write_file_atomic};
use sb_rt::{Task, date_now, start};

use crate::SessionError;
use crate::agents::log::{self, field};

use super::store::IGNORED_FILES_LOGGED;
use super::{Session, SessionManager, SessionRef, Write};

const SESSION_EXPIRY_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;
const MAX_SESSION_FILE_BYTES: u64 = 512 * 1024;

/// `fs.mkdir(dir, { recursive: true, mode: 0o700 })`, failing with Node's text.
fn made_dirs(dir: &str) -> Result<(), String> {
    node_fs::make_dirs_promised(dir, 0o700)
        .map_err(|(error, at)| format!("{}, mkdir '{at}'", node_fs::reason(&error)))
}

/// `path.join(dir, name)`.
fn join(dir: &str, name: &str) -> String {
    sb_js::path::join(&[dir, name])
}

impl SessionManager {
    /// The times of the last memory write of each chat, for the orchestrator's debouncing.
    pub fn persist_time_map(&self) -> &RefCell<LinkedHashMap<String, f64>> {
        &self.last_persist_time
    }

    pub(super) async fn flush_pending_writes(&self) {
        // A settling memory store starts the disk write, so loop until nothing new was added.
        loop {
            let waiting: Vec<Task<()>> = {
                let writes = self.writes.borrow();
                self.pending_writes
                    .borrow()
                    .iter()
                    .filter_map(|id| writes.get(id).cloned())
                    .map(|write| {
                        start(async move {
                            let _ = write.await;
                        })
                    })
                    .collect()
            };
            if waiting.is_empty() {
                return;
            }
            sb_rt::all(waiting).await;
        }
    }

    pub(super) fn track_write(self: &Rc<Self>, write: Write) -> Write {
        let id = self.next_write.get();
        self.next_write.set(id + 1);
        self.pending_writes.borrow_mut().insert(id);
        self.writes.borrow_mut().insert(id, write.clone());
        let manager = Rc::downgrade(self);
        write.react(move |_| {
            if let Some(manager) = manager.upgrade() {
                manager.pending_writes.borrow_mut().remove(&id);
                manager.writes.borrow_mut().remove(&id);
            }
        });
        write
    }

    fn session_file_path(&self, chat_id: &str) -> String {
        // One underscore for each UTF-16 unit that is no ASCII word character or dash.
        let mut safe = String::new();
        for c in chat_id.chars() {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                safe.push(c);
            } else {
                safe.extend(std::iter::repeat_n('_', c.len_utf16()));
            }
        }
        safe.push_str(".json");
        join(self.sessions_dir().unwrap_or_default(), &safe)
    }

    /// The text is made at the call, before the first await.
    async fn persist_session_to_disk(
        self: Rc<Self>,
        dir: String,
        path: String,
        json: Result<String, SessionError>,
    ) -> Result<(), SessionError> {
        let json = json?;
        if !Path::new(&dir).exists() {
            start(std::future::ready(made_dirs(&dir)))
                .await
                .map_err(SessionError::Fs)?;
        }
        // Temp file and rename, so a crash mid-write leaves the previous file.
        let options = AtomicWriteOptions { mode: Some(0o600) };
        start(async move {
            write_file_atomic(&path, json.as_bytes(), options)
                .await
                .map_err(|error| SessionError::Fs(error.to_string()))
        })
        .await
    }

    /// An unawaited disk write that `dispose` still waits for; a failure is logged.
    pub(super) fn persist_session_to_disk_in_background(
        self: &Rc<Self>,
        chat_id: &str,
        session: &SessionRef,
    ) {
        let Some(dir) = self.sessions_dir().map(str::to_owned) else {
            return;
        };
        let json = Self::serialize_session(&session.borrow());
        let written = start(self.clone().persist_session_to_disk(
            dir,
            self.session_file_path(chat_id),
            json,
        ));
        let chat_id = chat_id.to_owned();
        self.track_write(start(async move {
            match written.await {
                Ok(()) => Ok(()),
                Err(error) => log::debug(
                    "Session disk persist failed",
                    [field("chatId", chat_id), field("error", error.to_string())],
                ),
            }
        }));
    }

    /// The stored session of a chat; `None` for none, an expired one or anything that fails.
    pub(super) fn restore_session_from_disk(&self, chat_id: &str) -> Option<Session> {
        let dir = self.sessions_dir()?;
        let path = self.session_file_path(chat_id);
        if !Path::new(&path).exists() {
            return None;
        }
        // Memory off means no session persistence in either direction: the file stays.
        if self.deps.memory_manager.is_none() {
            if !IGNORED_FILES_LOGGED.load(Ordering::Relaxed) {
                let said = log::info(
                    "Existing session files are ignored because memory is disabled; they are not restored or deleted",
                    [field("sessionsDir", dir)],
                );
                if said.is_ok() {
                    IGNORED_FILES_LOGGED.store(true, Ordering::Relaxed);
                }
            }
            return None;
        }
        let size = fs::metadata(&path).ok()?.len();
        if size > MAX_SESSION_FILE_BYTES {
            let _ = log::warn(
                "Session file too large, skipping restore",
                [
                    field("chatId", chat_id),
                    field("size", Value::Number(size as f64)),
                ],
            );
            return None;
        }
        let bytes = fs::read(&path).ok()?;
        Self::deserialize_session(&String::from_utf8_lossy(&bytes))
    }

    /// Delete session files older than a day, and interrupted writes. A directory that cannot be
    /// listed is logged, which needs a logger.
    pub fn cleanup_stale_sessions(&self) -> Result<(), SessionError> {
        let Some(dir) = self.sessions_dir().filter(|d| Path::new(d).exists()) else {
            return Ok(());
        };
        let listed: io::Result<Vec<_>> = fs::read_dir(dir).and_then(Iterator::collect);
        let Ok(mut entries) = listed else {
            return log::debug("Session cleanup failed", [field("dir", dir)]);
        };
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            let file = entry.file_name().to_string_lossy().into_owned();
            if !file.ends_with(".json") && !file.ends_with(".tmp") {
                continue;
            }
            // Each file's failure skips that file.
            let path = join(dir, &file);
            let modified = fs::metadata(&path)
                .and_then(|m| m.modified())
                .ok()
                .map(|t| match t.duration_since(UNIX_EPOCH) {
                    Ok(after) => after.as_secs_f64() * 1000.0,
                    Err(before) => -before.duration().as_secs_f64() * 1000.0,
                });
            if modified.is_some_and(|at| date_now() - at > SESSION_EXPIRY_MS) {
                let _ = fs::remove_file(&path);
            }
        }
        Ok(())
    }
}
