//! `agents/multi/agent-budget-tracker.ts`: per-agent budget tracking over the daemon storage,
//! with reservations for work in flight.

use std::cell::RefCell;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_contracts::AppError;
use sb_contracts::agents::multi::agent_types::AgentId;
use sb_log::logger::{Meta, get_logger_safe};
use sb_records::daemon::daemon_storage::{DaemonStorage, DaemonStorageError, SourcedBudgetEntry};
use sb_rt::date_now;

/// 24 hours in milliseconds (as `BudgetTracker`).
const ROLLING_WINDOW_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;

/// A reservation older than this is treated as leaked and dropped when the total is read.
const RESERVATION_MAX_AGE_MS: f64 = 60.0 * 60.0 * 1000.0;

/// An in-flight commitment against an agent's cap that has not been spent yet.
struct BudgetReservation {
    agent_id: AgentId,
    estimate_usd: f64,
    /// Real cost already recorded against this reservation (shrinks it).
    charged_usd: f64,
    created_at: f64,
}

/// What `recordCost` and `settle` take besides the cost.
#[derive(Clone, Debug, Default)]
pub struct CostOptions {
    pub model: Option<String>,
    pub tokens_in: Option<f64>,
    pub tokens_out: Option<f64>,
    pub trigger_name: Option<String>,
    /// Charge this cost against an outstanding reservation.
    pub reservation_id: Option<String>,
}

/// The `BudgetUsage` of `toBudgetUsage` (it has no scope).
#[derive(Clone, Debug, PartialEq)]
pub struct AgentBudgetUsage {
    pub used_usd: f64,
    pub limit_usd: Option<f64>,
    pub pct: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AgentCommitment {
    pub used_usd: f64,
    pub reserved_usd: f64,
    pub committed_usd: f64,
    pub limit_usd: Option<f64>,
}

pub struct AgentBudgetTracker {
    storage: Rc<DaemonStorage>,
    reservations: RefCell<LinkedHashMap<String, BudgetReservation>>,
}

fn storage_error(error: DaemonStorageError) -> AppError {
    error.into()
}

fn random_uuid() -> String {
    let mut bytes = [0_u8; 16];
    #[allow(clippy::expect_used)]
    getrandom::fill(&mut bytes).expect("the system gives no random bytes");
    sb_js::uuid_v4(bytes)
}

fn to_budget_usage(used_usd: f64, limit_usd: Option<f64>) -> AgentBudgetUsage {
    let pct = match limit_usd {
        Some(limit) if limit > 0.0 => used_usd / limit,
        _ => 0.0,
    };
    AgentBudgetUsage {
        used_usd,
        limit_usd,
        pct,
    }
}

impl AgentBudgetTracker {
    pub fn new(storage: Rc<DaemonStorage>) -> Self {
        AgentBudgetTracker {
            storage,
            reservations: RefCell::default(),
        }
    }

    /// Applies the migrations the columns need; before any budget operation.
    pub fn initialize(&self) -> Result<(), AppError> {
        self.storage.migrate_agent_budget().map_err(storage_error)?;
        self.storage.migrate_budget_source().map_err(storage_error)
    }

    /// Records an LLM cost entry for a specific agent.
    pub fn record_cost(
        &self,
        agent_id: &AgentId,
        cost_usd: f64,
        opts: Option<&CostOptions>,
    ) -> Result<(), AppError> {
        if let Some(id) = opts
            .and_then(|o| o.reservation_id.as_deref())
            .filter(|id| !id.is_empty())
            && let Some(reservation) = self.reservations.borrow_mut().get_mut(id)
        {
            reservation.charged_usd += cost_usd;
        }
        // Labelled as agent spend, not left to the column's 'daemon' default.
        self.storage
            .insert_budget_entry_with_source(&SourcedBudgetEntry {
                cost_usd,
                model: opts.and_then(|o| o.model.clone()),
                tokens_in: opts.and_then(|o| o.tokens_in),
                tokens_out: opts.and_then(|o| o.tokens_out),
                trigger_name: opts.and_then(|o| o.trigger_name.clone()),
                timestamp: date_now(),
                source: "agent".to_owned(),
                agent_id: Some(agent_id.clone()),
                task_id: None,
                campaign_id: None,
            })
            .map_err(storage_error)
    }

    pub fn get_agent_usage(
        &self,
        agent_id: &AgentId,
        cap_usd: Option<f64>,
    ) -> Result<AgentBudgetUsage, AppError> {
        let window_start = date_now() - ROLLING_WINDOW_MS;
        let used = self
            .storage
            .sum_budget_since_for_agent(window_start, agent_id)
            .map_err(storage_error)?;
        Ok(to_budget_usage(used, cap_usd))
    }

    /// Usage of all agents plus the entries without an agent.
    pub fn get_global_usage(
        &self,
        global_cap_usd: Option<f64>,
    ) -> Result<AgentBudgetUsage, AppError> {
        let window_start = date_now() - ROLLING_WINDOW_MS;
        let used = self
            .storage
            .sum_budget_since(window_start)
            .map_err(storage_error)?;
        Ok(to_budget_usage(used, global_cap_usd))
    }

    /// Reserves an estimate against an agent's cap; the caller settles or releases it.
    pub fn reserve(&self, agent_id: &AgentId, estimate_usd: f64) -> String {
        let id = random_uuid();
        self.reservations.borrow_mut().insert(
            id.clone(),
            BudgetReservation {
                agent_id: agent_id.clone(),
                estimate_usd: if estimate_usd > 0.0 {
                    estimate_usd
                } else {
                    0.0
                },
                charged_usd: 0.0,
                created_at: date_now(),
            },
        );
        id
    }

    /// Drops a reservation without charging anything. Idempotent.
    pub fn release(&self, reservation_id: &str) {
        self.reservations.borrow_mut().remove(reservation_id);
    }

    /// Replaces a reservation with the run's real cost, less what was already billed.
    pub fn settle(
        &self,
        reservation_id: &str,
        agent_id: &AgentId,
        cost_usd: f64,
        opts: Option<&CostOptions>,
    ) -> Result<(), AppError> {
        let reservation = self.reservations.borrow_mut().remove(reservation_id);
        let unbilled = cost_usd - reservation.map_or(0.0, |r| r.charged_usd);
        if unbilled > 0.0 {
            self.record_cost(agent_id, unbilled, opts)?;
        }
        Ok(())
    }

    /// Total still reserved for an agent's in-flight work; leaked reservations are dropped.
    pub fn get_agent_reserved_usd(&self, agent_id: &AgentId) -> f64 {
        let now = date_now();
        let mut leaked = 0.0;
        let mut reserved = 0.0;
        {
            let mut reservations = self.reservations.borrow_mut();
            let mut expired = Vec::new();
            for (id, reservation) in reservations.iter() {
                if now - reservation.created_at > RESERVATION_MAX_AGE_MS {
                    expired.push(id.clone());
                    leaked += 1.0;
                    continue;
                }
                if &reservation.agent_id != agent_id {
                    continue;
                }
                // `Math.max(0, x)`, which keeps a NaN.
                let left = reservation.estimate_usd - reservation.charged_usd;
                reserved += if left.is_nan() { left } else { left.max(0.0) };
            }
            for id in expired {
                reservations.remove(&id);
            }
        }
        if leaked > 0.0 {
            let mut meta = Meta::new();
            meta.insert("leaked", leaked);
            meta.insert("maxAgeMs", RESERVATION_MAX_AGE_MS);
            let _ = get_logger_safe().warn(
                "Dropped leaked agent budget reservations older than the reservation ceiling",
                Some(meta),
            );
        }
        reserved
    }

    /// Recorded spend plus the unbilled rest of the in-flight reservations.
    pub fn get_agent_commitment(
        &self,
        agent_id: &AgentId,
        cap_usd: Option<f64>,
    ) -> Result<AgentCommitment, AppError> {
        let used_usd = self.get_agent_usage(agent_id, cap_usd)?.used_usd;
        let reserved_usd = self.get_agent_reserved_usd(agent_id);
        Ok(AgentCommitment {
            used_usd,
            reserved_usd,
            committed_usd: used_usd + reserved_usd,
            limit_usd: cap_usd,
        })
    }

    pub fn is_agent_exceeded(&self, agent_id: &AgentId, cap_usd: f64) -> Result<bool, AppError> {
        Ok(self.get_agent_usage(agent_id, Some(cap_usd))?.pct >= 1.0)
    }

    /// Agent id to used USD within the window, in the query's order.
    pub fn get_all_agent_usages(&self) -> Result<Vec<(AgentId, f64)>, AppError> {
        let window_start = date_now() - ROLLING_WINDOW_MS;
        self.storage
            .sum_budget_group_by_agent(window_start)
            .map_err(storage_error)
    }
}
