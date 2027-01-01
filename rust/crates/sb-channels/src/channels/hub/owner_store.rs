//! `channels/hub/owner-store.ts`: durable {chat id → channel type} for the hub, one keyed
//! SQLite row per chat. Failures are logged, never thrown.

use std::cell::RefCell;
use std::path::Path;

use sb_js::json::{self, Value};
use sb_js::path;
use sb_log::node_fs;
use sb_log::runtime_paths;
use sb_log::{Meta, MetaValue, get_logger_safe};
use sb_rt::date_now;
use sb_sqlite::{Db, DbError, Handle, SqliteProfile, all, configure_sqlite_pragmas, exec, run};

/// The SQLite file ownership lives in.
pub const HUB_OWNERS_DB_FILE: &str = "hub-owners.db";
/// The JSON file of earlier versions: imported once, then renamed aside.
pub const HUB_OWNERS_LEGACY_FILE: &str = "hub-owners.json";
/// What the imported JSON file is renamed to.
pub const HUB_OWNERS_MIGRATED_SUFFIX: &str = ".migrated";

const CREATE_TABLE: &str = "
        CREATE TABLE IF NOT EXISTS hub_owners (
          chat_id TEXT PRIMARY KEY,
          channel_type TEXT NOT NULL,
          updated_at INTEGER NOT NULL
        )
      ";

const SELECT_ALL: &str = "SELECT chat_id, channel_type FROM hub_owners";
const UPSERT: &str = "INSERT INTO hub_owners (chat_id, channel_type, updated_at)
         VALUES (?, ?, ?)
         ON CONFLICT(chat_id) DO UPDATE SET
           channel_type = excluded.channel_type,
           updated_at = excluded.updated_at";

/// One persisted binding.
#[derive(Clone, Debug, PartialEq)]
pub struct OwnerBinding {
    pub chat_id: String,
    pub channel_type: String,
    pub updated_at: f64,
}

/// `resolveStradaHome()` of this process.
fn strada_home() -> String {
    let env = runtime_paths::process_env();
    let home = runtime_paths::home_dir();
    let cwd = runtime_paths::resolve_launch_cwd(&env, &home);
    runtime_paths::resolve_strada_home(&env, &home, &cwd, runtime_paths::Platform::current())
}

fn warn(message: &str, meta: impl IntoIterator<Item = (&'static str, MetaValue)>) {
    let meta: Meta = meta.into_iter().collect();
    // A log call never fails its caller.
    let _ = get_logger_safe().warn(message, Some(meta));
}

fn text_of(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.to_string_lossy(),
        Some(Value::Number(n)) => sb_js::number::number_to_string(*n),
        _ => String::new(),
    }
}

pub struct HubOwnerStore {
    pub db_path: String,
    database: RefCell<Option<(Db, Handle)>>,
}

impl HubOwnerStore {
    pub fn new(db_path: impl Into<String>) -> Self {
        let store = Self {
            db_path: db_path.into(),
            database: RefCell::new(None),
        };
        store.open();
        store.import_legacy_file();
        store
    }

    /// `<strada home>/hub-owners.db`.
    pub fn default_path() -> String {
        path::join(&[&strada_home(), HUB_OWNERS_DB_FILE])
    }

    fn connection(&self) -> Option<(Db, Handle)> {
        self.database.borrow().clone()
    }

    /// Every persisted binding, oldest first.
    pub fn load_entries(&self) -> Vec<OwnerBinding> {
        let Some((db, handle)) = self.connection() else {
            return Vec::new();
        };
        let rows = db.with(&handle, |c| {
            all(
                c,
                "SELECT chat_id, channel_type, updated_at FROM hub_owners \
                 ORDER BY updated_at ASC, rowid ASC",
                &[],
            )
        });
        match rows {
            Ok(rows) => rows
                .iter()
                .map(|row| OwnerBinding {
                    chat_id: text_of(row.get("chat_id")),
                    channel_type: text_of(row.get("channel_type")),
                    updated_at: match row.get("updated_at") {
                        Some(Value::Number(n)) => *n,
                        Some(Value::String(s)) => sb_js::number::to_number(&s.to_string_lossy()),
                        _ => 0.0,
                    },
                })
                .filter(|row| !row.chat_id.is_empty() && !row.channel_type.is_empty())
                .collect(),
            Err(error) => {
                warn(
                    "Hub owner store unreadable — starting without persisted ownership",
                    [
                        ("path", self.db_path.as_str().into()),
                        ("error", error.message().into()),
                    ],
                );
                Vec::new()
            }
        }
    }

    /// Drops rows not written since `older_than`, then all but the `keep_newest` most recently
    /// written. Returns how many went.
    pub fn prune(&self, older_than: f64, keep_newest: f64) -> usize {
        let Some((db, handle)) = self.connection() else {
            return 0;
        };
        let pruned = db.with(&handle, move |c| {
            transaction(c, || {
                Ok(run(
                    c,
                    "DELETE FROM hub_owners WHERE updated_at < ?",
                    &[Value::Number(older_than)],
                )? + run(
                    c,
                    "DELETE FROM hub_owners WHERE chat_id NOT IN (
             SELECT chat_id FROM hub_owners ORDER BY updated_at DESC, rowid DESC LIMIT ?
           )",
                    &[Value::Number(keep_newest)],
                )?)
            })
        });
        pruned.unwrap_or_else(|error| {
            warn(
                "Hub owner store prune failed",
                [
                    ("path", self.db_path.as_str().into()),
                    ("error", error.message().into()),
                ],
            );
            0
        })
    }

    /// Records one binding as a keyed upsert.
    pub fn bind(&self, chat_id: &str, member_name: &str) {
        if chat_id.is_empty() || member_name.is_empty() {
            return;
        }
        let Some((db, handle)) = self.connection() else {
            return;
        };
        let params = [
            Value::from(chat_id),
            Value::from(member_name),
            Value::Number(date_now()),
        ];
        if let Err(error) = db.with(&handle, move |c| run(c, UPSERT, &params)) {
            warn(
                "Hub owner store write failed — ownership will not survive a restart",
                [
                    ("path", self.db_path.as_str().into()),
                    ("chatId", chat_id.into()),
                    ("channelType", member_name.into()),
                    ("error", error.message().into()),
                ],
            );
        }
    }

    /// Releases the database. Safe to call twice.
    pub fn close(&self) {
        if let Some((db, handle)) = self.database.borrow_mut().take() {
            // Already closed, or never opened: nothing to release.
            let _ = db.close(&handle);
        }
    }

    fn open(&self) {
        if let Err(error) = self.try_open() {
            warn(
                "Hub owner store unavailable — ownership will not survive a restart",
                [
                    ("path", self.db_path.as_str().into()),
                    ("error", error.into()),
                ],
            );
        }
    }

    fn try_open(&self) -> Result<(), String> {
        let message = |e: DbError| e.message().to_owned();
        if self.db_path != ":memory:" {
            let dir = path::dirname(&self.db_path);
            if !dir.is_empty() && dir != "." && !node_fs::exists(&dir) {
                node_fs::make_dirs(Path::new(&dir)).map_err(|e| {
                    let at = format!("mkdir '{dir}'");
                    format!("{}, {}", node_fs::reason(&e), node_fs::call(&at))
                })?;
            }
        }
        let db = Db::spawn().map_err(message)?;
        let handle = db.open(&self.db_path).map_err(message)?;
        let (name, home) = (self.db_path.clone(), strada_home());
        db.with(&handle, move |c| {
            configure_sqlite_pragmas(c, &name, SqliteProfile::Identity, &home)?;
            exec(c, CREATE_TABLE)?;
            // Both statements are prepared at the start: the first that fails is what is said.
            sb_sqlite::check(c, SELECT_ALL)?;
            sb_sqlite::check(c, UPSERT)
        })
        .map_err(message)?;
        self.database.replace(Some((db, handle)));
        Ok(())
    }

    /// Imports `hub-owners.json` once, then renames it. Rows already in the database win.
    fn import_legacy_file(&self) {
        let Some((db, handle)) = self.connection() else {
            return;
        };
        if self.db_path == ":memory:" {
            return;
        }
        let legacy_path = path::join(&[&path::dirname(&self.db_path), HUB_OWNERS_LEGACY_FILE]);
        let raw = match std::fs::read(node_fs::named(&legacy_path)) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(error) => {
                if error.kind() != std::io::ErrorKind::NotFound {
                    warn(
                        "Hub owner store legacy file unreadable — leaving it in place",
                        [
                            ("path", legacy_path.as_str().into()),
                            ("error", read_error(&error, &legacy_path).into()),
                        ],
                    );
                }
                return;
            }
        };

        let entries = match legacy_entries(&raw) {
            Ok(entries) => entries,
            Err(error) => {
                warn(
                    "Hub owner store legacy file corrupt — leaving it in place, starting from \
                     the database",
                    [
                        ("path", legacy_path.as_str().into()),
                        ("error", error.into()),
                    ],
                );
                return;
            }
        };

        let migrated_path = format!("{legacy_path}{HUB_OWNERS_MIGRATED_SUFFIX}");
        let now = date_now();
        let count = entries.len();
        let inserted = db
            .with(&handle, move |c| {
                let insert = "INSERT INTO hub_owners (chat_id, channel_type, updated_at)
         VALUES (?, ?, ?)
         ON CONFLICT(chat_id) DO NOTHING";
                sb_sqlite::check(c, insert)?;
                transaction(c, || {
                    for (chat_id, channel_type) in &entries {
                        run(
                            c,
                            insert,
                            &[chat_id.clone(), channel_type.clone(), Value::Number(now)],
                        )?;
                    }
                    Ok(())
                })
            })
            .map_err(|e| e.message().to_owned())
            .and_then(|()| {
                sb_log::node_fs::rename(&legacy_path, &migrated_path).map_err(|e| {
                    let at = format!("rename '{legacy_path}' -> '{migrated_path}'");
                    format!("{}, {}", node_fs::reason(&e), node_fs::call(&at))
                })
            });
        match inserted {
            Ok(()) => {
                let meta: Meta = [
                    ("from", MetaValue::from(legacy_path.as_str())),
                    ("keptAs", MetaValue::from(migrated_path.as_str())),
                    ("db", MetaValue::from(self.db_path.as_str())),
                    ("bindings", MetaValue::from(count as f64)),
                ]
                .into_iter()
                .collect();
                let _ = get_logger_safe().info(
                    "Hub ownership migrated out of the legacy JSON file",
                    Some(meta),
                );
            }
            Err(error) => warn(
                "Hub owner store legacy migration failed — leaving the JSON file in place",
                [
                    ("path", legacy_path.as_str().into()),
                    ("error", error.into()),
                ],
            ),
        }
    }
}

/// `db.transaction(body)()`.
fn transaction<T>(
    connection: &sb_sqlite::Connection,
    body: impl FnOnce() -> Result<T, DbError>,
) -> Result<T, DbError> {
    exec(connection, "BEGIN")?;
    let done = body().and_then(|value| exec(connection, "COMMIT").map(|()| value));
    if done.is_err() && !connection.is_autocommit() {
        exec(connection, "ROLLBACK")?;
    }
    done
}

/// What `readFileSync` says of a file it cannot read.
fn read_error(error: &std::io::Error, path: &str) -> String {
    let reason = node_fs::reason(error);
    // A directory opens and fails at the read, which names no path. Windows itself refuses to
    // open one; Node does open it.
    if error.kind() == std::io::ErrorKind::IsADirectory {
        format!("{reason}, read")
    } else if cfg!(windows) && std::fs::metadata(node_fs::named(path)).is_ok_and(|m| m.is_dir()) {
        format!("{}, read", node_fs::reason(&node_fs::node_error("EISDIR")))
    } else {
        format!("{reason}, {}", node_fs::call(&format!("open '{path}'")))
    }
}

/// The bindings of the legacy file, in the order `Object.entries` gives them.
fn legacy_entries(raw: &str) -> Result<Vec<(Value, Value)>, String> {
    let parsed = json::parse(raw).map_err(|e| e.message.to_string())?;
    let mut entries = Vec::new();
    let mut take = |chat_id: &sb_js::JsString, channel_type: &Value| {
        if !chat_id.is_empty()
            && let Value::String(name) = channel_type
            && !name.is_empty()
        {
            entries.push((Value::String(chat_id.clone()), channel_type.clone()));
        }
    };
    match parsed.get("owners") {
        Some(Value::Object(owners)) => {
            for (chat_id, channel_type) in owners.iter() {
                take(chat_id, channel_type);
            }
        }
        Some(Value::Array(owners)) => {
            for (i, channel_type) in owners.iter().enumerate() {
                take(&sb_js::JsString::from(i.to_string().as_str()), channel_type);
            }
        }
        _ => {}
    }
    Ok(entries)
}

#[cfg(all(test, windows))]
#[allow(clippy::unwrap_used)]
mod windows_tests {
    use super::read_error;

    #[test]
    fn a_legacy_file_that_cannot_be_read_is_told_as_node_tells_it() {
        let dir = sb_replay::TempDir::new().unwrap();
        let path = dir.path();
        let error = std::fs::read(&path).unwrap_err();
        let told = "EISDIR: illegal operation on a directory, read";
        assert_eq!(read_error(&error, &path), told);
        let error = std::fs::read(format!("{path}\\no")).unwrap_err();
        let told = format!("ENOENT: no such file or directory, open '{path}\\no'");
        assert_eq!(read_error(&error, &format!("{path}/no")), told);
    }
}
