//! The budget part of `daemon/daemon-storage.ts`, for tests: `DaemonStorage` itself is a later
//! unit. SQL and order of statements are the original's; numbers bind as doubles.

use std::cell::{Cell, RefCell};

use sb_budget::budget::budget_config_store::BudgetConfigStorage;
use sb_budget::budget::owner::OwnerRow;
use sb_budget::budget::reservations::ReservationRow;
use sb_budget::budget::unified_budget_manager::{
    BudgetEntry, BudgetStorage, DailyHistoryRow, StorageCapabilities,
};
use sb_budget::daemon::budget::budget_tracker::{TrackerEntry, TrackerStorage};
use sb_contracts::AppError;
use sb_js::json::{Object, Value};
use sb_sqlite::{Db, DbError, Handle, all, exec, get, run};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS budget_entries (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  cost_usd REAL NOT NULL,
  model TEXT,
  tokens_in INTEGER,
  tokens_out INTEGER,
  trigger_name TEXT,
  timestamp INTEGER NOT NULL,
  agent_id TEXT DEFAULT NULL,
  source TEXT DEFAULT 'daemon',
  task_id TEXT DEFAULT NULL,
  campaign_id TEXT DEFAULT NULL
);
CREATE TABLE IF NOT EXISTS daemon_state (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS budget_config (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS budget_reservations (
  id TEXT PRIMARY KEY,
  source TEXT NOT NULL,
  source_id TEXT,
  estimate_usd REAL NOT NULL,
  charged_usd REAL NOT NULL DEFAULT 0,
  owner_pid INTEGER NOT NULL,
  owner_host TEXT,
  created_at INTEGER NOT NULL,
  claim_seq INTEGER,
  last_activity_at INTEGER,
  owner_generation TEXT DEFAULT NULL,
  reconciled_at INTEGER DEFAULT NULL
);
CREATE INDEX IF NOT EXISTS idx_budget_reservations_owner ON budget_reservations(owner_pid);
CREATE TABLE IF NOT EXISTS budget_claim_seq (
  id INTEGER PRIMARY KEY AUTOINCREMENT
);
CREATE TABLE IF NOT EXISTS budget_owners (
  owner_host TEXT NOT NULL DEFAULT '',
  owner_pid INTEGER NOT NULL,
  owner_generation TEXT NOT NULL,
  heartbeat_at INTEGER NOT NULL,
  registered_seq INTEGER,
  registered_at INTEGER,
  PRIMARY KEY (owner_host, owner_pid)
);
";

const PRUNE_OWNERS: &str = "DELETE FROM budget_owners WHERE heartbeat_at < ?
         AND owner_pid NOT IN (SELECT owner_pid FROM budget_reservations WHERE reconciled_at IS NULL)";

fn app(error: DbError) -> AppError {
    let mut thrown = AppError::new(error.message().to_owned());
    thrown.name = error.name().to_owned();
    thrown.code = error.code().map(str::to_owned);
    thrown
}

fn n(value: f64) -> Value {
    Value::Number(value)
}

fn s(value: &str) -> Value {
    Value::from(value)
}

fn opt_n(value: Option<f64>) -> Value {
    value.map_or(Value::Null, Value::Number)
}

fn opt_s(value: Option<&str>) -> Value {
    value.map_or(Value::Null, Value::from)
}

fn number(row: &Object, key: &str) -> Option<f64> {
    match row.get(key) {
        Some(Value::Number(v)) => Some(*v),
        _ => None,
    }
}

fn text(row: &Object, key: &str) -> Option<String> {
    match row.get(key) {
        Some(Value::String(v)) => Some(v.to_string_lossy()),
        _ => None,
    }
}

/// A fault a test puts in one operation, as `vi.spyOn(...).mockImplementation` does.
pub type Hook = Box<dyn FnOnce(&DaemonStorage)>;

pub struct DaemonStorage {
    db: Db,
    handle: Handle,
    /// Operations taken away, as a test's adapter without them.
    pub capabilities: Cell<StorageCapabilities>,
    /// The next `upsert_budget_reservation` fails with this.
    pub fail_upsert: RefCell<Option<String>>,
    /// The next transaction fails with this after its work, and rolls back.
    pub fail_commit: RefCell<Option<String>>,
    /// The next rollback is made and then fails with this.
    pub fail_rollback: RefCell<Option<String>>,
    /// The next claim is made and then fails with this.
    pub fail_reconcile: RefCell<Option<String>>,
    /// Runs once, after the next listing has been read.
    pub after_list: RefCell<Option<Hook>>,
    /// Runs once, inside the next upsert, before the row is written.
    pub before_upsert: RefCell<Option<Hook>>,
}

impl DaemonStorage {
    pub fn open(path: &str) -> Self {
        let db = Db::spawn().unwrap();
        let handle = db.open(path).unwrap();
        db.with(&handle, |c| {
            exec(c, "PRAGMA journal_mode = WAL")?;
            exec(c, "PRAGMA synchronous = NORMAL")?;
            exec(c, "PRAGMA busy_timeout = 5000")?;
            exec(c, "PRAGMA foreign_keys = ON")?;
            exec(c, SCHEMA)
        })
        .unwrap();
        Self {
            db,
            handle,
            capabilities: Cell::new(StorageCapabilities::ALL),
            fail_upsert: RefCell::new(None),
            fail_commit: RefCell::new(None),
            fail_rollback: RefCell::new(None),
            fail_reconcile: RefCell::new(None),
            after_list: RefCell::new(None),
            before_upsert: RefCell::new(None),
        }
    }

    pub fn exec(&self, sql: &str) -> Result<(), AppError> {
        let sql = sql.to_owned();
        self.db
            .with(&self.handle, move |c| exec(c, &sql))
            .map_err(app)
    }

    pub fn run(&self, sql: &str, params: Vec<Value>) -> Result<usize, AppError> {
        let sql = sql.to_owned();
        self.db
            .with(&self.handle, move |c| run(c, &sql, &params))
            .map_err(app)
    }

    pub fn all(&self, sql: &str, params: Vec<Value>) -> Result<Vec<Object>, AppError> {
        let sql = sql.to_owned();
        self.db
            .with(&self.handle, move |c| all(c, &sql, &params))
            .map_err(app)
    }

    fn get(&self, sql: &str, params: Vec<Value>) -> Result<Option<Object>, AppError> {
        let sql = sql.to_owned();
        self.db
            .with(&self.handle, move |c| get(c, &sql, &params))
            .map_err(app)
    }

    fn total(&self, sql: &str, params: Vec<Value>) -> Result<f64, AppError> {
        Ok(self
            .get(sql, params)?
            .and_then(|row| number(&row, "total"))
            .unwrap_or(0.0))
    }

    /// `sumBudgetForTask` / `sumBudgetForCampaign`: (total, entries).
    pub fn sum_for(&self, column: &str, id: &str) -> (f64, f64) {
        let row = self
            .get(
                &format!("SELECT COALESCE(SUM(cost_usd), 0) AS total, COUNT(*) AS entries FROM budget_entries WHERE {column} = ?"),
                vec![s(id)],
            )
            .unwrap()
            .unwrap();
        (
            number(&row, "total").unwrap(),
            number(&row, "entries").unwrap(),
        )
    }

    fn next_claim_seq(&self) -> Result<f64, AppError> {
        self.run("INSERT INTO budget_claim_seq DEFAULT VALUES", Vec::new())?;
        let seq = self
            .get("SELECT last_insert_rowid() AS seq", Vec::new())?
            .and_then(|row| number(&row, "seq"))
            .unwrap_or(0.0);
        self.run("DELETE FROM budget_claim_seq WHERE id = ?", vec![n(seq)])?;
        Ok(seq)
    }
}

impl BudgetConfigStorage for DaemonStorage {
    fn set_budget_config(&self, key: &str, value: &str) -> Result<(), AppError> {
        self.run(
            "INSERT OR REPLACE INTO budget_config (key, value, updated_at) VALUES (?, ?, ?)",
            vec![s(key), s(value), n(sb_rt::date_now())],
        )?;
        Ok(())
    }

    fn get_all_budget_config(&self) -> Result<Object, AppError> {
        let mut out = Object::new();
        for row in self.all("SELECT key, value FROM budget_config", Vec::new())? {
            out.insert(
                text(&row, "key").unwrap_or_default(),
                row.get("value").cloned().unwrap_or_default(),
            );
        }
        Ok(out)
    }
}

impl BudgetStorage for DaemonStorage {
    fn capabilities(&self) -> StorageCapabilities {
        self.capabilities.get()
    }

    fn budget_transaction(
        &self,
        work: &mut dyn FnMut() -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        self.exec("BEGIN IMMEDIATE")?;
        let mut done = work();
        if done.is_ok()
            && let Some(message) = self.fail_commit.take()
        {
            done = Err(AppError::new(message));
        }
        let done = done.and_then(|()| self.exec("COMMIT"));
        if done.is_err() {
            self.exec("ROLLBACK")?;
            if let Some(message) = self.fail_rollback.take() {
                return Err(AppError::new(message));
            }
        }
        done
    }

    fn insert_budget_entry(&self, entry: BudgetEntry) -> Result<(), AppError> {
        TrackerStorage::insert_budget_entry(
            self,
            TrackerEntry {
                cost_usd: entry.cost_usd,
                model: entry.model,
                tokens_in: entry.tokens_in,
                tokens_out: entry.tokens_out,
                trigger_name: entry.trigger_name,
                timestamp: entry.timestamp,
            },
        )
    }

    fn insert_budget_entry_with_source(&self, entry: BudgetEntry) -> Result<(), AppError> {
        let mut params = vec![
            n(entry.cost_usd),
            opt_s(entry.model.as_deref()),
            opt_n(entry.tokens_in),
            opt_n(entry.tokens_out),
            opt_s(entry.trigger_name.as_deref()),
            n(entry.timestamp),
        ];
        let agent = entry.agent_id.as_deref().filter(|a| !a.is_empty());
        if let Some(agent) = agent {
            params.push(s(agent));
        }
        params.extend([
            s(&entry.source),
            opt_s(entry.task_id.as_deref()),
            opt_s(entry.campaign_id.as_deref()),
        ]);
        let sql = if agent.is_some() {
            "INSERT INTO budget_entries (cost_usd, model, tokens_in, tokens_out, trigger_name, timestamp, agent_id, source, task_id, campaign_id) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
        } else {
            "INSERT INTO budget_entries (cost_usd, model, tokens_in, tokens_out, trigger_name, timestamp, source, task_id, campaign_id) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)"
        };
        self.run(sql, params)?;
        Ok(())
    }

    fn sum_budget_since(&self, window_start: f64) -> Result<f64, AppError> {
        TrackerStorage::sum_budget_since(self, window_start)
    }

    fn sum_budget_by_source(&self, window_start: f64) -> Result<Object, AppError> {
        let mut out = Object::new();
        for row in self.all(
            "SELECT source, COALESCE(SUM(cost_usd), 0) AS total FROM budget_entries WHERE timestamp >= ? GROUP BY source",
            vec![n(window_start)],
        )? {
            out.insert(
                text(&row, "source").unwrap_or_else(|| "daemon".to_owned()),
                row.get("total").cloned().unwrap_or_default(),
            );
        }
        Ok(out)
    }

    fn sum_budget_for_source(&self, source: &str, window_start: f64) -> Result<f64, AppError> {
        TrackerStorage::sum_budget_for_source(self, source, window_start)
    }

    fn sum_budget_since_for_agent(
        &self,
        window_start: f64,
        agent_id: &str,
    ) -> Result<f64, AppError> {
        self.total(
            "SELECT COALESCE(SUM(cost_usd), 0) AS total FROM budget_entries WHERE agent_id = ? AND timestamp >= ?",
            vec![s(agent_id), n(window_start)],
        )
    }

    fn get_daily_history(&self, window_start: f64) -> Result<Vec<DailyHistoryRow>, AppError> {
        Ok(self
            .all(
                "SELECT date(timestamp / 1000, 'unixepoch') AS day, source, COALESCE(SUM(cost_usd), 0) AS total FROM budget_entries WHERE timestamp >= ? GROUP BY day, source ORDER BY day",
                vec![n(window_start)],
            )?
            .iter()
            .map(|row| DailyHistoryRow {
                day: text(row, "day").unwrap_or_default(),
                source: text(row, "source"),
                total: number(row, "total").unwrap_or(0.0),
            })
            .collect())
    }

    fn upsert_budget_reservation(&self, row: ReservationRow) -> Result<(), AppError> {
        if let Some(message) = self.fail_upsert.take() {
            return Err(AppError::new(message));
        }
        if let Some(hook) = self.before_upsert.take() {
            hook(self);
        }
        let existing = self.get(
            "SELECT claim_seq FROM budget_reservations WHERE id = ?",
            vec![s(&row.id)],
        )?;
        let seq = match existing {
            None => Some(self.next_claim_seq()?),
            Some(found) => number(&found, "claim_seq"),
        };
        self.run(
            "INSERT INTO budget_reservations (id, source, source_id, estimate_usd, charged_usd, owner_pid, created_at, last_activity_at, owner_generation, owner_host, claim_seq)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
       ON CONFLICT(id) DO UPDATE SET estimate_usd = excluded.estimate_usd, charged_usd = excluded.charged_usd, last_activity_at = excluded.last_activity_at",
            vec![
                s(&row.id),
                s(&row.source),
                opt_s(row.source_id.as_deref()),
                n(row.estimate_usd),
                n(row.charged_usd),
                n(row.owner_pid),
                n(row.created_at),
                opt_n(row.last_activity_at),
                opt_s(row.owner_generation.as_deref()),
                opt_s(row.owner_host.as_deref()),
                opt_n(seq),
            ],
        )?;
        Ok(())
    }

    fn charge_budget_reservation(
        &self,
        id: &str,
        charged_usd: f64,
        last_activity_at: f64,
    ) -> Result<(), AppError> {
        self.run(
            "UPDATE budget_reservations SET charged_usd = ?, last_activity_at = ? WHERE id = ?",
            vec![n(charged_usd), n(last_activity_at), s(id)],
        )?;
        Ok(())
    }

    fn delete_budget_reservation(&self, id: &str) -> Result<(), AppError> {
        self.run("DELETE FROM budget_reservations WHERE id = ?", vec![s(id)])?;
        Ok(())
    }

    fn reconcile_budget_reservation(&self, id: &str, now: f64) -> Result<bool, AppError> {
        let changes = self.run(
            "UPDATE budget_reservations SET reconciled_at = ? WHERE id = ? AND reconciled_at IS NULL",
            vec![n(now), s(id)],
        )?;
        if let Some(message) = self.fail_reconcile.take() {
            return Err(AppError::new(message));
        }
        Ok(changes == 1)
    }

    fn list_budget_reservations(&self) -> Result<Vec<ReservationRow>, AppError> {
        let rows = self
            .all(
                "SELECT * FROM budget_reservations ORDER BY created_at ASC",
                Vec::new(),
            )?
            .iter()
            .map(|r| ReservationRow {
                id: text(r, "id").unwrap_or_default(),
                source: text(r, "source").unwrap_or_default(),
                source_id: text(r, "source_id"),
                estimate_usd: number(r, "estimate_usd").unwrap_or(0.0),
                charged_usd: number(r, "charged_usd").unwrap_or(0.0),
                owner_pid: number(r, "owner_pid").unwrap_or(0.0),
                owner_generation: text(r, "owner_generation"),
                owner_host: text(r, "owner_host"),
                created_at: number(r, "created_at").unwrap_or(0.0),
                claim_seq: number(r, "claim_seq"),
                last_activity_at: number(r, "last_activity_at"),
                reconciled_at: number(r, "reconciled_at"),
            })
            .collect();
        if let Some(hook) = self.after_list.take() {
            hook(self);
        }
        Ok(rows)
    }

    fn touch_budget_owner(
        &self,
        owner_pid: f64,
        owner_generation: &str,
        now: f64,
        owner_host: &str,
    ) -> Result<(), AppError> {
        let existing = self.get(
            "SELECT owner_generation, registered_seq FROM budget_owners WHERE owner_host = ? AND owner_pid = ?",
            vec![s(owner_host), n(owner_pid)],
        )?;
        let seq = match existing {
            Some(row) if text(&row, "owner_generation").as_deref() == Some(owner_generation) => {
                number(&row, "registered_seq")
            }
            _ => Some(self.next_claim_seq()?),
        };
        self.run(
            "INSERT INTO budget_owners (owner_host, owner_pid, owner_generation, heartbeat_at, registered_seq, registered_at) VALUES (?, ?, ?, ?, ?, ?)
       ON CONFLICT(owner_host, owner_pid) DO UPDATE SET
         owner_generation = excluded.owner_generation,
         heartbeat_at = excluded.heartbeat_at,
         registered_seq = excluded.registered_seq,
         registered_at = CASE WHEN budget_owners.owner_generation = excluded.owner_generation
           THEN budget_owners.registered_at
           ELSE excluded.registered_at END",
            vec![
                s(owner_host),
                n(owner_pid),
                s(owner_generation),
                n(now),
                opt_n(seq),
                n(now),
            ],
        )?;
        Ok(())
    }

    fn list_budget_owners(&self) -> Result<Vec<OwnerRow>, AppError> {
        Ok(self
            .all("SELECT * FROM budget_owners", Vec::new())?
            .iter()
            .map(|r| OwnerRow {
                owner_pid: number(r, "owner_pid").unwrap_or(0.0),
                owner_generation: text(r, "owner_generation").unwrap_or_default(),
                heartbeat_at: number(r, "heartbeat_at").unwrap_or(0.0),
                registered_at: number(r, "registered_at"),
                registered_seq: number(r, "registered_seq"),
                owner_host: text(r, "owner_host").filter(|h| !h.is_empty()),
            })
            .collect())
    }

    fn prune_budget_owners(&self, heartbeat_before: f64) -> Result<(), AppError> {
        self.run(PRUNE_OWNERS, vec![n(heartbeat_before)])?;
        Ok(())
    }
}

impl TrackerStorage for DaemonStorage {
    fn insert_budget_entry(&self, entry: TrackerEntry) -> Result<(), AppError> {
        self.run(
            "INSERT INTO budget_entries (cost_usd, model, tokens_in, tokens_out, trigger_name, timestamp)
       VALUES (?, ?, ?, ?, ?, ?)",
            vec![
                n(entry.cost_usd),
                opt_s(entry.model.as_deref()),
                opt_n(entry.tokens_in),
                opt_n(entry.tokens_out),
                opt_s(entry.trigger_name.as_deref()),
                n(entry.timestamp),
            ],
        )?;
        Ok(())
    }

    fn sum_budget_since(&self, since_ms: f64) -> Result<f64, AppError> {
        self.total(
            "SELECT COALESCE(SUM(cost_usd), 0) AS total FROM budget_entries WHERE timestamp >= ?",
            vec![n(since_ms)],
        )
    }

    fn sum_budget_for_source(&self, source: &str, window_start: f64) -> Result<f64, AppError> {
        self.total(
            "SELECT COALESCE(SUM(cost_usd), 0) AS total FROM budget_entries WHERE source = ? AND timestamp >= ?",
            vec![s(source), n(window_start)],
        )
    }

    fn set_daemon_state(&self, key: &str, value: &str) -> Result<(), AppError> {
        self.run(
            "INSERT OR REPLACE INTO daemon_state (key, value, updated_at) VALUES (?, ?, ?)",
            vec![s(key), s(value), n(sb_rt::date_now())],
        )?;
        Ok(())
    }

    fn get_daemon_state(&self, key: &str) -> Result<Option<String>, AppError> {
        Ok(self
            .get("SELECT * FROM daemon_state WHERE key = ?", vec![s(key)])?
            .and_then(|row| text(&row, "value")))
    }
}
