//! The in-memory storage mocks of the two mock-based TS files, with the operations each has:
//! neither registers, lists or prunes owners.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_budget::budget::budget_config_store::BudgetConfigStorage;
use sb_budget::budget::owner::OwnerRow;
use sb_budget::budget::reservations::ReservationRow;
use sb_budget::budget::unified_budget_manager::{
    BudgetEntry, BudgetStorage, DailyHistoryRow, StorageCapabilities,
};
use sb_contracts::AppError;
use sb_js::json::{Object, Value};

/// The `Map` of reservations; a second manager over the same one is a new process.
pub type Reservations = Rc<RefCell<Vec<ReservationRow>>>;

/// Which TS mock this is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Flavour {
    /// `unified-budget-manager.test.ts`: keeps no host, lists by age, has a history.
    Unified,
    /// `unified-budget-manager.reservations.test.ts`: keeps the whole row, can fail inserts.
    Reservations,
}

const MOCK_OPERATIONS: StorageCapabilities = StorageCapabilities {
    transaction: true,
    insert_with_source: true,
    upsert: true,
    charge: true,
    delete: true,
    list: true,
    reconcile: true,
    touch_owner: false,
    list_owners: false,
    prune_owners: false,
};

pub struct MockStorage {
    flavour: Flavour,
    pub entries: RefCell<Vec<BudgetEntry>>,
    /// Which insert operation each entry came through.
    pub inserted_by: RefCell<Vec<&'static str>>,
    pub reservations: Reservations,
    config: RefCell<Object>,
    pub capabilities: Cell<StorageCapabilities>,
    pub fail_inserts: Cell<bool>,
}

impl MockStorage {
    fn build(flavour: Flavour, config: &[(&str, &str)], reservations: Reservations) -> Rc<Self> {
        let mut object = Object::new();
        for (k, v) in config {
            object.insert((*k).to_owned(), Value::from(*v));
        }
        Rc::new(Self {
            flavour,
            entries: RefCell::new(Vec::new()),
            inserted_by: RefCell::new(Vec::new()),
            reservations,
            config: RefCell::new(object),
            capabilities: Cell::new(MOCK_OPERATIONS),
            fail_inserts: Cell::new(false),
        })
    }

    pub fn unified(config: &[(&str, &str)]) -> Rc<Self> {
        Self::build(Flavour::Unified, config, Reservations::default())
    }

    pub fn unified_over(shared: &Reservations) -> Rc<Self> {
        Self::build(Flavour::Unified, &[], shared.clone())
    }

    pub fn reservations(config: &[(&str, &str)]) -> Rc<Self> {
        Self::build(Flavour::Reservations, config, Reservations::default())
    }

    /// `reservations.get(id)`.
    pub fn row(&self, id: &str) -> Option<ReservationRow> {
        self.reservations
            .borrow()
            .iter()
            .find(|r| r.id == id)
            .cloned()
    }

    /// `reservations.set(row.id, row)`: a replaced key keeps its place.
    pub fn set_row(&self, row: ReservationRow) {
        let mut rows = self.reservations.borrow_mut();
        match rows.iter_mut().find(|r| r.id == row.id) {
            Some(found) => *found = row,
            None => rows.push(row),
        }
    }

    pub fn total(&self, from: f64, keep: impl Fn(&BudgetEntry) -> bool) -> f64 {
        self.entries
            .borrow()
            .iter()
            .filter(|e| e.timestamp >= from && keep(e))
            .map(|e| e.cost_usd)
            .sum()
    }

    fn push(&self, entry: BudgetEntry, by: &'static str) -> Result<(), AppError> {
        if self.fail_inserts.get() {
            return Err(AppError::new(
                "budget entry could not be written".to_owned(),
            ));
        }
        self.entries.borrow_mut().push(entry);
        self.inserted_by.borrow_mut().push(by);
        Ok(())
    }
}

/// `new Date(ms).toISOString().slice(0, 10)`.
pub fn iso_day(ms: f64) -> String {
    let z = (ms / 86_400_000.0).floor() as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

impl BudgetConfigStorage for MockStorage {
    fn set_budget_config(&self, key: &str, value: &str) -> Result<(), AppError> {
        self.config
            .borrow_mut()
            .insert(key.to_owned(), Value::from(value));
        Ok(())
    }

    fn get_all_budget_config(&self) -> Result<Object, AppError> {
        Ok(self.config.borrow().clone())
    }
}

impl BudgetStorage for MockStorage {
    fn capabilities(&self) -> StorageCapabilities {
        self.capabilities.get()
    }

    fn budget_transaction(
        &self,
        work: &mut dyn FnMut() -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        work()
    }

    fn insert_budget_entry(&self, entry: BudgetEntry) -> Result<(), AppError> {
        self.push(entry, "insert_budget_entry")
    }

    fn insert_budget_entry_with_source(&self, entry: BudgetEntry) -> Result<(), AppError> {
        self.push(entry, "insert_budget_entry_with_source")
    }

    fn sum_budget_since(&self, window_start: f64) -> Result<f64, AppError> {
        Ok(self.total(window_start, |_| true))
    }

    fn sum_budget_by_source(&self, window_start: f64) -> Result<Object, AppError> {
        let mut out = Object::new();
        for e in self.entries.borrow().iter() {
            if e.timestamp >= window_start {
                let before = match out.get(e.source.as_str()) {
                    Some(Value::Number(n)) => *n,
                    _ => 0.0,
                };
                out.insert(e.source.as_str(), Value::Number(before + e.cost_usd));
            }
        }
        Ok(out)
    }

    fn sum_budget_for_source(&self, source: &str, window_start: f64) -> Result<f64, AppError> {
        Ok(self.total(window_start, |e| e.source == source))
    }

    fn sum_budget_since_for_agent(
        &self,
        window_start: f64,
        agent_id: &str,
    ) -> Result<f64, AppError> {
        Ok(self.total(window_start, |e| e.agent_id.as_deref() == Some(agent_id)))
    }

    fn get_daily_history(&self, window_start: f64) -> Result<Vec<DailyHistoryRow>, AppError> {
        let mut out: Vec<DailyHistoryRow> = Vec::new();
        if self.flavour == Flavour::Reservations {
            return Ok(out);
        }
        for e in self.entries.borrow().iter() {
            if e.timestamp < window_start {
                continue;
            }
            let day = iso_day(e.timestamp);
            let source = Some(e.source.clone());
            match out.iter_mut().find(|r| r.day == day && r.source == source) {
                Some(row) => row.total += e.cost_usd,
                None => out.push(DailyHistoryRow {
                    day,
                    source,
                    total: e.cost_usd,
                }),
            }
        }
        Ok(out)
    }

    fn upsert_budget_reservation(&self, mut row: ReservationRow) -> Result<(), AppError> {
        if self.flavour == Flavour::Unified {
            row.owner_host = None;
            row.claim_seq = None;
        }
        row.reconciled_at = None;
        self.set_row(row);
        Ok(())
    }

    fn charge_budget_reservation(
        &self,
        id: &str,
        charged_usd: f64,
        last_activity_at: f64,
    ) -> Result<(), AppError> {
        if let Some(mut row) = self.row(id) {
            row.charged_usd = charged_usd;
            row.last_activity_at = Some(last_activity_at);
            self.set_row(row);
        }
        Ok(())
    }

    fn delete_budget_reservation(&self, id: &str) -> Result<(), AppError> {
        self.reservations.borrow_mut().retain(|r| r.id != id);
        Ok(())
    }

    fn reconcile_budget_reservation(&self, id: &str, now: f64) -> Result<bool, AppError> {
        match self.row(id) {
            Some(mut row) if row.reconciled_at.is_none() => {
                row.reconciled_at = Some(now);
                self.set_row(row);
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    fn list_budget_reservations(&self) -> Result<Vec<ReservationRow>, AppError> {
        let mut rows = self.reservations.borrow().clone();
        if self.flavour == Flavour::Unified {
            rows.sort_by(|a, b| a.created_at.total_cmp(&b.created_at));
        }
        Ok(rows)
    }

    fn touch_budget_owner(&self, _: f64, _: &str, _: f64, _: &str) -> Result<(), AppError> {
        unreachable!("the mock has no touchBudgetOwner")
    }

    fn list_budget_owners(&self) -> Result<Vec<OwnerRow>, AppError> {
        unreachable!("the mock has no listBudgetOwners")
    }

    fn prune_budget_owners(&self, _: f64) -> Result<(), AppError> {
        unreachable!("the mock has no pruneBudgetOwners")
    }
}
