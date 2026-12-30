//! `agent-core/observers/user-activity-observer.ts`: the user's idle and active state.

use std::cell::Cell;

use sb_contracts::AppError;
use sb_js::json::{Object, Value};
use sb_js::number::{number_to_string, round};
use sb_rt::date_now;

use crate::agent_core::observation_types::{
    AgentObservation, ObservationOptions, ObservationSource, Observer, create_observation,
};

pub struct UserActivityObserver {
    last_activity_ms: Cell<f64>,
    was_idle: Cell<bool>,
    idle_threshold_ms: f64,
}

fn observe(summary: String, priority: f64, context: Object) -> AgentObservation {
    create_observation(
        ObservationSource::User,
        summary,
        ObservationOptions {
            priority: Some(priority),
            context: Some(context),
            actionable: Some(false),
        },
    )
}

impl UserActivityObserver {
    pub fn new(idle_threshold_ms: Option<f64>) -> Self {
        Self {
            last_activity_ms: Cell::new(date_now()),
            was_idle: Cell::new(false),
            idle_threshold_ms: idle_threshold_ms.unwrap_or(5.0 * 60_000.0),
        }
    }
}

impl Observer for UserActivityObserver {
    fn name(&self) -> &str {
        "user-activity-observer"
    }

    fn record_activity(&self) {
        self.last_activity_ms.set(date_now());
    }

    fn collect(&self) -> Result<Vec<AgentObservation>, AppError> {
        let idle_ms = date_now() - self.last_activity_ms.get();
        let is_idle = idle_ms >= self.idle_threshold_ms;

        // Only report state changes.
        if is_idle && !self.was_idle.get() {
            self.was_idle.set(true);
            let minutes = number_to_string(round(idle_ms / 60_000.0));
            let mut context = Object::new();
            context.insert("idleMs", Value::from(idle_ms));
            context.insert("lastActivityMs", Value::from(self.last_activity_ms.get()));
            return Ok(vec![observe(
                format!("User idle for {minutes} minutes"),
                20.0,
                context,
            )]);
        }

        if !is_idle && self.was_idle.get() {
            self.was_idle.set(false);
            let mut context = Object::new();
            context.insert("idleMs", Value::from(0.0));
            return Ok(vec![observe(
                "User returned (active)".to_owned(),
                15.0,
                context,
            )]);
        }

        Ok(Vec::new())
    }
}
