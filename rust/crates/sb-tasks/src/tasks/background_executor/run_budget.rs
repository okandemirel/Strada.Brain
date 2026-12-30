//! The wallet around a run: its reservation and what its provider calls record.

use std::rc::Rc;

use sb_budget::budget::budget_types::{BudgetSource, CostMetadata};
use sb_budget::daemon::budget::budget_tracker::CostOptions;
use sb_contracts::AppError;
use sb_contracts::daemon::daemon_types::TaskOrigin;
use sb_contracts::tasks::types::{Task, TaskUsageEvent};
use sb_log::logger::Level;
use sb_values::common::cost_model::{CacheableTokenUsage, estimate_cost_with_cache};

use super::log;
use super::ports::RunWallet;
use super::scheduler::BackgroundExecutor;

/// What a reservation attempt answered.
pub(super) enum Reserved {
    Refused,
    Id(String),
}

fn non_empty(text: Option<&str>) -> Option<String> {
    text.filter(|t| !t.is_empty()).map(str::to_owned)
}

/// Whose allowance a task's spend lands on.
pub(super) fn budget_source_of(task: &Task) -> BudgetSource {
    if non_empty(task.agent_id.as_deref()).is_some() {
        BudgetSource::Agent
    } else if task.origin == Some(TaskOrigin::Daemon) {
        BudgetSource::Daemon
    } else {
        BudgetSource::Chat
    }
}

impl BackgroundExecutor {
    /// The sink of a task's usage events; none without a wallet or a tracker.
    pub(super) fn build_usage_recorder(&self, task: &Task) -> Option<Rc<dyn Fn(TaskUsageEvent)>> {
        if self.wallet.borrow().is_none() && self.daemon_budget_tracker.borrow().is_none() {
            return None;
        }
        let me = self.clone();
        let task = task.clone();
        Some(Rc::new(move |usage: TaskUsageEvent| {
            let cost = estimate_cost_with_cache(
                &CacheableTokenUsage {
                    input_tokens: usage.input_tokens,
                    output_tokens: usage.output_tokens,
                    cache_creation_input_tokens: usage.cache_creation_input_tokens,
                    cache_read_input_tokens: usage.cache_read_input_tokens,
                    model: usage.model.clone(),
                },
                &usage.provider,
            );
            if cost <= 0.0 {
                return;
            }
            let model = Some(
                usage
                    .model
                    .clone()
                    .unwrap_or_else(|| usage.provider.clone()),
            );
            let wallet = me.wallet.borrow().clone();
            if let Some(wallet) = wallet {
                // Booked spend shrinks the run's reservation, so it is not counted twice.
                let reservation_id = me.run_reservations.borrow().get(&task.id).cloned();
                let recorded = wallet.record_cost(
                    cost,
                    budget_source_of(&task),
                    &CostMetadata {
                        model,
                        tokens_in: Some(usage.input_tokens),
                        tokens_out: Some(usage.output_tokens),
                        trigger_name: task.trigger_name.clone(),
                        agent_id: non_empty(task.agent_id.as_deref()),
                        reservation_id: non_empty(reservation_id.as_deref()),
                        task_id: Some(task.id.clone()),
                        campaign_id: non_empty(task.campaign_id.as_deref()),
                    },
                );
                report_unrecorded(recorded);
                return;
            }
            let tracker = me.daemon_budget_tracker.borrow().clone();
            if let Some(tracker) = tracker {
                report_unrecorded(tracker.record_cost(
                    cost,
                    Some(CostOptions {
                        model,
                        tokens_in: Some(usage.input_tokens),
                        tokens_out: Some(usage.output_tokens),
                        trigger_name: task.trigger_name.clone(),
                    }),
                ));
            }
        }))
    }

    /// Reserve this run's headroom. A wallet that cannot be reserved parks the run.
    pub(super) fn reserve_run_budget(&self, task: &Task) -> Option<Reserved> {
        let wallet = self.wallet.borrow().clone()?;
        if !wallet.can_reserve() {
            return Some(Reserved::Refused);
        }
        let reserved = self
            .run_estimate_usd(wallet.as_ref(), task)
            .and_then(|estimate| {
                wallet.reserve_if_affordable(
                    estimate,
                    budget_source_of(task),
                    task.agent_id.as_deref(),
                )
            });
        Some(match reserved {
            Ok(None) => Reserved::Refused,
            Ok(Some(id)) => {
                self.run_reservations
                    .borrow_mut()
                    .insert(task.id.clone(), id.clone());
                Reserved::Id(id)
            }
            Err(error) => {
                log::safe(
                    Level::Warn,
                    "Budget reservation could not be taken for a task run — waiting for budget",
                    &[
                        ("taskId", task.id.as_str().into()),
                        ("error", error.message.into()),
                    ],
                );
                Reserved::Refused
            }
        })
    }

    /// Is the wallet still closed to this task's next run? An error is the caller's "walled".
    pub(super) fn budget_still_walls(&self, task: &Task) -> Result<bool, AppError> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(stubbed) = self.stubs.get().budget_still_walls {
            return Ok(stubbed);
        }
        let Some(wallet) = self.wallet.borrow().clone() else {
            return Ok(false);
        };
        if wallet.is_global_exceeded(None)? {
            return Ok(true);
        }
        if !wallet.answers_can_spend() {
            return Ok(false);
        }
        let can_spend = wallet.can_spend(
            self.run_estimate_usd(wallet.as_ref(), task)?,
            budget_source_of(task),
            task.agent_id.as_deref(),
        )?;
        Ok(!can_spend)
    }

    /// What a run of this task reserves: its own estimate, else the configured default.
    fn run_estimate_usd(&self, wallet: &dyn RunWallet, task: &Task) -> Result<f64, AppError> {
        let own = self.manager().and_then(|m| m.estimated_cost_usd(&task.id));
        match own.filter(|own| own.is_finite() && *own > 0.0) {
            Some(own) => Ok(own),
            None => wallet.get_task_reservation_usd(),
        }
    }

    /// Release this run's reservation; the second call finds nothing.
    pub(super) fn release_run_budget(&self, task: &Task) {
        let id = self.run_reservations.borrow().get(&task.id).cloned();
        let Some(id) = id.filter(|id| !id.is_empty()) else {
            return;
        };
        self.run_reservations.borrow_mut().remove(&task.id);
        let wallet = self.wallet.borrow().clone();
        if let Some(wallet) = wallet
            && let Err(error) = wallet.release(&id)
        {
            log::safe(
                Level::Warn,
                "Budget reservation could not be released",
                &[
                    ("taskId", task.id.as_str().into()),
                    ("error", error.message.into()),
                ],
            );
        }
    }
}

/// The sink returns nothing, so what a record throws ends here.
fn report_unrecorded(recorded: Result<(), AppError>) {
    if let Err(error) = recorded {
        log::log(
            Level::Warn,
            "A run's cost could not be recorded",
            &[("error", error.message.into())],
        );
    }
}
