//! A budget manager over a storage that keeps the config in a map and can be made to fail.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_budget::budget::budget_config_store::BudgetConfigStorage;
use sb_budget::budget::events::{BudgetEvent, BudgetEventBus};
use sb_budget::budget::owner::OwnerRow;
use sb_budget::budget::reservations::ReservationRow;
use sb_budget::budget::unified_budget_manager::{
    BudgetEntry, BudgetProcessOptions, BudgetStorage, DailyHistoryRow, StorageCapabilities,
    UnifiedBudgetManager,
};
use sb_contracts::AppError;
use sb_js::json::{Object, Value};

#[derive(Default)]
pub struct Ledger {
    /// The stored config rows, in the order written.
    pub rows: RefCell<Vec<(String, String)>>,
    /// What `sum_budget_since` answers.
    pub spent: Cell<f64>,
    /// The window start of each daily history read.
    pub history_reads: RefCell<Vec<f64>>,
    pub fail_config_read: Cell<Option<&'static str>>,
    pub fail_sum: Cell<Option<&'static str>>,
}

impl Ledger {
    pub fn stored(&self, key: &str) -> Option<String> {
        let rows = self.rows.borrow();
        rows.iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
    }
}

struct Silent;

impl BudgetEventBus for Silent {
    fn emit(&self, _: BudgetEvent) -> Result<(), AppError> {
        Ok(())
    }
}

/// A manager over `ledger` with an empty environment.
pub fn budget_manager(ledger: &Rc<Ledger>) -> Rc<UnifiedBudgetManager> {
    Rc::new(UnifiedBudgetManager::new(
        ledger.clone(),
        Rc::new(Silent),
        Some(Rc::new(|_| None)),
        BudgetProcessOptions::default(),
    ))
}

impl BudgetConfigStorage for Ledger {
    fn set_budget_config(&self, key: &str, value: &str) -> Result<(), AppError> {
        self.rows
            .borrow_mut()
            .push((key.to_owned(), value.to_owned()));
        Ok(())
    }
    fn get_all_budget_config(&self) -> Result<Object, AppError> {
        if let Some(message) = self.fail_config_read.get() {
            return Err(AppError::new(message));
        }
        let mut out = Object::new();
        for (key, value) in self.rows.borrow().iter() {
            out.insert(key.as_str(), Value::from(value.clone()));
        }
        Ok(out)
    }
}

impl BudgetStorage for Ledger {
    fn capabilities(&self) -> StorageCapabilities {
        StorageCapabilities::default()
    }
    fn budget_transaction(
        &self,
        work: &mut dyn FnMut() -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        work()
    }
    fn insert_budget_entry(&self, _: BudgetEntry) -> Result<(), AppError> {
        Ok(())
    }
    fn insert_budget_entry_with_source(&self, _: BudgetEntry) -> Result<(), AppError> {
        Ok(())
    }
    fn sum_budget_since(&self, _: f64) -> Result<f64, AppError> {
        match self.fail_sum.get() {
            Some(message) => Err(AppError::new(message)),
            None => Ok(self.spent.get()),
        }
    }
    fn sum_budget_by_source(&self, _: f64) -> Result<Object, AppError> {
        match self.fail_sum.get() {
            Some(message) => Err(AppError::new(message)),
            None => Ok(Object::new()),
        }
    }
    fn sum_budget_for_source(&self, _: &str, _: f64) -> Result<f64, AppError> {
        Ok(0.0)
    }
    fn sum_budget_since_for_agent(&self, _: f64, _: &str) -> Result<f64, AppError> {
        Ok(0.0)
    }
    fn get_daily_history(&self, window_start: f64) -> Result<Vec<DailyHistoryRow>, AppError> {
        self.history_reads.borrow_mut().push(window_start);
        Ok(Vec::new())
    }
    fn upsert_budget_reservation(&self, _: ReservationRow) -> Result<(), AppError> {
        Ok(())
    }
    fn charge_budget_reservation(&self, _: &str, _: f64, _: f64) -> Result<(), AppError> {
        Ok(())
    }
    fn delete_budget_reservation(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn reconcile_budget_reservation(&self, _: &str, _: f64) -> Result<bool, AppError> {
        Ok(false)
    }
    fn list_budget_reservations(&self) -> Result<Vec<ReservationRow>, AppError> {
        Ok(Vec::new())
    }
    fn touch_budget_owner(&self, _: f64, _: &str, _: f64, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn list_budget_owners(&self) -> Result<Vec<OwnerRow>, AppError> {
        Ok(Vec::new())
    }
    fn prune_budget_owners(&self, _: f64) -> Result<(), AppError> {
        Ok(())
    }
}
