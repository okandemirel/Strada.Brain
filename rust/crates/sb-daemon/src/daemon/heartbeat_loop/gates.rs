//! One trigger through every gate, and what kept it from firing.

use std::rc::Rc;

use sb_budget::daemon::budget::budget_tracker::BudgetUsage;
use sb_contracts::AppError;
use sb_contracts::daemon::daemon_events::{DaemonEvent, TriggerFailedEvent};
use sb_contracts::daemon::daemon_types::{ITrigger, TriggerType};
use sb_contracts::daemon::reporting::notification_types::TriggerFireResult;
use sb_contracts::tasks::types::ACTIVE_STATUSES;
use sb_js::json::Value;
use sb_records::daemon::daemon_storage::TriggerFireInsert;

use super::HeartbeatLoop;
use crate::daemon::error::DaemonError;

/// The gate that kept a trigger from firing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriggerFireGate {
    Stopped,
    Disabled,
    CircuitOpen,
    BudgetExceeded,
    TaskActive,
    ForegroundActive,
    NotDue,
    Deduplicated,
    SubmitFailed,
    Failed,
}

impl TriggerFireGate {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stopped => "stopped",
            Self::Disabled => "disabled",
            Self::CircuitOpen => "circuit_open",
            Self::BudgetExceeded => "budget_exceeded",
            Self::TaskActive => "task_active",
            Self::ForegroundActive => "foreground_active",
            Self::NotDue => "not_due",
            Self::Deduplicated => "deduplicated",
            Self::SubmitFailed => "submit_failed",
            Self::Failed => "failed",
        }
    }
}

/// What one evaluation did; also the answer `strada daemon trigger <name>` prints.
#[derive(Clone, Debug, PartialEq)]
pub enum TriggerFireOutcome {
    Submitted {
        task_id: String,
    },
    /// The fire enqueued an approval; no task is submitted.
    Approval,
    Refused {
        gate: TriggerFireGate,
        reason: String,
    },
    NotFound,
}

pub(super) fn refused(gate: TriggerFireGate, reason: impl Into<String>) -> TriggerFireOutcome {
    TriggerFireOutcome::Refused {
        gate,
        reason: reason.into(),
    }
}

/// Why there is nothing to fire. A manual fire overrides only a cron schedule; the others fire
/// on content, which it must not invent.
fn not_due_reason(kind: TriggerType) -> &'static str {
    match kind {
        TriggerType::Checklist => "no checklist item is due",
        TriggerType::FileWatch => "no file changes are waiting",
        TriggerType::Webhook => "no webhook events are waiting",
        TriggerType::Deploy => {
            "there is no deployment to propose (readiness not confirmed, a proposal already pending, a deployment running, or cooling down)"
        }
        TriggerType::Cron => "no occurrence is due",
    }
}

impl HeartbeatLoop {
    /// The trigger's previous task while it still runs.
    fn still_active_task(&self, name: &str, now: f64) -> Result<Option<String>, DaemonError> {
        let existing = self
            .0
            .state
            .borrow()
            .active_trigger_tasks
            .get(name)
            .cloned();
        let Some(task_id) = existing.filter(|id| !id.is_empty()) else {
            return Ok(None);
        };
        let task = self.0.parts.task_manager.get_status(task_id.clone())?;
        if task.is_some_and(|task| ACTIVE_STATUSES.contains(&task.status)) {
            super::events_and_state::log_debug(
                "Trigger skipped (task still active)",
                [
                    ("trigger", Value::String(name.into())),
                    ("taskId", Value::String(task_id.as_str().into())),
                ],
            );
            self.record_fire_history(TriggerFireInsert {
                trigger_name: name.to_owned(),
                result: TriggerFireResult::Deduplicated,
                duration_ms: None,
                task_id: Some(task_id.clone()),
                timestamp: now,
            });
            return Ok(Some(task_id));
        }
        self.0.state.borrow_mut().active_trigger_tasks.remove(name);
        Ok(None)
    }

    /// What each tick does for each active trigger, and `fire_now` for one. `manual` changes
    /// one thing: a cron trigger fires though no occurrence is due.
    pub(super) fn evaluate_trigger(
        &self,
        trigger: &Rc<dyn ITrigger>,
        now: f64,
        budget_usage: &BudgetUsage,
        manual: bool,
    ) -> Result<TriggerFireOutcome, DaemonError> {
        let name = trigger.metadata().name;
        self.attach_trigger_state(trigger);

        let cb = self.get_or_create_circuit_breaker(&name);
        if cb.is_open() {
            super::events_and_state::log_debug(
                "Trigger skipped (circuit open)",
                [("trigger", Value::String(name.as_str().into()))],
            );
            return Ok(refused(
                TriggerFireGate::CircuitOpen,
                format!(
                    "its circuit breaker is OPEN after repeated failures (reset it with `strada daemon reset {name}`)"
                ),
            ));
        }

        if let Some(reason) = self.daemon_budget_refusal(budget_usage, now)? {
            return Ok(refused(TriggerFireGate::BudgetExceeded, reason));
        }

        if let Some(task_id) = self.still_active_task(&name, now)? {
            return Ok(refused(
                TriggerFireGate::TaskActive,
                format!("its previous task {task_id} is still running"),
            ));
        }

        if self.0.parts.config.heartbeat.idle_pause
            && self.0.parts.task_manager.has_active_foreground_tasks()?
        {
            super::events_and_state::log_debug(
                "Trigger skipped (foreground task active)",
                [("trigger", Value::String(name.as_str().into()))],
            );
            return Ok(refused(
                TriggerFireGate::ForegroundActive,
                "a foreground task is running and daemon idle pause is on",
            ));
        }

        // A manual fire still asks, so that an occurrence due now is consumed by it.
        let fired = (|| -> Result<TriggerFireOutcome, DaemonError> {
            let due = trigger.should_fire(now)?;
            let kind = trigger.metadata().r#type;
            if !due && !(manual && kind == TriggerType::Cron) {
                return Ok(refused(TriggerFireGate::NotDue, not_due_reason(kind)));
            }
            self.fire_trigger(trigger, &cb, now)
        })();
        let error = match fired {
            Ok(outcome) => return Ok(outcome),
            Err(error) => AppError::from(error),
        };

        cb.record_failure();
        self.persist_circuit_state(&name, &cb)?;
        self.emit(DaemonEvent::DaemonTriggerFailed(TriggerFailedEvent {
            trigger_name: name.clone(),
            error: error.message.as_str().into(),
            circuit_state: cb.get_state(),
            timestamp: now,
        }));
        self.record_fire_history(TriggerFireInsert {
            trigger_name: name.clone(),
            result: TriggerFireResult::Failure,
            duration_ms: None,
            task_id: None,
            timestamp: now,
        });
        super::events_and_state::log_error(
            "Trigger evaluation failed",
            [
                ("trigger", Value::String(name.into())),
                ("error", Value::String(error.message.as_str().into())),
                (
                    "circuitState",
                    Value::String(cb.get_state().as_str().into()),
                ),
            ],
        );
        Ok(refused(
            TriggerFireGate::Failed,
            format!("it failed: {}", error.message),
        ))
    }
}
