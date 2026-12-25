//! The budget ledger: `budget_entries`, its two later migrations and the retention of the
//! append-only ledgers.

use sb_js::json::{Object, Value};
use sb_sqlite::DbError;

use super::schema::{columns_of, transaction_on};
use super::{DaemonStorage, Migration, Result, number, or_null, text};
use crate::host::date_now;

const INSERT_BUDGET: &str =
    "INSERT INTO budget_entries (cost_usd, model, tokens_in, tokens_out, trigger_name, timestamp)
       VALUES (?, ?, ?, ?, ?, ?)";
const SUM_BUDGET: &str =
    "SELECT COALESCE(SUM(cost_usd), 0) AS total FROM budget_entries WHERE timestamp >= ?";

/// Prepared by `initialize`.
pub(super) const STATEMENTS: [(&str, &str); 2] =
    [("insertBudget", INSERT_BUDGET), ("sumBudget", SUM_BUDGET)];

const ADD_AGENT_ID: &str = "ALTER TABLE budget_entries ADD COLUMN agent_id TEXT DEFAULT NULL";
const AGENT_INDEX: &str =
    "CREATE INDEX IF NOT EXISTS idx_budget_agent ON budget_entries(agent_id, timestamp)";
const SUM_FOR_AGENT: &str = "SELECT COALESCE(SUM(cost_usd), 0) AS total FROM budget_entries WHERE agent_id = ? AND timestamp >= ?";
const SUM_BY_AGENT: &str = "SELECT agent_id, COALESCE(SUM(cost_usd), 0) AS total FROM budget_entries WHERE agent_id IS NOT NULL AND timestamp >= ? GROUP BY agent_id";

const ADD_SOURCE: &str = "ALTER TABLE budget_entries ADD COLUMN source TEXT DEFAULT 'daemon'";
const SOURCE_INDEX: &str =
    "CREATE INDEX IF NOT EXISTS idx_budget_source ON budget_entries(source, timestamp)";
const TASK_INDEX: &str =
    "CREATE INDEX IF NOT EXISTS idx_budget_task ON budget_entries(task_id, timestamp)";
const CAMPAIGN_INDEX: &str =
    "CREATE INDEX IF NOT EXISTS idx_budget_campaign ON budget_entries(campaign_id, timestamp)";
const SUM_FOR_TASK: &str = "SELECT COALESCE(SUM(cost_usd), 0) AS total, COUNT(*) AS entries FROM budget_entries WHERE task_id = ?";
const SUM_FOR_CAMPAIGN: &str = "SELECT COALESCE(SUM(cost_usd), 0) AS total, COUNT(*) AS entries FROM budget_entries WHERE campaign_id = ?";
const SUM_BY_SOURCE: &str = "SELECT source, COALESCE(SUM(cost_usd), 0) AS total FROM budget_entries WHERE timestamp >= ? GROUP BY source";
const SUM_FOR_SOURCE: &str = "SELECT COALESCE(SUM(cost_usd), 0) AS total FROM budget_entries WHERE source = ? AND timestamp >= ?";
const DAILY_HISTORY: &str = "SELECT date(timestamp / 1000, 'unixepoch') AS day, source, COALESCE(SUM(cost_usd), 0) AS total FROM budget_entries WHERE timestamp >= ? GROUP BY day, source ORDER BY day";
const INSERT_SOURCE_AGENT: &str = "INSERT INTO budget_entries (cost_usd, model, tokens_in, tokens_out, trigger_name, timestamp, agent_id, source, task_id, campaign_id) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)";
const INSERT_SOURCE: &str = "INSERT INTO budget_entries (cost_usd, model, tokens_in, tokens_out, trigger_name, timestamp, source, task_id, campaign_id) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)";

/// A `BudgetEntry` without its id.
#[derive(Clone, Debug, Default)]
pub struct BudgetEntryInsert {
    pub cost_usd: f64,
    pub model: Option<String>,
    pub tokens_in: Option<f64>,
    pub tokens_out: Option<f64>,
    pub trigger_name: Option<String>,
    pub timestamp: f64,
}

#[derive(Clone, Debug, Default)]
pub struct SourcedBudgetEntry {
    pub cost_usd: f64,
    pub model: Option<String>,
    pub tokens_in: Option<f64>,
    pub tokens_out: Option<f64>,
    pub trigger_name: Option<String>,
    pub timestamp: f64,
    pub source: String,
    pub agent_id: Option<String>,
    pub task_id: Option<String>,
    pub campaign_id: Option<String>,
}

/// What a task or a campaign cost. Zero entries means nothing was attributed to it, which is
/// not the same as costing nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BudgetTotal {
    pub total_usd: f64,
    pub entries: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DailySpend {
    pub day: Option<String>,
    pub source: Option<String>,
    pub total: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct LedgerRetention {
    pub notification_retention_ms: f64,
    pub deployment_retention_ms: f64,
    pub budget_retention_ms: f64,
    pub now: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrunedLedgers {
    pub notifications: f64,
    pub deployments: f64,
    pub budget_entries: f64,
}

impl DaemonStorage {
    pub fn insert_budget_entry(&self, entry: &BudgetEntryInsert) -> Result<()> {
        self.open_connection()?;
        let statement = self.statement("insertBudget", "run")?;
        let params = vec![
            entry.cost_usd.into(),
            or_null(entry.model.as_deref()),
            or_null(entry.tokens_in),
            or_null(entry.tokens_out),
            or_null(entry.trigger_name.as_deref()),
            entry.timestamp.into(),
        ];
        self.run_on(&statement, INSERT_BUDGET, params)?;
        Ok(())
    }

    fn total(
        &self,
        statement: &sb_sqlite::Handle,
        sql: &'static str,
        params: Vec<Value>,
    ) -> Result<f64> {
        let row = self.get_on(statement, sql, params)?.unwrap_or_default();
        Ok(number(&row, "total"))
    }

    /// The rolling window since `since_ms`.
    pub fn sum_budget_since(&self, since_ms: f64) -> Result<f64> {
        self.open_connection()?;
        let statement = self.statement("sumBudget", "get")?;
        self.total(&statement, SUM_BUDGET, vec![since_ms.into()])
    }

    /// Adds the `agent_id` column and prepares what reads it. Safe to call again.
    pub fn migrate_agent_budget(&self) -> Result<()> {
        let connection = self.open_connection()?;
        self.with(&connection, |c| {
            // Any failure is taken to mean the column is there.
            let _ = sb_sqlite::exec(c, ADD_AGENT_ID);
            sb_sqlite::exec(c, AGENT_INDEX)
        })?;
        self.prepare(&connection, "sumBudgetForAgent", SUM_FOR_AGENT)?;
        self.prepare(&connection, "sumBudgetGroupByAgent", SUM_BY_AGENT)
    }

    /// Adds the `source`, `task_id` and `campaign_id` columns and prepares what names them.
    /// Safe to call again.
    pub fn migrate_budget_source(&self) -> Result<()> {
        let connection = self.open_connection()?;
        self.with(&connection, |c| {
            let _ = sb_sqlite::exec(c, ADD_AGENT_ID);
            sb_sqlite::exec(c, AGENT_INDEX)?;
            let _ = sb_sqlite::exec(c, ADD_SOURCE);
            sb_sqlite::exec(c, SOURCE_INDEX)?;
            for column in ["task_id TEXT DEFAULT NULL", "campaign_id TEXT DEFAULT NULL"] {
                let _ = sb_sqlite::exec(
                    c,
                    &format!("ALTER TABLE budget_entries ADD COLUMN {column}"),
                );
            }
            sb_sqlite::exec(c, TASK_INDEX)?;
            sb_sqlite::exec(c, CAMPAIGN_INDEX)
        })?;
        for (name, sql) in [
            ("sumBudgetForTask", SUM_FOR_TASK),
            ("sumBudgetForCampaign", SUM_FOR_CAMPAIGN),
            ("sumBudgetBySource", SUM_BY_SOURCE),
            ("sumBudgetForSource", SUM_FOR_SOURCE),
            ("dailyHistory", DAILY_HISTORY),
            ("insertBudgetWithSourceAndAgent", INSERT_SOURCE_AGENT),
            ("insertBudgetWithSource", INSERT_SOURCE),
        ] {
            self.prepare(&connection, name, sql)?;
        }
        Ok(())
    }

    fn attributed(&self, name: &str, sql: &'static str, id: &str) -> Result<BudgetTotal> {
        self.open_connection()?;
        let statement = self.migrated(name, Migration::Source)?;
        let row = self
            .get_on(&statement, sql, vec![id.into()])?
            .unwrap_or_default();
        Ok(BudgetTotal {
            total_usd: number(&row, "total"),
            entries: number(&row, "entries"),
        })
    }

    pub fn sum_budget_for_task(&self, task_id: &str) -> Result<BudgetTotal> {
        self.attributed("sumBudgetForTask", SUM_FOR_TASK, task_id)
    }

    /// What every task of one campaign cost together.
    pub fn sum_budget_for_campaign(&self, campaign_id: &str) -> Result<BudgetTotal> {
        self.attributed("sumBudgetForCampaign", SUM_FOR_CAMPAIGN, campaign_id)
    }

    pub fn sum_budget_since_for_agent(&self, window_start: f64, agent_id: &str) -> Result<f64> {
        self.open_connection()?;
        let statement = self.migrated("sumBudgetForAgent", Migration::Agent)?;
        self.total(
            &statement,
            SUM_FOR_AGENT,
            vec![agent_id.into(), window_start.into()],
        )
    }

    /// Agent id to total, in the order the query gives them.
    pub fn sum_budget_group_by_agent(&self, window_start: f64) -> Result<Vec<(String, f64)>> {
        self.open_connection()?;
        let statement = self.migrated("sumBudgetGroupByAgent", Migration::Agent)?;
        let rows = self.all_on(&statement, SUM_BY_AGENT, vec![window_start.into()])?;
        Ok(rows
            .iter()
            .map(|row| (text(row, "agent_id"), number(row, "total")))
            .collect())
    }

    /// Source to total; a row without a source counts as the daemon's.
    pub fn sum_budget_by_source(&self, window_start: f64) -> Result<Object> {
        self.open_connection()?;
        let statement = self.migrated("sumBudgetBySource", Migration::Source)?;
        let rows = self.all_on(&statement, SUM_BY_SOURCE, vec![window_start.into()])?;
        let mut result = Object::new();
        for row in &rows {
            let source = super::js_text(row, "source").unwrap_or_else(|| "daemon".into());
            // Assigning a number to `__proto__` does nothing.
            if source != "__proto__" {
                result.insert(source, number(row, "total"));
            }
        }
        Ok(result)
    }

    pub fn sum_budget_for_source(&self, source: &str, window_start: f64) -> Result<f64> {
        self.open_connection()?;
        let statement = self.migrated("sumBudgetForSource", Migration::Source)?;
        self.total(
            &statement,
            SUM_FOR_SOURCE,
            vec![source.into(), window_start.into()],
        )
    }

    /// Spend by day and source since `window_start`.
    pub fn get_daily_history(&self, window_start: f64) -> Result<Vec<DailySpend>> {
        self.open_connection()?;
        let statement = self.migrated("dailyHistory", Migration::Source)?;
        let rows = self.all_on(&statement, DAILY_HISTORY, vec![window_start.into()])?;
        Ok(rows
            .iter()
            .map(|row| DailySpend {
                day: super::optional_text(row, "day"),
                source: super::optional_text(row, "source"),
                total: number(row, "total"),
            })
            .collect())
    }

    pub fn insert_budget_entry_with_source(&self, entry: &SourcedBudgetEntry) -> Result<()> {
        self.open_connection()?;
        let agent = entry.agent_id.as_deref().filter(|id| !id.is_empty());
        let (name, sql) = if agent.is_some() {
            ("insertBudgetWithSourceAndAgent", INSERT_SOURCE_AGENT)
        } else {
            ("insertBudgetWithSource", INSERT_SOURCE)
        };
        let statement = self.migrated(name, Migration::Source)?;
        let mut params: Vec<Value> = vec![
            entry.cost_usd.into(),
            or_null(entry.model.as_deref()),
            or_null(entry.tokens_in),
            or_null(entry.tokens_out),
            or_null(entry.trigger_name.as_deref()),
            entry.timestamp.into(),
        ];
        params.extend(agent.map(Value::from));
        params.push(entry.source.as_str().into());
        params.push(or_null(entry.task_id.as_deref()));
        params.push(or_null(entry.campaign_id.as_deref()));
        self.run_on(&statement, sql, params)?;
        Ok(())
    }

    /// Retention for the append-only daemon ledgers: notification history, settled (or
    /// long-abandoned proposed) deployment log rows, and budget entries older than every
    /// reporting window. Budget rows of a campaign are kept at any age.
    pub fn prune_ledgers(&self, opts: LedgerRetention) -> Result<PrunedLedgers> {
        let connection = self.open_connection()?;
        let now = opts.now.unwrap_or_else(date_now);
        self.with(&connection, move |c| {
            let has_campaign_column = columns_of(c, "budget_entries")?.contains("campaign_id");
            transaction_on(c, "BEGIN", || {
                let delete = |sql: &str, cutoff: f64| -> std::result::Result<f64, DbError> {
                    Ok(sb_sqlite::run(c, sql, &[cutoff.into()])? as f64)
                };
                Ok(PrunedLedgers {
                    notifications: delete(
                        "DELETE FROM notification_history WHERE created_at < ?",
                        now - opts.notification_retention_ms,
                    )?,
                    deployments: delete(
                        "DELETE FROM deployment_log WHERE proposed_at < ? AND status IN
           ('proposed', 'completed', 'failed', 'rollback_completed', 'rollback_failed', 'cancelled', 'post_verify_failed')",
                        now - opts.deployment_retention_ms,
                    )?,
                    budget_entries: delete(
                        if has_campaign_column {
                            "DELETE FROM budget_entries WHERE timestamp < ? AND campaign_id IS NULL"
                        } else {
                            "DELETE FROM budget_entries WHERE timestamp < ?"
                        },
                        now - opts.budget_retention_ms,
                    )?,
                })
            })
        })
    }
}
