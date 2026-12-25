//! The storage behind the wallet, and the path a cost takes into it.

use sb_contracts::AppError;
use sb_log::get_logger_safe;
use sb_log::logger::Meta;
use sb_rt::date_now;

use super::budget_config_store::BudgetConfigStorage;
use super::budget_types::{BudgetSource, CostMetadata};
use super::owner::OwnerRow;
use super::reservations::ReservationRow;
use super::unified_budget_manager::{BudgetError, UnifiedBudgetManager};

/// The cost entry handed to the storage.
#[derive(Clone, Debug, PartialEq)]
pub struct BudgetEntry {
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

#[derive(Clone, Debug, PartialEq)]
pub struct DailyHistoryRow {
    pub day: String,
    pub source: Option<String>,
    pub total: f64,
}

/// Which of the optional operations a storage has. An absent one is never called.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StorageCapabilities {
    pub transaction: bool,
    pub insert_with_source: bool,
    pub upsert: bool,
    pub charge: bool,
    pub delete: bool,
    pub list: bool,
    pub reconcile: bool,
    pub touch_owner: bool,
    pub list_owners: bool,
    pub prune_owners: bool,
}

impl StorageCapabilities {
    /// A storage with every operation, as `DaemonStorage` is.
    pub const ALL: Self = Self {
        transaction: true,
        insert_with_source: true,
        upsert: true,
        charge: true,
        delete: true,
        list: true,
        reconcile: true,
        touch_owner: true,
        list_owners: true,
        prune_owners: true,
    };
}

/// What the manager takes from `DaemonStorage`.
pub trait BudgetStorage: BudgetConfigStorage {
    fn capabilities(&self) -> StorageCapabilities;
    /// Runs `work` under one write lock; its error rolls every write back and is returned.
    fn budget_transaction(
        &self,
        work: &mut dyn FnMut() -> Result<(), AppError>,
    ) -> Result<(), AppError>;
    fn insert_budget_entry(&self, entry: BudgetEntry) -> Result<(), AppError>;
    fn insert_budget_entry_with_source(&self, entry: BudgetEntry) -> Result<(), AppError>;
    fn sum_budget_since(&self, window_start: f64) -> Result<f64, AppError>;
    /// `Record<string, number>`.
    fn sum_budget_by_source(&self, window_start: f64) -> Result<sb_js::json::Object, AppError>;
    fn sum_budget_for_source(&self, source: &str, window_start: f64) -> Result<f64, AppError>;
    fn sum_budget_since_for_agent(
        &self,
        window_start: f64,
        agent_id: &str,
    ) -> Result<f64, AppError>;
    fn get_daily_history(&self, window_start: f64) -> Result<Vec<DailyHistoryRow>, AppError>;
    fn upsert_budget_reservation(&self, row: ReservationRow) -> Result<(), AppError>;
    fn charge_budget_reservation(
        &self,
        id: &str,
        charged_usd: f64,
        last_activity_at: f64,
    ) -> Result<(), AppError>;
    fn delete_budget_reservation(&self, id: &str) -> Result<(), AppError>;
    fn reconcile_budget_reservation(&self, id: &str, now: f64) -> Result<bool, AppError>;
    fn list_budget_reservations(&self) -> Result<Vec<ReservationRow>, AppError>;
    fn touch_budget_owner(
        &self,
        owner_pid: f64,
        owner_generation: &str,
        now: f64,
        owner_host: &str,
    ) -> Result<(), AppError>;
    fn list_budget_owners(&self) -> Result<Vec<OwnerRow>, AppError>;
    fn prune_budget_owners(&self, heartbeat_before: f64) -> Result<(), AppError>;
}

impl UnifiedBudgetManager {
    /// Best-effort durable writes: on failure the safe state (liability retained) stands.
    pub(super) fn persist(&self, write: impl FnOnce() -> Result<(), AppError>, what: &str) {
        if let Err(error) = write() {
            let mut meta = Meta::new();
            meta.insert("action", what);
            meta.insert("error", error.message);
            let _ = get_logger_safe().warn(
                "A best-effort budget write did not land; durable liability remains",
                Some(meta),
            );
        }
    }

    pub(super) fn transaction<T>(
        &self,
        work: impl FnOnce() -> Result<T, BudgetError>,
    ) -> Result<T, BudgetError> {
        if !self.storage.capabilities().transaction {
            return work();
        }
        let mut work = Some(work);
        let mut value = None;
        let mut failure = None;
        let committed = self.storage.budget_transaction(&mut || {
            let Some(work) = work.take() else {
                return Ok(());
            };
            match work() {
                Ok(done) => {
                    value = Some(done);
                    Ok(())
                }
                Err(error) => {
                    let thrown = error.thrown();
                    failure = Some(error);
                    Err(thrown)
                }
            }
        });
        if let Err(thrown) = committed {
            // The storage's own error, as of a failed rollback, stands in for the work's.
            return Err(match failure {
                Some(error) if error.thrown() == thrown => error,
                _ => thrown.into(),
            });
        }
        if let Some(error) = failure {
            return Err(error);
        }
        // A storage that reports success has run the work.
        value.ok_or_else(|| AppError::new("The budget transaction did not run").into())
    }

    pub fn record_cost(
        &self,
        amount: f64,
        source: BudgetSource,
        metadata: &CostMetadata,
    ) -> Result<(), BudgetError> {
        if amount <= 0.0 {
            return Ok(());
        }
        let now = date_now();
        // Outside the transaction: a rolled-back cost must not erase the heartbeat.
        self.heartbeat();
        let reservation_id = metadata.reservation_id.as_deref().filter(|s| !s.is_empty());
        self.transaction(|| {
            let entry = BudgetEntry {
                cost_usd: amount,
                model: metadata.model.clone(),
                tokens_in: metadata.tokens_in,
                tokens_out: metadata.tokens_out,
                trigger_name: metadata.trigger_name.clone(),
                timestamp: now,
                source: source.as_str().to_owned(),
                agent_id: metadata
                    .agent_id
                    .clone()
                    .filter(|_| source == BudgetSource::Agent),
                task_id: metadata.task_id.clone(),
                campaign_id: metadata.campaign_id.clone(),
            };
            let caps = self.storage.capabilities();
            if caps.insert_with_source {
                self.storage.insert_budget_entry_with_source(entry)?;
            } else {
                self.storage.insert_budget_entry(entry)?;
            }
            if let Some(id) = reservation_id
                && caps.list
            {
                let rows = self.storage.list_budget_reservations()?;
                if let Some(row) = rows.iter().find(|r| r.id == id)
                    && caps.charge
                {
                    self.storage.charge_budget_reservation(
                        &row.id,
                        row.charged_usd + amount,
                        now,
                    )?;
                }
            }
            Ok(())
        })?;
        // Publish in-memory progress only after the commit succeeds.
        if let Some(id) = reservation_id
            && let Some(reservation) = self.reservations.borrow_mut().get_mut(id)
        {
            reservation.charged_usd += amount;
            reservation.last_activity_at = Some(now);
        }
        Ok(())
    }
}
