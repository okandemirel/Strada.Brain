//! A fire: asked for by the operator, or due, and its task.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::daemon::daemon_events::{
    DaemonEvent, DeduplicationReason, TriggerDeduplicatedEvent, TriggerFiredEvent,
};
use sb_contracts::daemon::daemon_types::{ITrigger, TaskOrigin, TriggerState, TriggerType};
use sb_contracts::daemon::reporting::notification_types::TriggerFireResult;
use sb_contracts::tasks::types::{DAEMON_RUN_CHANNEL, TaskStatus};
use sb_contracts::traits::TaskControlSubmitOptions;
use sb_js::json::Value;
use sb_js::number::{number_to_string, round};
use sb_records::daemon::daemon_storage::TriggerFireInsert;
use sb_rt::date_now;

use super::gates::refused;
use super::{HeartbeatLoop, TriggerFireGate, TriggerFireOutcome};
use crate::daemon::error::DaemonError;
use crate::daemon::resilience::circuit_breaker::CircuitBreaker;

fn fire_record(name: &str, result: TriggerFireResult, now: f64) -> TriggerFireInsert {
    TriggerFireInsert {
        trigger_name: name.to_owned(),
        result,
        duration_ms: None,
        task_id: None,
        timestamp: now,
    }
}

/// `String(error)`.
fn string_of(error: &AppError) -> String {
    match (error.name.is_empty(), error.message.is_empty()) {
        (false, false) => format!("{}: {}", error.name, error.message),
        (false, true) => error.name.clone(),
        _ => error.message.clone(),
    }
}

impl HeartbeatLoop {
    /// Fires one trigger now (`strada daemon trigger <name>`), through the same gates as a
    /// tick. `now` is the time of the call when none is given.
    pub fn fire_now(
        &self,
        name: &str,
        now: Option<f64>,
    ) -> Result<TriggerFireOutcome, DaemonError> {
        let now = now.unwrap_or_else(date_now);
        let parts = &self.0.parts;
        let Some(trigger) = parts.registry.get_by_name(name) else {
            return Ok(TriggerFireOutcome::NotFound);
        };
        // A paused daemon fires nothing, and before its first start it has not loaded the
        // circuit states.
        if !self.is_running() {
            return Ok(refused(
                TriggerFireGate::Stopped,
                "the daemon heartbeat is stopped (resume it with /daemon start)",
            ));
        }
        if trigger.get_state() == TriggerState::Disabled {
            return Ok(refused(
                TriggerFireGate::Disabled,
                "the trigger is disabled",
            ));
        }

        parts.approval_queue.expire_stale()?;
        let outcome = match self.unified_budget_refusal(now)? {
            Some(reason) => refused(TriggerFireGate::BudgetExceeded, reason),
            None => {
                let usage = parts.budget_tracker.get_usage()?;
                self.evaluate_trigger(&trigger, now, &usage, true)?
            }
        };
        // The fire history has no column for who fired; the log says it.
        let text = |t: &str| Value::String(t.into());
        let mut meta = vec![("trigger", text(name))];
        match &outcome {
            TriggerFireOutcome::Submitted { task_id } => {
                meta.push(("status", text("submitted")));
                meta.push(("taskId", text(task_id)));
            }
            TriggerFireOutcome::Approval => meta.push(("status", text("approval"))),
            TriggerFireOutcome::Refused { gate, reason } => {
                meta.push(("status", text("refused")));
                meta.push(("gate", text(gate.as_str())));
                meta.push(("reason", text(reason)));
            }
            TriggerFireOutcome::NotFound => meta.push(("status", text("not_found"))),
        }
        super::events_and_state::log_info("Manual trigger fire", meta);
        Ok(outcome)
    }

    /// A due trigger past its gates: dedup, the fire, then its task or its approval.
    pub(super) fn fire_trigger(
        &self,
        trigger: &Rc<dyn ITrigger>,
        cb: &CircuitBreaker,
        now: f64,
    ) -> Result<TriggerFireOutcome, DaemonError> {
        let metadata = trigger.metadata();
        let name = metadata.name;
        let cooldown_ms = metadata
            .cooldown_seconds
            .filter(|s| *s != 0.0 && !s.is_nan())
            .map_or(0.0, |s| s * 1000.0);
        // Judged on what this fire would publish: the description still holds the last one.
        let content = match trigger.preview_fire_description(now) {
            Some(content) => content?,
            None => trigger.metadata().description,
        };
        let deduplicator = self.0.parts.deduplicator.as_ref();
        if let Some(dedup) =
            deduplicator.filter(|d| d.should_suppress(&name, &content, now, cooldown_ms))
        {
            let reason = dedup.get_suppression_reason();
            self.emit(DaemonEvent::DaemonTriggerDeduplicated(
                TriggerDeduplicatedEvent {
                    trigger_name: name.clone(),
                    reason: reason.unwrap_or(DeduplicationReason::Cooldown),
                    timestamp: now,
                },
            ));
            self.record_fire_history(fire_record(&name, TriggerFireResult::Deduplicated, now));
            super::events_and_state::log_debug(
                "Trigger deduplicated",
                [
                    ("trigger", Value::String(name.into())),
                    (
                        "reason",
                        reason.map_or(Value::Null, |r| Value::String(r.as_str().into())),
                    ),
                ],
            );
            return Ok(refused(
                TriggerFireGate::Deduplicated,
                if reason == Some(DeduplicationReason::ContentDuplicate) {
                    "the same work was fired moments ago (duplicate content)".to_owned()
                } else {
                    format!(
                        "it fired within its cooldown ({}s)",
                        number_to_string(round(cooldown_ms / 1000.0))
                    )
                },
            ));
        }

        // Before `on_fired`, which drains the buffers.
        self.emit_typed_trigger_event(trigger, &name, now);

        trigger.on_fired(now)?;

        // A deploy trigger's whole effect is the approval `on_fired` enqueued; its
        // description is a label, not an instruction.
        if trigger.metadata().r#type == TriggerType::Deploy {
            if let Some(dedup) = deduplicator {
                dedup.record_fired(&name, &trigger.metadata().description, now, cooldown_ms);
            }
            cb.record_success();
            self.persist_circuit_state(&name, cb)?;
            self.record_fire_history(fire_record(&name, TriggerFireResult::Success, now));
            self.record_activity()?;
            self.emit(DaemonEvent::DaemonTriggerFired(TriggerFiredEvent {
                trigger_name: name.clone(),
                task_id: None,
                timestamp: now,
            }));
            super::events_and_state::log_info(
                "Trigger fired (approval-only; no task submitted)",
                [("trigger", Value::String(name.into()))],
            );
            return Ok(TriggerFireOutcome::Approval);
        }

        self.submit_trigger_task(trigger, cooldown_ms, now)
    }

    fn record_activity(&self) -> Result<(), DaemonError> {
        if let Some(identity) = &self.0.parts.identity_manager {
            identity.record_activity()?;
        }
        Ok(())
    }

    /// Submits the task of a fired trigger, or gives the fire back.
    fn submit_trigger_task(
        &self,
        trigger: &Rc<dyn ITrigger>,
        cooldown_ms: f64,
        now: f64,
    ) -> Result<TriggerFireOutcome, DaemonError> {
        let parts = &self.0.parts;
        let metadata = trigger.metadata();
        let name = metadata.name;
        // In flight before the submission, so that a tick in between does not fire again.
        self.0
            .state
            .borrow_mut()
            .active_trigger_tasks
            .insert(name.clone(), "pending".to_owned());

        let options = TaskControlSubmitOptions {
            origin: Some(TaskOrigin::Daemon),
            trigger_name: Some(name.clone()),
            workspace_policy: None,
            supervisor_mode: None,
            goal_tree: None,
            force_shared_planning: None,
            user_content: None,
            attachments: None,
            orchestrator: None,
            conversation_id: None,
            user_id: None,
            parent_id: None,
            goal_root_id: None,
            agent_id: None,
            campaign_id: None,
        };
        let submitted = parts.task_manager.submit(
            "daemon".to_owned(),
            DAEMON_RUN_CHANNEL.to_owned(),
            metadata.description.to_string_lossy(),
            Some(options),
        );
        let task = match submitted {
            Ok(task) => task,
            Err(error) => {
                // A fire that never became work gives back what it consumed.
                self.0.state.borrow_mut().active_trigger_tasks.remove(&name);
                if let Err(restore) = trigger.on_submit_failed(now) {
                    super::events_and_state::log_warn(
                        "A trigger could not take its fire back",
                        [
                            ("trigger", Value::String(name.as_str().into())),
                            ("error", Value::String(string_of(&restore).into())),
                        ],
                    );
                }
                super::events_and_state::log_error(
                    "Trigger fired but its task could not be submitted",
                    [
                        ("trigger", Value::String(name.into())),
                        ("error", Value::String(error.message.as_str().into())),
                    ],
                );
                return Ok(refused(
                    TriggerFireGate::SubmitFailed,
                    format!("its task could not be submitted: {}", error.message),
                ));
            }
        };
        let task_id = task.id.to_string();

        // With its own cooldown, so that another trigger's cleanup does not evict it early.
        if let Some(dedup) = &parts.deduplicator {
            dedup.record_fired(&name, &trigger.metadata().description, now, cooldown_ms);
        }

        {
            let mut state = self.0.state.borrow_mut();
            state
                .active_trigger_tasks
                .insert(name.clone(), task_id.clone());
            // The circuit learns the result when the task settles, not now.
            state.trigger_by_task.retain(|_, known| *known != name);
            state.trigger_by_task.insert(task_id.clone(), name.clone());
        }
        // A submission that could not enqueue returns a task that has failed already.
        let status = parts.task_manager.get_status(task_id.clone())?;
        if status.is_some_and(|t| t.status == TaskStatus::Failed) {
            self.record_task_outcome(&task_id, false)?;
        }

        self.record_activity()?;

        self.emit(DaemonEvent::DaemonTriggerFired(TriggerFiredEvent {
            trigger_name: name.clone(),
            task_id: Some(task_id.clone()),
            timestamp: now,
        }));
        self.record_fire_history(TriggerFireInsert {
            task_id: Some(task_id.clone()),
            ..fire_record(&name, TriggerFireResult::Success, now)
        });
        super::events_and_state::log_info(
            "Trigger fired",
            [
                ("trigger", Value::String(name.into())),
                ("taskId", Value::String(task_id.as_str().into())),
            ],
        );
        Ok(TriggerFireOutcome::Submitted { task_id })
    }
}
