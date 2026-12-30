//! `agent-core/engine/budget.ts`: the run's budget seed, its iteration limits and the
//! auto-continue gates.

use std::rc::Rc;

use crate::agent_core::runner::orchestrator_port::{BudgetListener, Unsubscribe};
use sb_budget::budget::budget_config_store::ConfigError;
use sb_budget::budget::events::BudgetConfigListener;
use sb_budget::budget::unified_budget_manager::{BudgetError, UnifiedBudgetManager};
use sb_config::config::config_types::defaults::{
    DEFAULT_LLM_PROVIDER_FIRST_RESPONSE_TIMEOUT_MS, DEFAULT_TASK_INACTIVITY_TIMEOUT_MS,
};
use sb_config::config::config_types::types::tasks::TaskConfig;
use sb_contracts::AppError;
use sb_js::json::Value;
use sb_js::number::{js_max, js_min};
use sb_kernel::agent_core::control::policy::PolicySeed;
use sb_log::{Meta, get_logger};

/// The task-scope silence ceiling is at least this many stream timeouts.
const PHASE1B_MIN_INACTIVITY_OVER_STREAM_RATIO: f64 = 2.0;

/// One window of the global budget.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UsageWindow {
    pub used_usd: f64,
    pub limit_usd: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EstimateTotals {
    pub outstanding_usd: f64,
    pub reconciled_usd: Option<f64>,
}

/// What the cost cap reads of the unified budget snapshot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BudgetSnapshotLike {
    pub daily: UsageWindow,
    pub monthly: UsageWindow,
    /// In-flight reservations: `outstanding_usd` in all, `reconciled_usd` of it left by dead
    /// owners.
    pub estimates: Option<EstimateTotals>,
}

/// What these functions, and the port, ask of the unified budget manager. A method the manager
/// does not have answers as the default does.
pub trait BudgetManagerView {
    /// `getConfig?.()?.interactiveTokenBudget`.
    fn interactive_token_budget(&self) -> Result<Option<f64>, AppError> {
        Ok(None)
    }
    /// `onConfigUpdated?.(listener)`: without it there is nothing to unsubscribe.
    fn subscribe_config(
        self: Rc<Self>,
        _listener: BudgetListener,
    ) -> Result<Unsubscribe, AppError> {
        Ok(Box::new(|| {}))
    }
    /// `getSnapshot?.()`.
    fn snapshot(&self) -> Result<Option<BudgetSnapshotLike>, AppError> {
        Ok(None)
    }
}

/// What the manager threw: a storage error keeps its name and code.
fn thrown(error: BudgetError) -> AppError {
    match error {
        BudgetError::Storage(e) | BudgetError::Config(ConfigError::Storage(e)) => e,
        other => AppError::new(other.to_string()),
    }
}

impl BudgetManagerView for UnifiedBudgetManager {
    fn subscribe_config(self: Rc<Self>, listener: BudgetListener) -> Result<Unsubscribe, AppError> {
        let wrapped: BudgetConfigListener = Rc::new(move |_| listener());
        drop(self.on_config_updated(Rc::clone(&wrapped)));
        // Subscribing a held listener adds nothing, and answers its way off.
        Ok(Box::new(move || (self.on_config_updated(wrapped))()))
    }

    fn interactive_token_budget(&self) -> Result<Option<f64>, AppError> {
        Ok(self.get_config().map_err(thrown)?.interactive_token_budget)
    }

    fn snapshot(&self) -> Result<Option<BudgetSnapshotLike>, AppError> {
        let snapshot = self.get_snapshot().map_err(thrown)?;
        let window = |used_usd, limit_usd| UsageWindow {
            used_usd,
            limit_usd,
        };
        let global = &snapshot.global;
        Ok(Some(BudgetSnapshotLike {
            daily: window(global.daily.used_usd, global.daily.limit_usd),
            monthly: window(global.monthly.used_usd, global.monthly.limit_usd),
            estimates: snapshot.estimates.as_ref().map(|e| EstimateTotals {
                outstanding_usd: e.outstanding_usd,
                reconciled_usd: Some(e.reconciled_usd),
            }),
        }))
    }
}

/// A lazy getter: the unified budget manager is set after construction.
pub type BudgetManagerSource = Rc<dyn Fn() -> Option<Rc<dyn BudgetManagerView>>>;

/// What the budget and limit functions read.
#[derive(Clone)]
pub struct BudgetDeps {
    pub unified_budget_manager: BudgetManagerSource,
    pub task_config: TaskConfig,
    pub max_iterations: Option<f64>,
    pub stream_initial_timeout_ms: f64,
    pub stream_stall_timeout_ms: f64,
}

/// The live interactive token budget: the unified budget manager's config wins; a value out of
/// range is logged and the static task config used. -1 is "unbounded".
pub fn get_live_interactive_token_budget(deps: &BudgetDeps) -> Result<f64, AppError> {
    let live = match (deps.unified_budget_manager)() {
        Some(manager) => manager.interactive_token_budget()?,
        None => None,
    };
    if let Some(live) = live {
        if live >= -1.0 {
            return Ok(live);
        }
        let mut meta = Meta::new();
        meta.insert(
            "unifiedBudgetManagerSet",
            Value::Bool((deps.unified_budget_manager)().is_some()),
        );
        meta.insert("rawConfigValue", Value::Number(live));
        meta.insert(
            "fallbackUsed",
            Value::Number(deps.task_config.interactive_token_budget),
        );
        get_logger()
            .map_err(|e| AppError::new(e.to_string()))?
            .warn(
                "getLiveInteractiveTokenBudget: live value out of range",
                Some(meta),
            )
            .map_err(|e| AppError::new(e.message))?;
    }
    Ok(deps.task_config.interactive_token_budget)
}

/// The live interactive output-token cap with -1 read as no cap: what the run's Budget is seeded
/// with and what a mid-task raise reads again.
pub fn resolve_live_output_token_cap(deps: &BudgetDeps) -> Result<f64, AppError> {
    let live = get_live_interactive_token_budget(deps)?;
    Ok(if live == -1.0 { f64::INFINITY } else { live })
}

/// The USD the run may still spend under the global daily and monthly limits; infinity when
/// there is no manager, no snapshot or no limit.
pub fn resolve_live_cost_cap_usd(source: &BudgetManagerSource) -> Result<f64, AppError> {
    let snapshot = match source() {
        Some(manager) => manager.snapshot()?,
        None => None,
    };
    let Some(snapshot) = snapshot else {
        return Ok(f64::INFINITY);
    };
    let headrooms = [snapshot.daily, snapshot.monthly]
        .into_iter()
        .filter(|usage| usage.limit_usd > 0.0)
        .map(|usage| usage.limit_usd - usage.used_usd)
        .reduce(js_min);
    Ok(headrooms.map_or(f64::INFINITY, |lowest| js_max(0.0, lowest)))
}

/// The global headroom less what live reservations still hold. Remainders that dead owners left
/// (reconciled) are not counted.
pub fn resolve_unreserved_cost_cap_usd(source: &BudgetManagerSource) -> Result<f64, AppError> {
    let headroom = resolve_live_cost_cap_usd(source)?;
    if headroom == f64::INFINITY {
        return Ok(headroom);
    }
    let estimates = match source() {
        Some(manager) => manager.snapshot()?.and_then(|s| s.estimates),
        None => None,
    };
    let live = js_max(
        0.0,
        estimates.map_or(0.0, |e| e.outstanding_usd)
            - estimates.and_then(|e| e.reconciled_usd).unwrap_or(0.0),
    );
    Ok(js_max(0.0, headroom - live))
}

/// The seed the control plane resolves a run's clock and budget from.
pub fn build_policy_seed(deps: &BudgetDeps) -> Result<PolicySeed, AppError> {
    Ok(PolicySeed {
        stream_initial_timeout_ms: deps.stream_initial_timeout_ms,
        stream_stall_timeout_ms: deps.stream_stall_timeout_ms,
        provider_first_response_ms: DEFAULT_LLM_PROVIDER_FIRST_RESPONSE_TIMEOUT_MS,
        task_inactivity_ms: DEFAULT_TASK_INACTIVITY_TIMEOUT_MS,
        min_inactivity_over_stream_ratio: PHASE1B_MIN_INACTIVITY_OVER_STREAM_RATIO,
        output_token_cap: resolve_live_output_token_cap(deps)?,
        cost_cap_usd: resolve_live_cost_cap_usd(&deps.unified_budget_manager)?,
        task_hard_ms: None,
    })
}

fn iteration_limit(deps: &BudgetDeps, configured: f64) -> f64 {
    let limit = js_max(1.0, configured);
    match deps.max_iterations {
        // Zero and NaN are no limit.
        Some(max) if max != 0.0 && !max.is_nan() => js_min(max, limit),
        _ => limit,
    }
}

pub fn get_interactive_iteration_limit(deps: &BudgetDeps) -> f64 {
    iteration_limit(deps, deps.task_config.interactive_max_iterations)
}

pub fn get_background_epoch_iteration_limit(deps: &BudgetDeps) -> f64 {
    iteration_limit(deps, deps.task_config.background_epoch_max_iterations)
}

/// Whether an interactive run may roll into another epoch. The epoch cap is shared with
/// background runs.
pub fn can_auto_continue_interactive_epoch(deps: &BudgetDeps, completed_epoch_count: f64) -> bool {
    deps.task_config.interactive_auto_continue && under_epoch_cap(deps, completed_epoch_count)
}

pub fn can_auto_continue_background_epoch(deps: &BudgetDeps, completed_epoch_count: f64) -> bool {
    deps.task_config.background_auto_continue && under_epoch_cap(deps, completed_epoch_count)
}

fn under_epoch_cap(deps: &BudgetDeps, completed_epoch_count: f64) -> bool {
    let max = deps.task_config.background_max_epochs;
    max == 0.0 || completed_epoch_count < max
}
