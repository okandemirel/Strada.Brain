//! `agent-core/observers/trigger-observer.ts`: the triggers the heartbeat fired since the last
//! collect.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::daemon::daemon_events::{DaemonEvent, TriggerFiredEvent};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_rt::{Bus, BusListener, Handled};

use crate::agent_core::observation_types::{
    AgentObservation, ObservationOptions, ObservationSource, Observer, create_observation,
};
use crate::daemon::trigger_registry::TriggerRegistry;

/// Fires kept between collects; only the newest.
const MAX_BUFFERED_FIRES: usize = 50;

const FIRED: &str = "daemon:trigger_fired";

/// The `metadata` members the observer reads.
pub struct FiredMetadata {
    pub r#type: Option<JsString>,
    pub description: Option<JsString>,
}

/// `TriggerRegistryRef`: `getByName(name)?.metadata`.
pub trait TriggerRegistryRef {
    fn metadata_of(&self, name: &str) -> Option<FiredMetadata>;
}

impl TriggerRegistryRef for TriggerRegistry {
    fn metadata_of(&self, name: &str) -> Option<FiredMetadata> {
        let metadata = self.get_by_name(name)?.metadata();
        Some(FiredMetadata {
            r#type: Some(metadata.r#type.as_str().into()),
            description: Some(metadata.description),
        })
    }
}

type Fired = Rc<RefCell<VecDeque<TriggerFiredEvent>>>;

pub struct TriggerObserver {
    registry: Rc<dyn TriggerRegistryRef>,
    events: Bus<DaemonEvent>,
    listener: BusListener<DaemonEvent>,
    fired: Fired,
}

impl TriggerObserver {
    /// Subscribed at once, so that registering the observer is enough to hear the fires.
    pub fn new(registry: Rc<dyn TriggerRegistryRef>, events: Bus<DaemonEvent>) -> Self {
        let fired = Fired::default();
        let heard = fired.clone();
        let listener: BusListener<DaemonEvent> = Rc::new(move |event| {
            if let DaemonEvent::DaemonTriggerFired(fire) = event {
                let mut fired = heard.borrow_mut();
                if fired.len() >= MAX_BUFFERED_FIRES {
                    fired.pop_front();
                }
                fired.push_back(fire.clone());
            }
            Handled::Done(Ok(()))
        });
        events.on(FIRED, &listener);
        Self {
            registry,
            events,
            listener,
            fired,
        }
    }
}

impl Observer for TriggerObserver {
    fn name(&self) -> &str {
        "trigger-observer"
    }

    fn stop(&self) {
        self.events.off(FIRED, &self.listener);
    }

    fn collect(&self) -> Result<Vec<AgentObservation>, AppError> {
        let fired: Vec<TriggerFiredEvent> = self.fired.borrow_mut().drain(..).collect();
        Ok(fired
            .into_iter()
            .map(|fire| {
                let metadata = self.registry.metadata_of(&fire.trigger_name);
                let task_id = fire.task_id.as_deref().filter(|id| !id.is_empty());
                let submitted = task_id
                    .map(|id| format!(" (task {id} submitted)"))
                    .unwrap_or_default();
                let mut summary = JsString::from(format!(
                    "Trigger \"{}\" fired{submitted}: ",
                    fire.trigger_name
                ));
                let (kind, description) = metadata
                    .map(|m| (m.r#type, m.description))
                    .unwrap_or_default();
                summary.push(
                    &description
                        .or_else(|| kind.clone())
                        .unwrap_or_else(|| "trigger".into()),
                );

                let mut context = Object::new();
                context.insert("triggerName", Value::from(fire.trigger_name.as_str()));
                context.insert("triggerType", kind.map_or(Value::Undefined, Value::String));
                context.insert(
                    "taskId",
                    fire.task_id
                        .as_deref()
                        .map_or(Value::Undefined, Value::from),
                );
                create_observation(
                    ObservationSource::Trigger,
                    summary,
                    ObservationOptions {
                        priority: Some(60.0),
                        context: Some(context),
                        // The heartbeat already turned the fire into its own task or approval.
                        actionable: Some(false),
                    },
                )
            })
            .collect())
    }
}
