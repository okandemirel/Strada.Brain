//! What the loop hears, records and announces, and the state it keeps for triggers.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::daemon::daemon_events::{
    ChecklistDueEvent, ChecklistDueItem, DaemonEvent, FileChangeEvent, WebhookReceivedEvent,
};
use sb_contracts::daemon::daemon_types::{ITrigger, TriggerStateStore, TriggerType};
use sb_js::json::{Object, Value, parse, stringify};
use sb_log::{Level, Meta, get_logger_safe};
use sb_records::daemon::daemon_storage::{DaemonStorage, TriggerFireInsert};
use sb_rt::{detach, start, yield_now};

use super::HeartbeatLoop;

fn log<'a>(level: Level, message: &str, meta: impl IntoIterator<Item = (&'a str, Value)>) {
    let mut fields: Option<Meta> = None;
    for (key, value) in meta {
        fields.get_or_insert_with(Meta::new).insert(key, value);
    }
    let _ = get_logger_safe().log(level, message, fields);
}

pub(super) fn log_error<'a>(message: &str, meta: impl IntoIterator<Item = (&'a str, Value)>) {
    log(Level::Error, message, meta);
}

pub(super) fn log_warn<'a>(message: &str, meta: impl IntoIterator<Item = (&'a str, Value)>) {
    log(Level::Warn, message, meta);
}

pub(super) fn log_info<'a>(message: &str, meta: impl IntoIterator<Item = (&'a str, Value)>) {
    log(Level::Info, message, meta);
}

pub(super) fn log_debug<'a>(message: &str, meta: impl IntoIterator<Item = (&'a str, Value)>) {
    log(Level::Debug, message, meta);
}

/// The durable state of one trigger: one JSON object in `daemon_state`.
struct StateStore {
    storage: Rc<DaemonStorage>,
    trigger: String,
}

impl StateStore {
    fn key(&self) -> String {
        format!("trigger_state:{}", self.trigger)
    }

    /// Anything that cannot be read as an object is an empty one.
    fn read(&self) -> Object {
        let Ok(stored) = self.storage.get_daemon_state(&self.key()) else {
            return Object::new();
        };
        match parse(stored.as_deref().unwrap_or("{}")) {
            Ok(mut parsed) => match &mut parsed {
                Value::Object(state) => std::mem::take(state),
                _ => Object::new(),
            },
            Err(_) => Object::new(),
        }
    }

    fn write(&self, state: Object) {
        let written = stringify(&Value::Object(state))
            .map_err(|e| format!("{:?}: {}", e.kind, e.message))
            .and_then(|json| {
                let stored = self.storage.set_daemon_state(&self.key(), &json);
                stored.map_err(|e| format!("{}: {e}", e.name()))
            });
        if let Err(error) = written {
            log_warn(
                "Failed to persist trigger state",
                [
                    ("trigger", Value::String(self.trigger.as_str().into())),
                    ("error", Value::String(error.into())),
                ],
            );
        }
    }
}

impl TriggerStateStore for StateStore {
    fn get(&self, key: &str) -> Result<Option<String>, AppError> {
        let state = self.read();
        Ok(state
            .get(key)
            .and_then(Value::as_str)
            .map(|s| s.to_string_lossy()))
    }

    fn set(&self, key: &str, value: &str) -> Result<(), AppError> {
        let mut state = self.read();
        state.insert(key, value);
        self.write(state);
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<(), AppError> {
        let mut state = self.read();
        if state.remove(key).is_some() {
            self.write(state);
        }
        Ok(())
    }
}

impl HeartbeatLoop {
    /// Refreshes deployment readiness after a task that is not the daemon's settles.
    pub fn on_task_settled(&self, task_id: &str) -> Result<(), AppError> {
        let deploy = {
            let state = self.0.state.borrow();
            match &state.deploy_trigger {
                Some(deploy) if state.running && !state.deploy_readiness_check_in_flight => {
                    Rc::clone(deploy)
                }
                _ => return Ok(()),
            }
        };
        let task = self.0.parts.task_manager.get_status(task_id.to_owned())?;
        let users_own = task.is_some_and(|t| {
            t.origin != Some(sb_contracts::daemon::daemon_types::TaskOrigin::Daemon)
        });
        if !users_own {
            return Ok(());
        }

        self.0.state.borrow_mut().deploy_readiness_check_in_flight = true;
        let check = start(deploy.trigger_readiness_check());
        let this = self.clone();
        let task_id = task_id.to_owned();
        detach("deployment readiness check", async move {
            let id = Value::String(task_id.into());
            match check.await {
                Ok(result) => {
                    log_debug(
                        "Deployment readiness refreshed after task settlement",
                        [("taskId", id), ("ready", result.ready.into())],
                    );
                    yield_now().await;
                }
                Err(error) => {
                    yield_now().await;
                    log_warn(
                        "Deployment readiness check failed",
                        [
                            ("taskId", id),
                            ("error", Value::String(error.message.into())),
                        ],
                    );
                }
            }
            yield_now().await;
            this.0.state.borrow_mut().deploy_readiness_check_in_flight = false;
            Ok(())
        });
        Ok(())
    }

    /// Best effort: the history is for the dashboard, never a reason to fail a fire.
    pub(super) fn record_fire_history(&self, entry: TriggerFireInsert) {
        if let Err(error) = self.0.parts.storage.insert_trigger_fire_history(&entry) {
            log_warn(
                "Failed to record trigger fire history",
                [
                    ("trigger", Value::String(entry.trigger_name.into())),
                    (
                        "error",
                        Value::String(format!("{}: {error}", error.name()).into()),
                    ),
                ],
            );
        }
    }

    /// The type's own event, for the dashboard.
    pub(super) fn emit_typed_trigger_event(
        &self,
        trigger: &Rc<dyn ITrigger>,
        name: &str,
        now: f64,
    ) {
        match trigger.metadata().r#type {
            TriggerType::FileWatch => {
                let events = trigger.pending_file_events().unwrap_or_default();
                let (paths, event_types) = events.into_iter().unzip();
                self.emit(DaemonEvent::DaemonFileChange(FileChangeEvent {
                    trigger_name: name.to_owned(),
                    paths,
                    event_types,
                    timestamp: now,
                }));
            }
            TriggerType::Checklist => {
                let items = trigger.due_items().unwrap_or_default();
                let items = items
                    .into_iter()
                    .map(|item| ChecklistDueItem {
                        text: item.text,
                        priority: item.priority.as_str().to_owned(),
                        checked: item.checked,
                        schedule: item.schedule,
                        multiline_description: item.multiline_description,
                    })
                    .collect();
                self.emit(DaemonEvent::DaemonChecklistDue(ChecklistDueEvent {
                    trigger_name: name.to_owned(),
                    items,
                    timestamp: now,
                }));
            }
            TriggerType::Webhook => {
                self.emit(DaemonEvent::DaemonWebhookReceived(WebhookReceivedEvent {
                    trigger_name: name.to_owned(),
                    action: trigger.metadata().description,
                    source: None,
                    timestamp: now,
                }));
            }
            TriggerType::Cron | TriggerType::Deploy => {}
        }
    }

    /// Gives a trigger its durable state before its first evaluation.
    pub(super) fn attach_trigger_state(&self, trigger: &Rc<dyn ITrigger>) {
        let address = Rc::as_ptr(trigger).cast::<()>() as usize;
        if !self
            .0
            .state
            .borrow_mut()
            .triggers_with_state
            .insert(address)
        {
            return;
        }
        let name = trigger.metadata().name;
        let store = Rc::new(StateStore {
            storage: Rc::clone(&self.0.parts.storage),
            trigger: name.clone(),
        });
        if let Err(error) = trigger.attach_state_store(store) {
            log_warn(
                "Trigger could not load its persisted state",
                [
                    ("trigger", Value::String(name.into())),
                    (
                        "error",
                        Value::String(format!("{}: {}", error.name, error.message).into()),
                    ),
                ],
            );
        }
    }

    /// Feeds each trigger task's outcome to its breaker. Subscribed once and kept across
    /// stop and start.
    pub(super) fn subscribe_task_outcomes(&self) {
        if self.0.state.borrow().task_outcome_listeners.is_some() {
            return;
        }
        let outcome = |succeeded: bool| {
            let this = self.clone();
            Rc::new(move |task_id: &str| {
                this.record_task_outcome(task_id, succeeded)
                    .map_err(AppError::from)
            }) as sb_contracts::traits::TaskListener
        };
        let this = self.clone();
        // A cancel says nothing about whether the trigger's work is viable.
        let cancelled: sb_contracts::traits::TaskListener = Rc::new(move |task_id: &str| {
            this.0.state.borrow_mut().trigger_by_task.remove(task_id);
            Ok(())
        });
        let listeners = vec![
            ("task:completed", outcome(true)),
            ("task:failed", outcome(false)),
            ("task:cancelled", cancelled),
        ];
        self.0.state.borrow_mut().task_outcome_listeners = Some(listeners.clone());
        for (event, listener) in listeners {
            self.0.parts.task_manager.on(event, listener);
        }
    }
}
