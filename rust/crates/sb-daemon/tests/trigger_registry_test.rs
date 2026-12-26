//! `daemon/trigger-registry.test.ts`, case by case.

#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::daemon::daemon_types::{ITrigger, TriggerMetadata, TriggerState, TriggerType};
use sb_daemon::daemon::trigger_registry::TriggerRegistry;

/// A minimal trigger.
struct Mock(&'static str, TriggerState);

impl ITrigger for Mock {
    fn metadata(&self) -> TriggerMetadata {
        TriggerMetadata {
            name: self.0.to_owned(),
            description: format!("Test trigger: {}", self.0).as_str().into(),
            r#type: TriggerType::Cron,
            cooldown_seconds: None,
        }
    }
    fn should_fire(&self, _now: f64) -> Result<bool, AppError> {
        Ok(false)
    }
    fn on_fired(&self, _now: f64) -> Result<(), AppError> {
        Ok(())
    }
    fn get_next_run(&self) -> Result<Option<f64>, AppError> {
        Ok(None)
    }
    fn get_state(&self) -> TriggerState {
        self.1
    }
}

fn trigger(name: &'static str, state: TriggerState) -> Rc<dyn ITrigger> {
    Rc::new(Mock(name, state))
}

fn active(name: &'static str) -> Rc<dyn ITrigger> {
    trigger(name, TriggerState::Active)
}

#[test]
fn register_adds_a_trigger_get_all_returns_it() {
    let registry = TriggerRegistry::new();
    registry.register(active("daily-check")).unwrap();
    let all = registry.get_all();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].metadata().name, "daily-check");
}

#[test]
fn register_with_duplicate_name_throws() {
    let registry = TriggerRegistry::new();
    registry.register(active("daily-check")).unwrap();
    let error = registry.register(active("daily-check")).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Trigger 'daily-check' is already registered"
    );
}

#[test]
fn get_active_returns_only_non_disabled_triggers() {
    let registry = TriggerRegistry::new();
    for (name, state) in [
        ("active-1", TriggerState::Active),
        ("disabled-1", TriggerState::Disabled),
        ("paused-1", TriggerState::Paused),
        ("backed-off-1", TriggerState::BackedOff),
    ] {
        registry.register(trigger(name, state)).unwrap();
    }
    let names: Vec<String> = registry
        .get_active()
        .iter()
        .map(|t| t.metadata().name)
        .collect();
    assert_eq!(names, ["active-1", "paused-1", "backed-off-1"]);
}

#[test]
fn get_by_name_returns_specific_trigger_or_undefined() {
    let registry = TriggerRegistry::new();
    let registered = active("lookup-test");
    registry.register(Rc::clone(&registered)).unwrap();
    assert!(Rc::ptr_eq(
        &registry.get_by_name("lookup-test").unwrap(),
        &registered
    ));
    assert!(registry.get_by_name("non-existent").is_none());
}

/// The original's last step unregisters one, which only its tests do.
#[test]
fn count_returns_current_trigger_count() {
    let registry = TriggerRegistry::new();
    assert_eq!(registry.count(), 0);
    registry.register(active("a")).unwrap();
    assert_eq!(registry.count(), 1);
    registry.register(active("b")).unwrap();
    assert_eq!(registry.count(), 2);
}
