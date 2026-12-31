//! Boot wiring of the spend counters (`core/bootstrap-spend-counters.ts`): the rate limiter's
//! stored policy, its caps seeded from the durable ledger, the live limiter handed to the
//! dashboard, and the process ledger every direct provider call bills through.

use std::rc::Rc;

use sb_budget::agents::providers::billed_call::install_provider_usage_ledger;
use sb_budget::budget::budget_types::{BudgetSource, CostMetadata};
use sb_budget::budget::unified_budget_manager::UnifiedBudgetManager;
use sb_contracts::AppError;
use sb_engine::agent_core::engine::accounting::{
    CostBook, ProviderUsageLedgerDeps, create_provider_usage_ledger,
};
use sb_log::{Meta, logger::Logger};
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_records::dashboard::metrics::MetricsCollector;
use sb_security::Error as RateLimitError;
use sb_security::security::rate_limiter::{
    OverrideLogger, RateLimitOverrideSource, RateLimiter, SpendLedgerReader,
    apply_stored_rate_limit_overrides,
};
use sb_web::dashboard::server::DashboardServer;

/// The durable cost ledger: what `wireSpendCounters` reads and writes of it.
pub trait SpendLedger: SpendLedgerReader + CostBook {}
impl<T: SpendLedgerReader + CostBook> SpendLedger for T {}

/// The `UnifiedBudgetManager` as that ledger.
pub struct BudgetLedger(pub Rc<UnifiedBudgetManager>);

impl SpendLedgerReader for BudgetLedger {
    fn recorded_spend_since(&self, window_start: f64) -> Result<f64, String> {
        self.0
            .recorded_spend_since(window_start)
            .map_err(|e| e.to_string())
    }
}

impl CostBook for BudgetLedger {
    fn record_cost(
        &self,
        amount: f64,
        source: BudgetSource,
        metadata: CostMetadata,
    ) -> Result<(), AppError> {
        CostBook::record_cost(&*self.0, amount, source, metadata)
    }
}

/// Where the dashboard's saved rate limits live: daemon storage.
pub struct StoredRateLimits(pub Rc<DaemonStorage>);

impl RateLimitOverrideSource for StoredRateLimits {
    fn get_settings_override(&self, key: &str) -> Result<Option<String>, String> {
        self.0
            .get_settings_override(key, None)
            .map_err(|e| e.to_string())
    }
}

struct BootLogger(&'static Logger);

impl OverrideLogger for BootLogger {
    fn info(&self, message: &str, meta: Meta) {
        let _ = self.0.info(message, Some(meta));
    }

    fn warn(&self, message: &str, meta: Meta) {
        let _ = self.0.warn(message, Some(meta));
    }
}

/// `dashboard?.setRateLimiter`.
pub trait RateLimitedDashboard {
    fn set_rate_limiter(&self, limiter: Rc<RateLimiter>);
}

impl RateLimitedDashboard for DashboardServer {
    fn set_rate_limiter(&self, limiter: Rc<RateLimiter>) {
        DashboardServer::set_rate_limiter(self, limiter);
    }
}

pub struct SpendCountersParams<'a> {
    pub rate_limiter: Option<Rc<RateLimiter>>,
    pub metrics: Rc<MetricsCollector>,
    /// Where the dashboard's saved rate limits live.
    pub overrides: &'a dyn RateLimitOverrideSource,
    /// The durable cost ledger.
    pub ledger: Rc<dyn SpendLedger>,
    pub dashboard: Option<&'a dyn RateLimitedDashboard>,
    pub logger: &'static Logger,
}

/// `Err` is what the original throws: the ledger cannot be read.
pub fn wire_spend_counters(params: SpendCountersParams<'_>) -> Result<(), RateLimitError> {
    let rate_limiter = params.rate_limiter;
    if let Some(limiter) = &rate_limiter {
        // Stored limits are policy: they go to the limiter this boot built from config.
        apply_stored_rate_limit_overrides(
            limiter,
            params.overrides,
            Some(&BootLogger(params.logger)),
        )?;
        // The spend caps count from the durable ledger, not from zero.
        limiter.seed_spend(&LedgerReader(params.ledger.clone()))?;
        if let Some(dashboard) = params.dashboard {
            dashboard.set_rate_limiter(limiter.clone());
        }
    }
    install_provider_usage_ledger(Some(create_provider_usage_ledger(
        ProviderUsageLedgerDeps {
            metrics: Some(params.metrics),
            rate_limiter: rate_limiter.map(|l| l as _),
            budget: Some(Rc::new(LedgerBook(params.ledger))),
        },
    )));
    Ok(())
}

struct LedgerReader(Rc<dyn SpendLedger>);

impl SpendLedgerReader for LedgerReader {
    fn recorded_spend_since(&self, window_start: f64) -> Result<f64, String> {
        self.0.recorded_spend_since(window_start)
    }
}

struct LedgerBook(Rc<dyn SpendLedger>);

impl CostBook for LedgerBook {
    fn record_cost(
        &self,
        amount: f64,
        source: BudgetSource,
        metadata: CostMetadata,
    ) -> Result<(), AppError> {
        self.0.record_cost(amount, source, metadata)
    }
}
