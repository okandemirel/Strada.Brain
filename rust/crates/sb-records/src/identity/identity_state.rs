//! `identity/identity-state.ts`: the agent's identity, boot and activity counters in a
//! key-value table, and the flag that tells a crash from a clean shutdown.

use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::number::{number_to_string, parse_int};
use sb_sqlite::{Db, DbError, Handle, SqliteProfile};

use crate::host::{date_now, random_uuid};

/// What `getState()` returns.
#[derive(Clone, Debug, PartialEq)]
pub struct IdentityState {
    pub agent_uuid: String,
    pub agent_name: String,
    /// Epoch ms, as the other times.
    pub first_boot_ts: f64,
    pub boot_count: f64,
    pub cumulative_uptime_ms: f64,
    pub last_activity_ts: f64,
    pub total_messages: f64,
    pub total_tasks: f64,
    pub project_context: JsString,
    pub clean_shutdown: bool,
    /// The previous session's last activity, captured before this boot overwrote it. Absent
    /// before `record_boot` or on first boot.
    pub previous_session_activity_ts: Option<f64>,
}

const SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS identity_state (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
";
const GET: &str = "SELECT value FROM identity_state WHERE key = ?";
const SET: &str = "INSERT OR REPLACE INTO identity_state (key, value, updated_at) VALUES (?, ?, ?)";

const UUID: &str = "agent_uuid";
const NAME: &str = "agent_name";
const FIRST_BOOT: &str = "first_boot_ts";
const BOOT_COUNT: &str = "boot_count";
const UPTIME: &str = "cumulative_uptime_ms";
const LAST_ACTIVITY: &str = "last_activity_ts";
const MESSAGES: &str = "total_messages";
const TASKS: &str = "total_tasks";
const PROJECT: &str = "project_context";
const CLEAN_SHUTDOWN: &str = "clean_shutdown";

const DEFAULT_AGENT_NAME: &str = "Strada Brain";

const DEFAULT_KEYS: [(&str, &str); 10] = [
    (UUID, ""),
    (NAME, DEFAULT_AGENT_NAME),
    (FIRST_BOOT, "0"),
    (BOOT_COUNT, "0"),
    (UPTIME, "0"),
    (LAST_ACTIVITY, "0"),
    (MESSAGES, "0"),
    (TASKS, "0"),
    (PROJECT, ""),
    (CLEAN_SHUTDOWN, "true"),
];

/// A column as the text JavaScript would make of it.
fn text(value: Option<&Value>) -> JsString {
    match value {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => number_to_string(*n).into(),
        _ => JsString::new(),
    }
}

fn iso_now() -> Result<String, DbError> {
    sb_js::date::to_iso_string(date_now())
        .ok_or_else(|| DbError::Range("Invalid time value".to_owned()))
}

/// Manages persistent agent identity state in SQLite. Counters are cached in memory and
/// flushed by `flush`, `record_boot`, `record_shutdown` and `close`.
pub struct IdentityStateManager {
    db: Db,
    db_path: String,
    strada_home: Option<String>,
    agent_name: String,
    connection: Option<Handle>,
    stmt_get: Option<Handle>,
    stmt_set: Option<Handle>,
    boot_start_time: f64,
    /// Up to when this session's uptime has already been counted.
    uptime_counted_until: f64,
    crash_detected: bool,
    previous_session_activity_ts: f64,
    /// In the order of the original's `Map`.
    cache: Vec<(String, JsString)>,
    /// In the order of the original's `Set`.
    dirty: Vec<String>,
}

impl IdentityStateManager {
    pub fn new(db: Db, db_path: impl Into<String>, agent_name: Option<String>) -> Self {
        IdentityStateManager {
            db,
            db_path: db_path.into(),
            strada_home: None,
            agent_name: agent_name.unwrap_or_else(|| DEFAULT_AGENT_NAME.to_owned()),
            connection: None,
            stmt_get: None,
            stmt_set: None,
            boot_start_time: 0.0,
            uptime_counted_until: 0.0,
            crash_detected: false,
            previous_session_activity_ts: 0.0,
            cache: Vec::new(),
            dirty: Vec::new(),
        }
    }

    /// Looks for the maintenance lock here and not in the home the environment names.
    pub fn with_strada_home(mut self, home: impl Into<String>) -> Self {
        self.strada_home = Some(home.into());
        self
    }

    /// Opens the database, applies pragmas, creates the schema and seeds the defaults.
    pub fn initialize(&mut self) -> Result<(), DbError> {
        let resolved = sb_js::path::resolve(&[&self.db_path], || {
            std::env::current_dir()
                .map(|d| d.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
        let dir = sb_js::path::dirname(&resolved);
        if !dir.is_empty() && dir != "." && !std::path::Path::new(&dir).exists() {
            sb_sqlite::make_dirs(&dir)?;
        }
        let connection = self.db.open(&resolved)?;
        self.connection = Some(connection.clone());
        let home = self
            .strada_home
            .clone()
            .unwrap_or_else(sb_sqlite::current_strada_home);
        self.db.with(&connection, move |c| {
            sb_sqlite::configure_sqlite_pragmas(c, &resolved, SqliteProfile::Identity, &home)?;
            sb_sqlite::exec(c, SCHEMA_SQL)
        })?;
        self.db.with(&connection, |c| sb_sqlite::check(c, GET))?;
        self.stmt_get = Some(connection.clone());
        self.db.with(&connection, |c| sb_sqlite::check(c, SET))?;
        self.stmt_set = Some(connection.clone());

        // Seed defaults for any missing keys.
        let now = iso_now()?;
        for (key, default_value) in DEFAULT_KEYS {
            if self.read_db(key)?.is_none() {
                self.set_row(key, &default_value.into(), &now)?;
            }
        }
        // On first boot, generate the UUID and set first_boot_ts.
        if self.read_db(UUID)?.is_none_or(|uuid| uuid.is_empty()) {
            let new_uuid = random_uuid();
            let boot_ts = number_to_string(date_now());
            self.write_db(UUID, &new_uuid)?;
            self.write_db(FIRST_BOOT, &boot_ts)?;
            let name = self.agent_name.clone();
            self.write_db(NAME, &name)?;
        }
        self.load_cache()
    }

    /// Counts a boot, marks the session as not cleanly shut down and notes whether the
    /// previous one crashed.
    pub fn record_boot(&mut self) -> Result<(), DbError> {
        self.boot_start_time = date_now();
        self.uptime_counted_until = self.boot_start_time;
        self.crash_detected = self.cached(CLEAN_SHUTDOWN).is_some_and(|v| *v == "false");
        self.increment(BOOT_COUNT, 1.0);
        self.set_cached(CLEAN_SHUTDOWN, "false");
        // Kept before it is overwritten: crash recovery measures the outage from there.
        let previous = self.number(LAST_ACTIVITY);
        self.previous_session_activity_ts = if previous.is_nan() { 0.0 } else { previous };
        self.set_cached(LAST_ACTIVITY, number_to_string(date_now()));
        self.flush()
    }

    pub fn was_crash(&self) -> bool {
        self.crash_detected
    }

    pub fn update_uptime(&mut self, delta_ms: f64) {
        self.increment(UPTIME, delta_ms);
        // The periodic caller passes "time since my last call", ending now.
        if self.boot_start_time > 0.0 {
            self.uptime_counted_until = date_now();
        }
    }

    pub fn record_activity(&mut self) {
        self.set_cached(LAST_ACTIVITY, number_to_string(date_now()));
    }

    pub fn increment_messages(&mut self) {
        self.increment(MESSAGES, 1.0);
    }

    pub fn increment_tasks(&mut self) {
        self.increment(TASKS, 1.0);
    }

    pub fn set_project_context(&mut self, path: impl Into<JsString>) {
        self.set_cached(PROJECT, path.into());
    }

    /// Adds the uptime not yet counted and marks the shutdown as clean.
    pub fn record_shutdown(&mut self) -> Result<(), DbError> {
        if self.boot_start_time > 0.0 {
            let delta = (date_now() - self.uptime_counted_until).max(0.0);
            self.increment(UPTIME, delta);
            self.boot_start_time = 0.0;
            self.uptime_counted_until = 0.0;
        }
        self.set_cached(CLEAN_SHUTDOWN, "true");
        self.flush()
    }

    /// The state from the in-memory cache: no SQLite reads.
    pub fn get_state(&self) -> IdentityState {
        let string = |key, default: &str| {
            self.cached(key)
                .map_or_else(|| default.to_owned(), JsString::to_string_lossy)
        };
        let number = |key| self.number(key);
        IdentityState {
            agent_uuid: string(UUID, ""),
            agent_name: string(NAME, DEFAULT_AGENT_NAME),
            first_boot_ts: number(FIRST_BOOT),
            boot_count: number(BOOT_COUNT),
            cumulative_uptime_ms: number(UPTIME),
            last_activity_ts: number(LAST_ACTIVITY),
            total_messages: number(MESSAGES),
            total_tasks: number(TASKS),
            project_context: self.cached(PROJECT).cloned().unwrap_or_default(),
            clean_shutdown: self.cached(CLEAN_SHUTDOWN).is_some_and(|v| *v == "true"),
            previous_session_activity_ts: (self.previous_session_activity_ts > 0.0)
                .then_some(self.previous_session_activity_ts),
        }
    }

    /// Writes every changed value.
    pub fn flush(&mut self) -> Result<(), DbError> {
        if self.dirty.is_empty() {
            return Ok(());
        }
        let now = iso_now()?;
        for key in &self.dirty {
            if let Some(value) = self.cached(key) {
                self.set_row(key, value, &now)?;
            }
        }
        self.dirty.clear();
        Ok(())
    }

    /// Flushes, then closes the database.
    pub fn close(&mut self) -> Result<(), DbError> {
        self.flush()?;
        self.stmt_get = None;
        self.stmt_set = None;
        if let Some(connection) = &self.connection {
            self.db.close(connection)?;
        }
        self.connection = None;
        Ok(())
    }

    fn load_cache(&mut self) -> Result<(), DbError> {
        let Some(connection) = &self.connection else {
            return Ok(());
        };
        let rows: Vec<Object> = self.db.with(connection, |c| {
            sb_sqlite::all(c, "SELECT key, value FROM identity_state", &[])
        })?;
        self.cache.clear();
        for row in rows {
            // Every reader has a `?? <default>`: a NULL is a key that is not there.
            if row.get("value") == Some(&Value::Null) {
                continue;
            }
            let key = text(row.get("key")).to_string_lossy();
            self.set_entry(&key, text(row.get("value")));
        }
        Ok(())
    }

    fn cached(&self, key: &str) -> Option<&JsString> {
        self.cache.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// `parseInt(cache.get(key) ?? "0", 10)`.
    fn number(&self, key: &str) -> f64 {
        self.cached(key)
            .map_or(0.0, |v| parse_int(&v.to_string_lossy(), 10))
    }

    fn set_entry(&mut self, key: &str, value: JsString) {
        match self.cache.iter_mut().find(|(k, _)| k == key) {
            Some(entry) => entry.1 = value,
            None => self.cache.push((key.to_owned(), value)),
        }
    }

    /// Sets a value in the cache and marks it for the next flush.
    fn set_cached(&mut self, key: &str, value: impl Into<JsString>) {
        self.set_entry(key, value.into());
        if !self.dirty.iter().any(|k| k == key) {
            self.dirty.push(key.to_owned());
        }
    }

    fn increment(&mut self, key: &str, by: f64) {
        let current = self.number(key);
        self.set_cached(key, number_to_string(current + by));
    }

    /// `this.stmtGet?.get(key)`.
    fn read_db(&self, key: &str) -> Result<Option<JsString>, DbError> {
        let Some(statement) = &self.stmt_get else {
            return Ok(None);
        };
        let params = [Value::from(key)];
        let row = self
            .db
            .with(statement, move |c| sb_sqlite::get(c, GET, &params))?;
        Ok(row.map(|row| text(row.get("value"))))
    }

    /// `this.stmtSet?.run(key, value, now)`.
    fn set_row(&self, key: &str, value: &JsString, now: &str) -> Result<(), DbError> {
        let Some(statement) = &self.stmt_set else {
            return Ok(());
        };
        let params = [
            Value::from(key),
            Value::from(value.clone()),
            Value::from(now),
        ];
        self.db
            .with(statement, move |c| sb_sqlite::run(c, SET, &params))?;
        Ok(())
    }

    fn write_db(&self, key: &str, value: &str) -> Result<(), DbError> {
        let now = iso_now()?;
        self.set_row(key, &value.into(), &now)
    }
}
