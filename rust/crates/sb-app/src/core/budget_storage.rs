//! `DaemonStorage` as the two budget classes take it, and the daemon event bus as the unified
//! budget emits on it. In the original both are passed as they are.

use std::rc::Rc;

use sb_budget::budget::budget_config_store::BudgetConfigStorage;
use sb_budget::budget::events::{BudgetEvent, BudgetEventBus};
use sb_budget::budget::owner::OwnerRow;
use sb_budget::budget::reservations::ReservationRow;
use sb_budget::budget::unified_budget_manager::{
    BudgetEntry, BudgetStorage, DailyHistoryRow, StorageCapabilities,
};
use sb_budget::daemon::budget::budget_tracker::{TrackerEntry, TrackerStorage};
use sb_contracts::AppError;
use sb_contracts::daemon::daemon_events::{
    BudgetConfigSummary, BudgetConfigUpdatedEvent, DaemonEvent,
};
use sb_js::json::Object;
use sb_records::daemon::daemon_storage::{
    BudgetEntryInsert, BudgetReservationUpsert, DaemonStorage, DaemonStorageError,
    SourcedBudgetEntry,
};

pub struct BudgetDaemonStorage(pub Rc<DaemonStorage>);

fn app(error: DaemonStorageError) -> AppError {
    AppError::from(error)
}

impl BudgetConfigStorage for BudgetDaemonStorage {
    fn set_budget_config(&self, key: &str, value: &str) -> Result<(), AppError> {
        self.0.set_budget_config(key, value).map_err(app)
    }

    fn get_all_budget_config(&self) -> Result<Object, AppError> {
        self.0.get_all_budget_config().map_err(app)
    }
}

/// What the work of a transaction fails with, or the transaction itself.
struct Failed(AppError);

impl From<DaemonStorageError> for Failed {
    fn from(error: DaemonStorageError) -> Self {
        Failed(app(error))
    }
}

impl BudgetStorage for BudgetDaemonStorage {
    fn capabilities(&self) -> StorageCapabilities {
        StorageCapabilities::ALL
    }

    fn budget_transaction(
        &self,
        work: &mut dyn FnMut() -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        self.0
            .budget_transaction(|| work().map_err(Failed))
            .map_err(|failed: Failed| failed.0)
    }

    fn insert_budget_entry(&self, entry: BudgetEntry) -> Result<(), AppError> {
        self.0
            .insert_budget_entry(&BudgetEntryInsert {
                cost_usd: entry.cost_usd,
                model: entry.model,
                tokens_in: entry.tokens_in,
                tokens_out: entry.tokens_out,
                trigger_name: entry.trigger_name,
                timestamp: entry.timestamp,
            })
            .map_err(app)
    }

    fn insert_budget_entry_with_source(&self, entry: BudgetEntry) -> Result<(), AppError> {
        self.0
            .insert_budget_entry_with_source(&SourcedBudgetEntry {
                cost_usd: entry.cost_usd,
                model: entry.model,
                tokens_in: entry.tokens_in,
                tokens_out: entry.tokens_out,
                trigger_name: entry.trigger_name,
                timestamp: entry.timestamp,
                source: entry.source,
                agent_id: entry.agent_id,
                task_id: entry.task_id,
                campaign_id: entry.campaign_id,
            })
            .map_err(app)
    }

    fn sum_budget_since(&self, window_start: f64) -> Result<f64, AppError> {
        self.0.sum_budget_since(window_start).map_err(app)
    }

    fn sum_budget_by_source(&self, window_start: f64) -> Result<Object, AppError> {
        self.0.sum_budget_by_source(window_start).map_err(app)
    }

    fn sum_budget_for_source(&self, source: &str, window_start: f64) -> Result<f64, AppError> {
        self.0
            .sum_budget_for_source(source, window_start)
            .map_err(app)
    }

    fn sum_budget_since_for_agent(
        &self,
        window_start: f64,
        agent_id: &str,
    ) -> Result<f64, AppError> {
        self.0
            .sum_budget_since_for_agent(window_start, agent_id)
            .map_err(app)
    }

    fn get_daily_history(&self, window_start: f64) -> Result<Vec<DailyHistoryRow>, AppError> {
        Ok(self
            .0
            .get_daily_history(window_start)
            .map_err(app)?
            .into_iter()
            .map(|row| DailyHistoryRow {
                day: row.day.unwrap_or_default(),
                source: row.source,
                total: row.total,
            })
            .collect())
    }

    fn upsert_budget_reservation(&self, row: ReservationRow) -> Result<(), AppError> {
        self.0
            .upsert_budget_reservation(&BudgetReservationUpsert {
                id: row.id,
                source: row.source,
                source_id: row.source_id,
                estimate_usd: row.estimate_usd,
                charged_usd: row.charged_usd,
                owner_pid: row.owner_pid,
                owner_generation: row.owner_generation,
                owner_host: row.owner_host,
                created_at: row.created_at,
                last_activity_at: row.last_activity_at,
            })
            .map_err(app)
    }

    fn charge_budget_reservation(
        &self,
        id: &str,
        charged_usd: f64,
        last_activity_at: f64,
    ) -> Result<(), AppError> {
        self.0
            .charge_budget_reservation(id, charged_usd, last_activity_at)
            .map_err(app)
    }

    fn delete_budget_reservation(&self, id: &str) -> Result<(), AppError> {
        self.0.delete_budget_reservation(id).map_err(app)
    }

    fn reconcile_budget_reservation(&self, id: &str, now: f64) -> Result<bool, AppError> {
        self.0.reconcile_budget_reservation(id, now).map_err(app)
    }

    fn list_budget_reservations(&self) -> Result<Vec<ReservationRow>, AppError> {
        Ok(self
            .0
            .list_budget_reservations()
            .map_err(app)?
            .into_iter()
            .map(|r| ReservationRow {
                id: r.id,
                source: r.source,
                source_id: r.source_id,
                estimate_usd: r.estimate_usd,
                charged_usd: r.charged_usd,
                owner_pid: r.owner_pid,
                owner_generation: r.owner_generation,
                owner_host: r.owner_host,
                created_at: r.created_at,
                claim_seq: r.claim_seq,
                last_activity_at: r.last_activity_at,
                reconciled_at: r.reconciled_at,
            })
            .collect())
    }

    fn touch_budget_owner(
        &self,
        owner_pid: f64,
        owner_generation: &str,
        now: f64,
        owner_host: &str,
    ) -> Result<(), AppError> {
        self.0
            .touch_budget_owner(owner_pid, owner_generation, now, Some(owner_host))
            .map_err(app)
    }

    fn list_budget_owners(&self) -> Result<Vec<OwnerRow>, AppError> {
        Ok(self
            .0
            .list_budget_owners()
            .map_err(app)?
            .into_iter()
            .map(|r| OwnerRow {
                owner_pid: r.owner_pid,
                owner_generation: r.owner_generation,
                heartbeat_at: r.heartbeat_at,
                registered_at: r.registered_at,
                registered_seq: r.registered_seq,
                owner_host: r.owner_host,
            })
            .collect())
    }

    fn prune_budget_owners(&self, heartbeat_before: f64) -> Result<(), AppError> {
        self.0.prune_budget_owners(heartbeat_before).map_err(app)
    }
}

impl TrackerStorage for BudgetDaemonStorage {
    fn insert_budget_entry(&self, entry: TrackerEntry) -> Result<(), AppError> {
        self.0
            .insert_budget_entry(&BudgetEntryInsert {
                cost_usd: entry.cost_usd,
                model: entry.model,
                tokens_in: entry.tokens_in,
                tokens_out: entry.tokens_out,
                trigger_name: entry.trigger_name,
                timestamp: entry.timestamp,
            })
            .map_err(app)
    }

    fn sum_budget_since(&self, since_ms: f64) -> Result<f64, AppError> {
        self.0.sum_budget_since(since_ms).map_err(app)
    }

    fn sum_budget_for_source(&self, source: &str, window_start: f64) -> Result<f64, AppError> {
        self.0
            .sum_budget_for_source(source, window_start)
            .map_err(app)
    }

    fn set_daemon_state(&self, key: &str, value: &str) -> Result<(), AppError> {
        self.0.set_daemon_state(key, value).map_err(app)
    }

    fn get_daemon_state(&self, key: &str) -> Result<Option<String>, AppError> {
        self.0.get_daemon_state(key).map_err(app)
    }
}

/// `daemonEventBus` as the budget emits on it.
pub struct BudgetBus(pub sb_rt::Bus<DaemonEvent>);

impl BudgetEventBus for BudgetBus {
    fn emit(&self, event: BudgetEvent) -> Result<(), AppError> {
        let event = match event {
            BudgetEvent::Exceeded(event) => DaemonEvent::BudgetExceeded(event),
            BudgetEvent::Warning(event) => DaemonEvent::BudgetWarning(event),
            BudgetEvent::ConfigUpdated(config) => {
                DaemonEvent::BudgetConfigUpdated(BudgetConfigUpdatedEvent {
                    config: BudgetConfigSummary {
                        daily_limit_usd: config.daily_limit_usd,
                        monthly_limit_usd: config.monthly_limit_usd,
                        warn_pct: config.warn_pct,
                    },
                })
            }
        };
        sb_rt::Emit::emit(&self.0, &event);
        Ok(())
    }
}
