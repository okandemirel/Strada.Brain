//! How long the daemon's ledgers are kept.

pub(super) const NOTIFICATION_HISTORY_RETENTION_DAYS: f64 = 30.0;
pub(super) const DEPLOYMENT_LOG_RETENTION_DAYS: f64 = 90.0;
/// Three times the longest reporting window; campaign spend is never pruned.
pub(super) const BUDGET_ENTRY_RETENTION_DAYS: f64 = 90.0;
