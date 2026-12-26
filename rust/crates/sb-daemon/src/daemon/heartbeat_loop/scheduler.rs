//! The loop itself: its collaborators, its timer and one tick.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use sb_budget::budget::unified_budget_manager::UnifiedBudgetManager;
use sb_budget::daemon::budget::budget_tracker::{BudgetTracker, BudgetUsage};
use sb_contracts::config::subsystem_config_types::DaemonConfig;
use sb_contracts::daemon::daemon_events::{DaemonEvent, DaemonMaintenanceEvent, DaemonTickEvent};
use sb_contracts::daemon::daemon_types::DaemonStatusSnapshot;
use sb_contracts::traits::{AgentCoreLoop, TaskControl, TaskListener};
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::Value;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_records::daemon::daemon_storage::{DaemonStorage, LedgerRetention};
use sb_rt::{
    AbortController, AbortReason, AbortSignal, Emit, TimerHandle, date_now, detach, set_timeout,
    start,
};

use super::jobs::{
    BUDGET_ENTRY_RETENTION_DAYS, DEPLOYMENT_LOG_RETENTION_DAYS, NOTIFICATION_HISTORY_RETENTION_DAYS,
};
use super::{TriggerFireGate, TriggerFireOutcome};
use crate::daemon::dedup::trigger_deduplicator::TriggerDeduplicator;
use crate::daemon::error::DaemonError;
use crate::daemon::resilience::circuit_breaker::{CircuitBreaker, CircuitBreakerSnapshot};
use crate::daemon::security::approval_queue::ApprovalQueue;
use crate::daemon::security::daemon_security_policy::DaemonSecurityPolicy;
use crate::daemon::trigger_registry::TriggerRegistry;

pub(super) const MS_PER_DAY: f64 = 86_400_000.0;

/// The part of the identity manager the loop uses.
pub trait IdentityActivity {
    fn record_activity(&self) -> Result<(), AppError>;
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConsolidationCycle {
    pub status: String,
    pub processed: f64,
    pub remaining: f64,
    pub clusters_found: f64,
    pub cost_usd: f64,
}

/// The part of the consolidation engine the loop uses.
pub trait ConsolidationEngine {
    /// `runCycle(signal)`: the work before its first await is done by the call.
    fn run_cycle(
        &self,
        signal: AbortSignal,
    ) -> LocalFuture<'static, Result<ConsolidationCycle, AppError>>;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DeployReadiness {
    pub ready: bool,
}

/// The part of the deploy trigger the loop uses.
pub trait DeployTrigger {
    fn trigger_readiness_check(&self) -> LocalFuture<'static, Result<DeployReadiness, AppError>>;
}

/// What `new HeartbeatLoop(...)` is given; `provider_health` stands for the process-wide
/// registry of the original.
pub struct HeartbeatParts {
    pub registry: Rc<TriggerRegistry>,
    pub task_manager: Rc<dyn TaskControl>,
    pub budget_tracker: Rc<BudgetTracker>,
    pub security_policy: Rc<DaemonSecurityPolicy>,
    pub approval_queue: Rc<ApprovalQueue>,
    pub storage: Rc<DaemonStorage>,
    pub identity_manager: Option<Rc<dyn IdentityActivity>>,
    pub event_bus: Rc<dyn Emit<DaemonEvent>>,
    pub config: DaemonConfig,
    pub deduplicator: Option<Rc<TriggerDeduplicator>>,
    pub provider_health: ProviderHealthRegistry,
}

/// `getDaemonStatus()`; the budget usage says which spend it sums.
#[derive(Clone, Debug, PartialEq)]
pub struct DaemonStatus {
    pub running: bool,
    pub interval_ms: f64,
    pub trigger_count: f64,
    pub last_tick: Option<f64>,
    pub budget_usage: BudgetUsage,
}

impl From<DaemonStatus> for DaemonStatusSnapshot {
    fn from(status: DaemonStatus) -> Self {
        DaemonStatusSnapshot {
            running: status.running,
            interval_ms: status.interval_ms,
            trigger_count: status.trigger_count,
            last_tick: status.last_tick,
            budget_usage: sb_contracts::daemon::daemon_types::DaemonBudgetUsage {
                used_usd: status.budget_usage.used_usd,
                limit_usd: status.budget_usage.limit_usd,
                pct: status.budget_usage.pct,
            },
        }
    }
}

#[derive(Default)]
pub(super) struct State {
    interval: Option<TimerHandle>,
    pub(super) running: bool,
    last_tick: Option<f64>,
    /// Bumped by every start and stop, so that a timer of an earlier run does not arm the
    /// next one.
    generation: u64,
    pub(super) active_trigger_tasks: HashMap<String, String>,
    /// A trigger's submitted task until it settles: its outcome feeds the circuit breaker.
    pub(super) trigger_by_task: HashMap<String, String>,
    pub(super) task_outcome_listeners: Option<Vec<(&'static str, TaskListener)>>,
    /// In the order they were made.
    pub(super) circuit_breakers: Vec<(String, Rc<CircuitBreaker>)>,
    /// The triggers that have their state store, by address.
    pub(super) triggers_with_state: HashSet<usize>,
    pub(super) budget_exceeded_emitted: bool,
    pub(super) budget_warning_emitted: bool,
    last_ledger_prune_at: Option<f64>,
    pub(super) daemon_sub_limit_exceeded_emitted: bool,
    pub(super) global_budget_exceeded_emitted: bool,
    /// An outage of every provider is announced once.
    providers_cooling_emitted: bool,
    consolidation_engine: Option<(Rc<dyn ConsolidationEngine>, f64)>,
    consolidation_abort: Option<Rc<AbortController>>,
    consolidation_running: bool,
    last_user_activity: f64,
    pub(super) deploy_trigger: Option<Rc<dyn DeployTrigger>>,
    pub(super) deploy_readiness_check_in_flight: bool,
    pub(super) unified_budget_manager: Option<Rc<UnifiedBudgetManager>>,
    agent_core: Option<Rc<dyn AgentCoreLoop>>,
}

pub(super) struct Inner {
    pub(super) parts: HeartbeatParts,
    pub(super) state: RefCell<State>,
}

#[derive(Clone)]
pub struct HeartbeatLoop(pub(super) Rc<Inner>);

impl HeartbeatLoop {
    pub fn new(parts: HeartbeatParts) -> Self {
        let state = State {
            last_user_activity: date_now(),
            ..State::default()
        };
        HeartbeatLoop(Rc::new(Inner {
            parts,
            state: RefCell::new(state),
        }))
    }

    /// Loads the circuit states, marks the daemon running and arms the first tick.
    pub fn start(&self) -> Result<(), DaemonError> {
        let parts = &self.0.parts;
        {
            let mut state = self.0.state.borrow_mut();
            if state.running {
                return Ok(());
            }
            state.running = true;
            state.generation += 1;
        }

        for (name, data) in parts.storage.get_all_circuit_states()? {
            let breaker = CircuitBreaker::deserialize(
                CircuitBreakerSnapshot {
                    state: data.state,
                    consecutive_failures: data.consecutive_failures,
                    last_failure_time: data.last_failure_time.unwrap_or(0.0),
                    cooldown_ms: data.cooldown_ms,
                },
                parts.config.backoff.failure_threshold,
                parts.config.backoff.base_cooldown_ms,
                parts.config.backoff.max_cooldown_ms,
            );
            self.set_circuit_breaker(name, Rc::new(breaker));
        }

        self.subscribe_task_outcomes();

        parts
            .storage
            .set_daemon_state("daemon_was_running", "true")?;

        let budget = match parts.config.budget.daily_budget_usd {
            Some(usd) if usd != 0.0 && !usd.is_nan() => {
                format!("${}", sb_js::number::number_to_string(usd))
            }
            _ => "unlimited".to_owned(),
        };
        super::events_and_state::log_info(
            "Daemon heartbeat started",
            [
                ("intervalMs", parts.config.heartbeat.interval_ms.into()),
                ("triggers", (parts.registry.count() as f64).into()),
                ("budget", Value::String(budget.into())),
            ],
        );

        // A timer armed again after each tick, so that a long tick neither drifts nor
        // overlaps.
        self.schedule_next_tick(parts.config.heartbeat.interval_ms);
        Ok(())
    }

    fn schedule_next_tick(&self, delay_ms: f64) {
        let interval_ms = self.0.parts.config.heartbeat.interval_ms;
        let armed_generation = self.0.state.borrow().generation;
        let this = self.clone();
        let handle = set_timeout(delay_ms, move || {
            detach("heartbeat tick", async move {
                let began = date_now();
                let tick = this.clone().tick();
                if let Err(error) = start(async { tick.await.map_err(AppError::from) }).await {
                    let message = error.message;
                    super::events_and_state::log_error(
                        "Heartbeat tick failed",
                        [("error", Value::String(message.into()))],
                    );
                }
                {
                    let state = this.0.state.borrow();
                    if !state.running || armed_generation != state.generation {
                        return Ok(());
                    }
                }
                let elapsed = date_now() - began;
                this.schedule_next_tick(sb_js::number::js_max(0.0, interval_ms - elapsed));
                Ok(())
            });
        });
        handle.unref();
        self.0.state.borrow_mut().interval = Some(handle);
    }

    /// Pauses the loop. Triggers stay registered and armed for a later `start`.
    pub fn stop(&self) -> Result<(), DaemonError> {
        let breakers = {
            let mut state = self.0.state.borrow_mut();
            if !state.running {
                return Ok(());
            }
            state.running = false;
            state.generation += 1;
            if let Some(timer) = state.interval.take() {
                timer.clear();
            }
            state.circuit_breakers.clone()
        };
        for (name, breaker) in breakers {
            self.persist_circuit_state(&name, &breaker)?;
        }
        self.0
            .parts
            .storage
            .set_daemon_state("daemon_was_running", "false")?;
        super::events_and_state::log_info("Daemon heartbeat stopped", []);
        Ok(())
    }

    /// Stops and releases every trigger. The loop cannot be started again.
    pub async fn shutdown(self) -> Result<(), DaemonError> {
        self.stop()?;
        let listeners = self.0.state.borrow_mut().task_outcome_listeners.take();
        for (event, listener) in listeners.unwrap_or_default() {
            self.0.parts.task_manager.off(event, &listener);
        }
        let triggers = self.0.parts.registry.get_all();
        if triggers.is_empty() {
            return Ok(());
        }
        let disposals = triggers
            .iter()
            .map(|trigger| {
                let trigger = Rc::clone(trigger);
                start(async move {
                    match trigger.dispose() {
                        Some(disposal) => disposal.await,
                        None => Ok(()),
                    }
                })
            })
            .collect();
        let results: Vec<Result<(), AppError>> = sb_rt::all(disposals).await;
        for (trigger, result) in triggers.iter().zip(results) {
            if let Err(error) = result {
                super::events_and_state::log_warn(
                    "Trigger dispose failed during shutdown",
                    [
                        ("trigger", Value::String(trigger.metadata().name.into())),
                        ("error", Value::String(error.message.into())),
                    ],
                );
            }
        }
        Ok(())
    }

    /// One tick: every active trigger in turn, so that the budget is not raced for.
    pub async fn tick(self) -> Result<(), DaemonError> {
        let parts = &self.0.parts;
        if !self.0.state.borrow().running {
            return Ok(());
        }
        let now = date_now();

        parts.approval_queue.expire_stale()?;

        let retention_ms = parts.config.trigger_fire_retention_days * MS_PER_DAY;
        match parts
            .storage
            .prune_trigger_fire_history_by_age(retention_ms)
        {
            Ok(pruned) if pruned > 0.0 => {
                super::events_and_state::log_debug(
                    "Trigger fire history pruned",
                    [("count", pruned.into())],
                );
                self.emit(DaemonEvent::DaemonMaintenance(DaemonMaintenanceEvent {
                    r#type: "trigger_history_pruned".to_owned(),
                    count: pruned,
                    timestamp: now,
                }));
            }
            Ok(_) => {}
            Err(error) => super::events_and_state::log_warn(
                "Failed to prune trigger fire history",
                [("error", Value::String(error.to_string().into()))],
            ),
        }

        // The other append-only ledgers: on the first tick, then daily.
        let prune_due = self
            .0
            .state
            .borrow()
            .last_ledger_prune_at
            .is_none_or(|at| now - at >= MS_PER_DAY);
        if prune_due {
            self.0.state.borrow_mut().last_ledger_prune_at = Some(now);
            self.prune_ledgers(now);
        }

        // Read before consolidation, which spends too.
        let budget_refusal = self.unified_budget_refusal(now)?;

        self.consolidate_when_idle(now, budget_refusal.is_none());

        let triggers = parts.registry.get_active();
        self.emit(DaemonEvent::DaemonTick(DaemonTickEvent {
            timestamp: now,
            trigger_count: triggers.len() as f64,
        }));

        let budget_usage = parts.budget_tracker.get_usage()?;

        if budget_refusal.is_some() {
            self.0.state.borrow_mut().last_tick = Some(now);
            return Ok(());
        }

        // With every provider cooling down a task could only fail.
        if parts.provider_health.are_all_unavailable() {
            let announced = std::mem::replace(
                &mut self.0.state.borrow_mut().providers_cooling_emitted,
                true,
            );
            if !announced {
                super::events_and_state::log_info(
                    "Triggers skipped — every provider is cooling down",
                    [("triggers", (triggers.len() as f64).into())],
                );
            }
            self.0.state.borrow_mut().last_tick = Some(now);
            return Ok(());
        }
        self.0.state.borrow_mut().providers_cooling_emitted = false;

        for trigger in triggers {
            let outcome = self.evaluate_trigger(&trigger, now, &budget_usage, false)?;
            // Over budget: no later trigger fires this tick either.
            if matches!(
                outcome,
                TriggerFireOutcome::Refused {
                    gate: TriggerFireGate::BudgetExceeded,
                    ..
                }
            ) {
                break;
            }
        }

        // The agent core is not run beside a user's own task.
        let agent_core = self.0.state.borrow().agent_core.clone();
        if let Some(core) = agent_core
            && !parts.task_manager.has_active_foreground_tasks()?
        {
            start(core.tick()).await?;
        }

        self.0.state.borrow_mut().last_tick = Some(now);
        Ok(())
    }

    fn prune_ledgers(&self, now: f64) {
        let pruned = self.0.parts.storage.prune_ledgers(LedgerRetention {
            notification_retention_ms: NOTIFICATION_HISTORY_RETENTION_DAYS * MS_PER_DAY,
            deployment_retention_ms: DEPLOYMENT_LOG_RETENTION_DAYS * MS_PER_DAY,
            budget_retention_ms: BUDGET_ENTRY_RETENTION_DAYS * MS_PER_DAY,
            now: Some(now),
        });
        match pruned {
            Ok(p) if p.notifications + p.deployments + p.budget_entries > 0.0 => {
                super::events_and_state::log_info(
                    "Daemon ledgers pruned",
                    [
                        ("notifications", p.notifications.into()),
                        ("deployments", p.deployments.into()),
                        ("budgetEntries", p.budget_entries.into()),
                    ],
                );
            }
            Ok(_) => {}
            Err(error) => super::events_and_state::log_warn(
                "Failed to prune daemon ledgers",
                [("error", Value::String(error.to_string().into()))],
            ),
        }
    }

    /// Starts a consolidation cycle, which runs beside the loop, when the user has been idle.
    fn consolidate_when_idle(&self, now: f64, within_budget: bool) {
        let engine = {
            let state = self.0.state.borrow();
            match &state.consolidation_engine {
                Some((engine, idle_minutes))
                    if !state.consolidation_running
                        && within_budget
                        && now - state.last_user_activity >= idle_minutes * 60_000.0 =>
                {
                    Rc::clone(engine)
                }
                _ => return,
            }
        };
        if self.0.parts.provider_health.are_all_unavailable() {
            return;
        }
        let controller = Rc::new(AbortController::new());
        let signal = controller.signal().clone();
        {
            let mut state = self.0.state.borrow_mut();
            state.consolidation_running = true;
            state.consolidation_abort = Some(controller);
        }
        let cycle = start(engine.run_cycle(signal));
        let this = self.clone();
        detach("consolidation cycle", async move {
            // `then`, `catch` and `finally` each take their turn of the queue.
            match cycle.await {
                Ok(result) => {
                    if result.status == "completed" || result.status == "interrupted" {
                        this.emit(DaemonEvent::DaemonMaintenance(DaemonMaintenanceEvent {
                            r#type: format!("consolidation_{}", result.status),
                            count: result.processed,
                            timestamp: date_now(),
                        }));
                        super::events_and_state::log_info(
                            "Consolidation cycle finished",
                            [
                                ("status", Value::String(result.status.as_str().into())),
                                ("processed", result.processed.into()),
                                ("clusters", result.clusters_found.into()),
                                ("cost", result.cost_usd.into()),
                            ],
                        );
                    }
                    sb_rt::yield_now().await;
                }
                Err(error) => {
                    sb_rt::yield_now().await;
                    super::events_and_state::log_warn(
                        "Consolidation cycle failed",
                        [("error", Value::String(error.message.into()))],
                    );
                }
            }
            sb_rt::yield_now().await;
            let mut state = this.0.state.borrow_mut();
            state.consolidation_running = false;
            state.consolidation_abort = None;
            Ok(())
        });
    }

    pub(super) fn emit(&self, event: DaemonEvent) {
        self.0.parts.event_bus.emit(&event);
    }

    pub fn is_running(&self) -> bool {
        self.0.state.borrow().running
    }

    pub fn get_daemon_status(&self) -> Result<DaemonStatus, DaemonError> {
        let parts = &self.0.parts;
        let (running, last_tick) = {
            let state = self.0.state.borrow();
            (state.running, state.last_tick)
        };
        Ok(DaemonStatus {
            running,
            interval_ms: parts.config.heartbeat.interval_ms,
            trigger_count: parts.registry.count() as f64,
            last_tick,
            budget_usage: parts.budget_tracker.get_usage()?,
        })
    }

    pub fn get_security_policy(&self) -> Rc<DaemonSecurityPolicy> {
        Rc::clone(&self.0.parts.security_policy)
    }

    pub fn get_deduplicator(&self) -> Option<Rc<TriggerDeduplicator>> {
        self.0.parts.deduplicator.clone()
    }

    pub fn set_consolidation_engine(&self, engine: Rc<dyn ConsolidationEngine>, idle_minutes: f64) {
        self.0.state.borrow_mut().consolidation_engine = Some((engine, idle_minutes));
    }

    pub fn set_deploy_trigger(&self, trigger: Rc<dyn DeployTrigger>) {
        self.0.state.borrow_mut().deploy_trigger = Some(trigger);
    }

    pub fn set_agent_core(&self, core: Rc<dyn AgentCoreLoop>) {
        self.0.state.borrow_mut().agent_core = Some(core);
    }

    pub fn set_unified_budget_manager(&self, manager: Rc<UnifiedBudgetManager>) {
        self.0.state.borrow_mut().unified_budget_manager = Some(manager);
    }

    /// The user sent a message: idle time starts again and a consolidation cycle is aborted.
    pub fn on_user_activity(&self, chat_id: Option<&str>) {
        let core = self.0.state.borrow().agent_core.clone();
        if let Some(core) = core {
            core.on_user_activity(chat_id);
        }
        let abort = {
            let mut state = self.0.state.borrow_mut();
            state.last_user_activity = date_now();
            state
                .consolidation_abort
                .clone()
                .filter(|_| state.consolidation_running)
        };
        if let Some(controller) = abort {
            controller.abort(AbortReason::Aborted);
            super::events_and_state::log_info("Consolidation interrupted by user activity", []);
        }
    }
}
