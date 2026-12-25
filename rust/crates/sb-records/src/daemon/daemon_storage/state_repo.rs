//! Circuit breaker state, the daemon's key-value state, budget config and settings overrides.

use sb_contracts::daemon::daemon_types::CircuitState;
use sb_js::json::{Object, Value};

use super::{DaemonStorage, Result, number, optional_number, optional_text, or_null, text};
use crate::host::date_now;

const UPSERT_CIRCUIT: &str = "INSERT OR REPLACE INTO circuit_breaker_state (trigger_name, state, consecutive_failures, last_failure_time, cooldown_ms, updated_at)
       VALUES (?, ?, ?, ?, ?, ?)";
const ALL_CIRCUITS: &str = "SELECT * FROM circuit_breaker_state ORDER BY trigger_name";
const SET_STATE: &str =
    "INSERT OR REPLACE INTO daemon_state (key, value, updated_at) VALUES (?, ?, ?)";
const GET_STATE: &str = "SELECT * FROM daemon_state WHERE key = ?";
const GET_BUDGET_CONFIG: &str = "SELECT value FROM budget_config WHERE key = ?";
const SET_BUDGET_CONFIG: &str =
    "INSERT OR REPLACE INTO budget_config (key, value, updated_at) VALUES (?, ?, ?)";
const ALL_BUDGET_CONFIG: &str = "SELECT key, value FROM budget_config";
const GET_OVERRIDE: &str = "SELECT value FROM settings_overrides WHERE key = ? AND scope = ?";
const SET_OVERRIDE: &str =
    "INSERT OR REPLACE INTO settings_overrides (key, scope, value, updated_at) VALUES (?, ?, ?, ?)";

/// Prepared by `initialize`.
pub(super) const STATEMENTS: [(&str, &str); 4] = [
    ("upsertCircuit", UPSERT_CIRCUIT),
    ("allCircuits", ALL_CIRCUITS),
    ("setState", SET_STATE),
    ("getState", GET_STATE),
];
pub(super) const CONFIG_STATEMENTS: [(&str, &str); 5] = [
    ("getBudgetConfig", GET_BUDGET_CONFIG),
    ("setBudgetConfig", SET_BUDGET_CONFIG),
    ("getAllBudgetConfig", ALL_BUDGET_CONFIG),
    ("getSettingsOverride", GET_OVERRIDE),
    ("setSettingsOverride", SET_OVERRIDE),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CircuitSnapshot {
    pub state: CircuitState,
    pub consecutive_failures: f64,
    pub last_failure_time: Option<f64>,
    pub cooldown_ms: f64,
}

impl DaemonStorage {
    pub fn upsert_circuit_state(
        &self,
        trigger_name: &str,
        state: CircuitState,
        consecutive_failures: f64,
        last_failure_time: Option<f64>,
        cooldown_ms: f64,
    ) -> Result<()> {
        self.open_connection()?;
        let statement = self.statement("upsertCircuit", "run")?;
        let params = vec![
            trigger_name.into(),
            state.as_str().into(),
            consecutive_failures.into(),
            or_null(last_failure_time),
            cooldown_ms.into(),
            date_now().into(),
        ];
        self.run_on(&statement, UPSERT_CIRCUIT, params)?;
        Ok(())
    }

    /// Trigger name to state, ordered by name.
    pub fn get_all_circuit_states(&self) -> Result<Vec<(String, CircuitSnapshot)>> {
        self.open_connection()?;
        let statement = self.statement("allCircuits", "all")?;
        let rows = self.all_on(&statement, ALL_CIRCUITS, Vec::new())?;
        Ok(rows
            .iter()
            .map(|row| {
                let snapshot = CircuitSnapshot {
                    // A state the breaker does not write reads as closed.
                    state: CircuitState::parse(&text(row, "state")).unwrap_or(CircuitState::Closed),
                    consecutive_failures: number(row, "consecutive_failures"),
                    last_failure_time: optional_number(row, "last_failure_time"),
                    cooldown_ms: number(row, "cooldown_ms"),
                };
                (text(row, "trigger_name"), snapshot)
            })
            .collect())
    }

    pub fn set_daemon_state(&self, key: &str, value: &str) -> Result<()> {
        self.open_connection()?;
        let statement = self.statement("setState", "run")?;
        self.run_on(
            &statement,
            SET_STATE,
            vec![key.into(), value.into(), date_now().into()],
        )?;
        Ok(())
    }

    fn value_of(
        &self,
        name: &str,
        sql: &'static str,
        params: Vec<Value>,
    ) -> Result<Option<String>> {
        self.open_connection()?;
        let statement = self.statement(name, "get")?;
        Ok(self
            .get_on(&statement, sql, params)?
            .and_then(|row| optional_text(&row, "value")))
    }

    pub fn get_daemon_state(&self, key: &str) -> Result<Option<String>> {
        self.value_of("getState", GET_STATE, vec![key.into()])
    }

    pub fn get_budget_config(&self, key: &str) -> Result<Option<String>> {
        self.value_of("getBudgetConfig", GET_BUDGET_CONFIG, vec![key.into()])
    }

    pub fn set_budget_config(&self, key: &str, value: &str) -> Result<()> {
        self.open_connection()?;
        let statement = self.statement("setBudgetConfig", "run")?;
        self.run_on(
            &statement,
            SET_BUDGET_CONFIG,
            vec![key.into(), value.into(), date_now().into()],
        )?;
        Ok(())
    }

    /// Every budget config entry, key to value.
    pub fn get_all_budget_config(&self) -> Result<Object> {
        self.open_connection()?;
        let statement = self.statement("getAllBudgetConfig", "all")?;
        let rows = self.all_on(&statement, ALL_BUDGET_CONFIG, Vec::new())?;
        let mut result = Object::new();
        for row in &rows {
            let key = text(row, "key");
            // Assigning a string to `__proto__` does nothing.
            if key != "__proto__" {
                result.insert(key, row.get("value").cloned().unwrap_or(Value::Null));
            }
        }
        Ok(result)
    }

    /// `scope` defaults to "global".
    pub fn get_settings_override(&self, key: &str, scope: Option<&str>) -> Result<Option<String>> {
        let scope = scope.unwrap_or("global");
        self.value_of(
            "getSettingsOverride",
            GET_OVERRIDE,
            vec![key.into(), scope.into()],
        )
    }

    pub fn set_settings_override(&self, key: &str, value: &str, scope: Option<&str>) -> Result<()> {
        self.open_connection()?;
        let statement = self.statement("setSettingsOverride", "run")?;
        let params = vec![
            key.into(),
            scope.unwrap_or("global").into(),
            value.into(),
            date_now().into(),
        ];
        self.run_on(&statement, SET_OVERRIDE, params)?;
        Ok(())
    }
}
