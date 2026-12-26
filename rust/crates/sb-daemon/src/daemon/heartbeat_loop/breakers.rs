//! The circuit breaker of each trigger.

use std::rc::Rc;

use sb_js::json::Value;

use super::HeartbeatLoop;
use crate::daemon::error::DaemonError;
use crate::daemon::resilience::circuit_breaker::CircuitBreaker;

impl HeartbeatLoop {
    pub fn get_circuit_breaker(&self, trigger_name: &str) -> Option<Rc<CircuitBreaker>> {
        let state = self.0.state.borrow();
        let found = state
            .circuit_breakers
            .iter()
            .find(|(name, _)| name == trigger_name);
        found.map(|(_, breaker)| Rc::clone(breaker))
    }

    pub(super) fn set_circuit_breaker(&self, name: String, breaker: Rc<CircuitBreaker>) {
        let mut state = self.0.state.borrow_mut();
        match state.circuit_breakers.iter_mut().find(|(n, _)| *n == name) {
            Some(entry) => entry.1 = breaker,
            None => state.circuit_breakers.push((name, breaker)),
        }
    }

    pub(super) fn persist_circuit_state(
        &self,
        name: &str,
        cb: &CircuitBreaker,
    ) -> Result<(), DaemonError> {
        let snapshot = cb.serialize();
        self.0.parts.storage.upsert_circuit_state(
            name,
            snapshot.state,
            snapshot.consecutive_failures,
            Some(snapshot.last_failure_time),
            snapshot.cooldown_ms,
        )?;
        Ok(())
    }

    pub(super) fn record_task_outcome(
        &self,
        task_id: &str,
        succeeded: bool,
    ) -> Result<(), DaemonError> {
        let Some(name) = self.0.state.borrow_mut().trigger_by_task.remove(task_id) else {
            return Ok(());
        };
        let cb = self.get_or_create_circuit_breaker(&name);
        if succeeded {
            cb.record_success();
        } else {
            cb.record_failure();
            super::events_and_state::log_warn(
                "Trigger task failed",
                [
                    ("trigger", Value::String(name.as_str().into())),
                    ("taskId", Value::String(task_id.into())),
                    (
                        "circuitState",
                        Value::String(cb.get_state().as_str().into()),
                    ),
                ],
            );
        }
        self.persist_circuit_state(&name, &cb)
    }

    pub(super) fn get_or_create_circuit_breaker(&self, name: &str) -> Rc<CircuitBreaker> {
        if let Some(breaker) = self.get_circuit_breaker(name) {
            return breaker;
        }
        let backoff = &self.0.parts.config.backoff;
        let breaker = Rc::new(CircuitBreaker::new(
            backoff.failure_threshold,
            backoff.base_cooldown_ms,
            backoff.max_cooldown_ms,
        ));
        self.set_circuit_breaker(name.to_owned(), Rc::clone(&breaker));
        breaker
    }
}
