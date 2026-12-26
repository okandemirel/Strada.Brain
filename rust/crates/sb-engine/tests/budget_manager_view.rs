//! `BudgetManagerView` over the real `UnifiedBudgetManager`: which window is which, and what a
//! storage throws passes through as it was thrown.
#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_budget::budget::budget_config_store::BudgetConfigStorage;
use sb_budget::budget::events::{BudgetEvent, BudgetEventBus};
use sb_budget::budget::ledger::{BudgetEntry, BudgetStorage, DailyHistoryRow, StorageCapabilities};
use sb_budget::budget::owner::{BudgetProcessOptions, OwnerRow};
use sb_budget::budget::reservations::ReservationRow;
use sb_budget::budget::unified_budget_manager::UnifiedBudgetManager;
use sb_contracts::AppError;
use sb_engine::agent_core::engine::budget::{BudgetManagerSource, resolve_live_cost_cap_usd};
use sb_engine::agents::orchestrator_supervisor_budget::supervisor_run_budget;
use sb_js::json::{Object, Value};

/// Four dollars spent in the last day, ninety in the last month; or a storage that throws.
struct Storage {
    config: Vec<(&'static str, &'static str)>,
    config_throws: bool,
    sums_throw: bool,
}

fn busy() -> AppError {
    let mut error = AppError::new("database is locked");
    error.name = "SqliteError".into();
    error.code = Some("SQLITE_BUSY".into());
    error
}

impl BudgetConfigStorage for Storage {
    fn set_budget_config(&self, _key: &str, _value: &str) -> Result<(), AppError> {
        unreachable!()
    }
    fn get_all_budget_config(&self) -> Result<Object, AppError> {
        if self.config_throws {
            return Err(busy());
        }
        let rows = self.config.iter();
        Ok(rows
            .map(|(key, value)| (*key, Value::from(*value)))
            .collect())
    }
}

impl BudgetStorage for Storage {
    fn capabilities(&self) -> StorageCapabilities {
        StorageCapabilities::default()
    }
    fn budget_transaction(
        &self,
        work: &mut dyn FnMut() -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        work()
    }
    fn sum_budget_since(&self, _window_start: f64) -> Result<f64, AppError> {
        Ok(90.0)
    }
    fn sum_budget_by_source(&self, _window_start: f64) -> Result<Object, AppError> {
        if self.sums_throw {
            return Err(busy());
        }
        Ok([("chat", Value::Number(4.0))].into_iter().collect())
    }
    fn insert_budget_entry(&self, _entry: BudgetEntry) -> Result<(), AppError> {
        unreachable!()
    }
    fn insert_budget_entry_with_source(&self, _entry: BudgetEntry) -> Result<(), AppError> {
        unreachable!()
    }
    fn sum_budget_for_source(&self, _source: &str, _start: f64) -> Result<f64, AppError> {
        unreachable!()
    }
    fn sum_budget_since_for_agent(&self, _start: f64, _agent: &str) -> Result<f64, AppError> {
        unreachable!()
    }
    fn get_daily_history(&self, _start: f64) -> Result<Vec<DailyHistoryRow>, AppError> {
        unreachable!()
    }
    fn upsert_budget_reservation(&self, _row: ReservationRow) -> Result<(), AppError> {
        unreachable!()
    }
    fn charge_budget_reservation(&self, _id: &str, _usd: f64, _at: f64) -> Result<(), AppError> {
        unreachable!()
    }
    fn delete_budget_reservation(&self, _id: &str) -> Result<(), AppError> {
        unreachable!()
    }
    fn reconcile_budget_reservation(&self, _id: &str, _now: f64) -> Result<bool, AppError> {
        unreachable!()
    }
    fn list_budget_reservations(&self) -> Result<Vec<ReservationRow>, AppError> {
        unreachable!()
    }
    fn touch_budget_owner(
        &self,
        _pid: f64,
        _generation: &str,
        _now: f64,
        _host: &str,
    ) -> Result<(), AppError> {
        unreachable!()
    }
    fn list_budget_owners(&self) -> Result<Vec<OwnerRow>, AppError> {
        unreachable!()
    }
    fn prune_budget_owners(&self, _before: f64) -> Result<(), AppError> {
        unreachable!()
    }
}

struct Bus;

impl BudgetEventBus for Bus {
    fn emit(&self, _event: BudgetEvent) -> Result<(), AppError> {
        Ok(())
    }
}

fn source(config_throws: bool, sums_throw: bool, daily: &'static str) -> BudgetManagerSource {
    let storage = Rc::new(Storage {
        config: vec![("dailyLimitUsd", daily), ("monthlyLimitUsd", "100")],
        config_throws,
        sums_throw,
    });
    let options = BudgetProcessOptions::default();
    let env = Rc::new(|_: &str| None);
    let manager = UnifiedBudgetManager::new(storage, Rc::new(Bus), Some(env), options);
    let manager = Rc::new(manager);
    Rc::new(move || Some(manager.clone()))
}

#[test]
fn each_window_keeps_its_own_spend_and_limit() {
    let cap = |daily| resolve_live_cost_cap_usd(&source(false, false, daily)).unwrap();
    assert_eq!(cap("6"), 2.0);
    assert_eq!(cap("50"), 10.0);
}

#[test]
fn a_storage_error_keeps_its_name_and_code() {
    for (config_throws, sums_throw) in [(true, false), (false, true)] {
        let source = source(config_throws, sums_throw, "6");
        assert_eq!(resolve_live_cost_cap_usd(&source).unwrap_err(), busy());
        let scoped = supervisor_run_budget(source).within(|_| ());
        assert_eq!(scoped.unwrap_err(), busy());
    }
    let manager = source(true, false, "6")().unwrap();
    assert_eq!(manager.interactive_token_budget().unwrap_err(), busy());
}
