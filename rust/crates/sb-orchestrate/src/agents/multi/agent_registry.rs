//! `agents/multi/agent-registry.ts`: the persisted state of agent instances.

use std::cell::Cell;

use sb_contracts::AppError;
use sb_contracts::agents::multi::agent_types::{AgentId, AgentInstance, AgentStatus};
use sb_contracts::channels::channel_messages_interface::ChannelType;
use sb_js::json::{Object, Value};
use sb_sqlite::{Db, DbError, Handle};

use crate::agents::multi::delegation::delegation_log::app_error;

const AGENTS_SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS agents (
  id TEXT PRIMARY KEY,
  key TEXT NOT NULL UNIQUE,
  channel_type TEXT NOT NULL,
  chat_id TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'active',
  created_at INTEGER NOT NULL,
  last_activity INTEGER NOT NULL,
  budget_cap_usd REAL NOT NULL,
  memory_entry_count INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_agents_key ON agents(key);
CREATE INDEX IF NOT EXISTS idx_agents_status ON agents(status);
";

const UPSERT: &str = "INSERT INTO agents (id, key, channel_type, chat_id, status, created_at, last_activity, budget_cap_usd, memory_entry_count)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
       ON CONFLICT(key) DO UPDATE SET
         chat_id = excluded.chat_id,
         status = excluded.status,
         last_activity = excluded.last_activity,
         budget_cap_usd = excluded.budget_cap_usd,
         memory_entry_count = excluded.memory_entry_count";
const GET_BY_KEY: &str = "SELECT * FROM agents WHERE key = ?";
const GET_BY_ID: &str = "SELECT * FROM agents WHERE id = ?";
const GET_ALL: &str = "SELECT * FROM agents ORDER BY created_at ASC";
const UPDATE_STATUS: &str = "UPDATE agents SET status = ? WHERE id = ?";
const UPDATE_LAST_ACTIVITY: &str = "UPDATE agents SET last_activity = ? WHERE id = ?";
const UPDATE_MEMORY_COUNT: &str = "UPDATE agents SET memory_entry_count = ? WHERE id = ?";
const COUNT: &str = "SELECT COUNT(*) AS cnt FROM agents";

pub struct AgentRegistry {
    db: Db,
    handle: Handle,
    prepared: Cell<bool>,
}

fn text(row: &Object, key: &str) -> String {
    match row.get(key) {
        Some(Value::String(s)) => s.to_string_lossy(),
        Some(Value::Number(n)) => sb_js::number::number_to_string(*n),
        _ => String::new(),
    }
}

fn number(row: &Object, key: &str) -> f64 {
    row.get(key).and_then(Value::as_number).unwrap_or(0.0)
}

fn row_to_agent(row: &Object) -> AgentInstance {
    AgentInstance {
        id: text(row, "id"),
        key: text(row, "key"),
        channel_type: ChannelType::from(text(row, "channel_type").as_str()),
        chat_id: text(row, "chat_id"),
        // Only the four members are ever written; anything else in a row reads as stopped.
        status: AgentStatus::parse(&text(row, "status")).unwrap_or(AgentStatus::Stopped),
        created_at: number(row, "created_at"),
        last_activity: number(row, "last_activity"),
        budget_cap_usd: number(row, "budget_cap_usd"),
        memory_entry_count: number(row, "memory_entry_count"),
    }
}

impl AgentRegistry {
    pub fn new(db: Db, handle: Handle) -> Self {
        AgentRegistry {
            db,
            handle,
            prepared: Cell::new(false),
        }
    }

    fn with<R: Send + 'static>(
        &self,
        job: impl FnOnce(&sb_sqlite::Connection) -> Result<R, DbError> + Send + 'static,
    ) -> Result<R, AppError> {
        self.db.with(&self.handle, job).map_err(app_error)
    }

    /// Creates the agents table and prepares the statements.
    pub fn initialize(&self) -> Result<(), AppError> {
        self.with(|c| {
            sb_sqlite::exec(c, AGENTS_SCHEMA_SQL)?;
            for sql in [
                UPSERT,
                GET_BY_KEY,
                GET_BY_ID,
                GET_ALL,
                UPDATE_STATUS,
                UPDATE_LAST_ACTIVITY,
                UPDATE_MEMORY_COUNT,
                COUNT,
            ] {
                sb_sqlite::check(c, sql)?;
            }
            Ok(())
        })?;
        self.prepared.set(true);
        Ok(())
    }

    /// `this.stmts.<name>!`, about to have `method` read from it.
    fn statement(&self, method: &str) -> Result<(), AppError> {
        if self.prepared.get() {
            return Ok(());
        }
        let mut error = AppError::new(format!(
            "Cannot read properties of undefined (reading '{method}')"
        ));
        error.name = "TypeError".to_owned();
        Err(error)
    }

    fn run(&self, sql: &'static str, params: Vec<Value>) -> Result<(), AppError> {
        self.statement("run")?;
        self.with(move |c| sb_sqlite::run(c, sql, &params).map(|_| ()))
    }

    fn get(&self, sql: &'static str, params: Vec<Value>) -> Result<Option<Object>, AppError> {
        self.statement("get")?;
        self.with(move |c| sb_sqlite::get(c, sql, &params))
    }

    /// Inserts, or updates on a key conflict.
    pub fn upsert(&self, agent: &AgentInstance) -> Result<(), AppError> {
        self.run(
            UPSERT,
            vec![
                agent.id.as_str().into(),
                agent.key.as_str().into(),
                agent.channel_type.as_str().into(),
                agent.chat_id.as_str().into(),
                agent.status.as_str().into(),
                agent.created_at.into(),
                agent.last_activity.into(),
                agent.budget_cap_usd.into(),
                agent.memory_entry_count.into(),
            ],
        )
    }

    pub fn get_by_key(&self, key: &str) -> Result<Option<AgentInstance>, AppError> {
        Ok(self
            .get(GET_BY_KEY, vec![key.into()])?
            .map(|row| row_to_agent(&row)))
    }

    pub fn get_by_id(&self, id: &str) -> Result<Option<AgentInstance>, AppError> {
        Ok(self
            .get(GET_BY_ID, vec![id.into()])?
            .map(|row| row_to_agent(&row)))
    }

    pub fn get_all(&self) -> Result<Vec<AgentInstance>, AppError> {
        self.statement("all")?;
        let rows = self.with(|c| sb_sqlite::all(c, GET_ALL, &[]))?;
        Ok(rows.iter().map(row_to_agent).collect())
    }

    pub fn update_status(&self, id: &AgentId, status: AgentStatus) -> Result<(), AppError> {
        self.run(
            UPDATE_STATUS,
            vec![status.as_str().into(), id.as_str().into()],
        )
    }

    pub fn update_last_activity(&self, id: &AgentId, timestamp: f64) -> Result<(), AppError> {
        self.run(
            UPDATE_LAST_ACTIVITY,
            vec![timestamp.into(), id.as_str().into()],
        )
    }

    pub fn update_memory_count(&self, id: &AgentId, count: f64) -> Result<(), AppError> {
        self.run(UPDATE_MEMORY_COUNT, vec![count.into(), id.as_str().into()])
    }

    pub fn count(&self) -> Result<f64, AppError> {
        let row = self.get(COUNT, Vec::new())?.unwrap_or_default();
        Ok(number(&row, "cnt"))
    }
}
