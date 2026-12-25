//! `budget/unified-budget-manager.ts`: the one place LLM cost is tracked and limits enforced.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_contracts::AppError;

use super::budget_config_store::{BudgetConfigStore, ConfigError, EnvLookup, process_env};
pub use super::events::{BudgetConfigListener, BudgetEvent, BudgetEventBus};
pub use super::ledger::{BudgetEntry, BudgetStorage, DailyHistoryRow, StorageCapabilities};
pub use super::owner::{
    BudgetProcessIdentity, BudgetProcessOptions, OWNER_HEARTBEAT_TTL_MS, OwnerProbe, OwnerRow,
};
pub use super::policy::BudgetGateOptions;
use super::reservations::WalletReservation;
pub use super::reservations::{OutstandingFilter, ReservationReconciliation, ReservationRow};

pub(super) const ROLLING_WINDOW_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;
pub(super) const MONTHLY_WINDOW_MS: f64 = 30.0 * 24.0 * 60.0 * 60.0 * 1000.0;

#[derive(Debug, thiserror::Error)]
pub enum BudgetError {
    #[error("Durable budget reservations are unavailable")]
    ReservationsUnavailable,
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Storage(#[from] AppError),
}

impl BudgetError {
    /// The error as the storage and its callers see a thrown one.
    pub(super) fn thrown(&self) -> AppError {
        match self {
            Self::Storage(e) | Self::Config(ConfigError::Storage(e)) => e.clone(),
            other => AppError::new(other.to_string()),
        }
    }
}

pub struct UnifiedBudgetManager {
    pub(super) storage: Rc<dyn BudgetStorage>,
    pub(super) config_store: BudgetConfigStore,
    pub(super) event_bus: Rc<dyn BudgetEventBus>,
    pub(super) warning_emitted: Cell<bool>,
    pub(super) exceeded_emitted: Cell<bool>,
    pub(super) config_listeners: RefCell<LinkedHashMap<u64, BudgetConfigListener>>,
    pub(super) last_listener: Cell<u64>,
    pub(super) env: EnvLookup,
    pub(super) identity: BudgetProcessIdentity,
    pub(super) injected_is_owner_alive: Option<OwnerProbe>,
    /// Local run handles only. The storage is authoritative for wallet liability.
    pub(super) reservations: RefCell<LinkedHashMap<String, WalletReservation>>,
}

impl UnifiedBudgetManager {
    pub fn new(
        storage: Rc<dyn BudgetStorage>,
        event_bus: Rc<dyn BudgetEventBus>,
        env: Option<EnvLookup>,
        options: BudgetProcessOptions,
    ) -> Self {
        let env = env.unwrap_or_else(process_env);
        let manager = Self {
            config_store: BudgetConfigStore::new(storage.clone(), env.clone()),
            storage,
            event_bus,
            warning_emitted: Cell::new(false),
            exceeded_emitted: Cell::new(false),
            config_listeners: RefCell::new(LinkedHashMap::new()),
            last_listener: Cell::new(0),
            env,
            identity: options
                .identity
                .unwrap_or_else(BudgetProcessIdentity::of_process),
            injected_is_owner_alive: options.is_owner_alive,
            reservations: RefCell::new(LinkedHashMap::new()),
        };
        manager.heartbeat();
        manager
    }
}
