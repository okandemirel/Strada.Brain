//! `observation-engine.test.ts`.

#![allow(clippy::unwrap_used)]

mod agent_core_support;

use std::cell::Cell;
use std::rc::Rc;

use agent_core_support::rig::{advance_ms, obs, repeating, run};
use sb_contracts::AppError;
use sb_daemon::agent_core::observation_engine::ObservationEngine;
use sb_daemon::agent_core::observation_types::{
    AgentObservation, ObservationOptions, ObservationSource as S, Observer, create_observation,
};
use sb_js::json::{Object, Value};

#[derive(Default)]
struct Counting {
    started: Cell<usize>,
    stopped: Cell<usize>,
}

impl Observer for Counting {
    fn name(&self) -> &str {
        "counting"
    }
    fn collect(&self) -> Result<Vec<AgentObservation>, AppError> {
        Ok(Vec::new())
    }
    fn start(&self) {
        self.started.set(self.started.get() + 1);
    }
    fn stop(&self) {
        self.stopped.set(self.stopped.get() + 1);
    }
}

struct Failing;

impl Observer for Failing {
    fn name(&self) -> &str {
        "failing"
    }
    fn collect(&self) -> Result<Vec<AgentObservation>, AppError> {
        Err(AppError::new("Observer crashed"))
    }
}

fn summaries(all: &[AgentObservation]) -> Vec<String> {
    all.iter().map(|o| o.summary.to_string_lossy()).collect()
}

#[test]
fn collects_from_registered_observers() {
    run(async {
        let engine = ObservationEngine::new();
        engine.register(repeating(vec![obs(
            S::FileWatch,
            "File changed: src/foo.ts",
            60.0,
        )]));
        engine.register(repeating(vec![obs(S::Git, "3 uncommitted changes", 40.0)]));
        let result = engine.collect();
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].source, S::FileWatch);
        assert_eq!(result[1].source, S::Git);
    });
}

#[test]
fn sorts_by_priority_descending() {
    run(async {
        let engine = ObservationEngine::new();
        engine.register(repeating(vec![
            obs(S::User, "User idle", 10.0),
            obs(S::Build, "Build failed", 90.0),
            obs(S::Trigger, "Cron fired", 50.0),
        ]));
        let priorities: Vec<f64> = engine.collect().iter().map(|o| o.priority).collect();
        assert_eq!(priorities, [90.0, 50.0, 10.0]);
    });
}

#[test]
fn deduplicates_same_source_summary_within_window() {
    run(async {
        let engine = ObservationEngine::new();
        engine.register(repeating(vec![obs(
            S::FileWatch,
            "File changed: src/foo.ts",
            50.0,
        )]));
        assert_eq!(engine.collect().len(), 1);
        assert_eq!(engine.collect().len(), 0);
    });
}

#[test]
fn allows_same_observation_after_dedup_window_expires() {
    run(async {
        let engine = ObservationEngine::new();
        engine.register(repeating(vec![obs(
            S::FileWatch,
            "File changed: src/foo.ts",
            50.0,
        )]));
        engine.collect();
        advance_ms(61_000);
        assert_eq!(engine.collect().len(), 1);
    });
}

#[test]
fn handles_observer_failures_gracefully() {
    run(async {
        let engine = ObservationEngine::new();
        engine.register(Rc::new(Failing));
        engine.register(repeating(vec![obs(S::Git, "Clean repo", 50.0)]));
        let result = engine.collect();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].source, S::Git);
    });
}

#[test]
fn maintains_observation_history() {
    run(async {
        // The original empties its private observer list between the collects; a latched
        // source says the same through the public surface.
        let engine = ObservationEngine::new();
        engine.register(agent_core_support::rig::once(vec![obs(
            S::FileWatch,
            "Change 1",
            50.0,
        )]));
        engine.collect();
        engine.register(agent_core_support::rig::once(vec![obs(
            S::Git,
            "Change 2",
            50.0,
        )]));
        engine.collect();
        assert_eq!(engine.get_history(0).len(), 2);
    });
}

#[test]
fn starts_and_stops_all_observers() {
    let engine = ObservationEngine::new();
    let (a, b) = (Rc::new(Counting::default()), Rc::new(Counting::default()));
    engine.register(a.clone());
    engine.register(b.clone());
    engine.start();
    assert_eq!((a.started.get(), b.started.get()), (1, 1));
    engine.stop();
    assert_eq!((a.stopped.get(), b.stopped.get()), (1, 1));
}

#[test]
fn returns_empty_array_when_no_observers_registered() {
    run(async {
        assert!(ObservationEngine::new().collect().is_empty());
    });
}

#[test]
fn get_observer_count_returns_correct_count() {
    let engine = ObservationEngine::new();
    assert_eq!(engine.get_observer_count(), 0);
    engine.register(Rc::new(Counting::default()));
    assert_eq!(engine.get_observer_count(), 1);
}

#[test]
fn inject_adds_synthetic_observation_to_next_collect() {
    run(async {
        let engine = ObservationEngine::new();
        engine.inject(obs(S::TaskOutcome, "Task succeeded", 40.0));
        let result = engine.collect();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].source, S::TaskOutcome);
        assert_eq!(summaries(&result), ["Task succeeded"]);
        assert_eq!(engine.collect().len(), 0);
    });
}

#[test]
fn inject_observations_merge_with_observer_observations_and_sort_by_priority() {
    run(async {
        let engine = ObservationEngine::new();
        engine.register(repeating(vec![obs(S::Build, "Build failed", 90.0)]));
        engine.inject(obs(S::TaskOutcome, "Task done", 40.0));
        let result = engine.collect();
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].source, S::Build);
        assert_eq!(result[1].source, S::TaskOutcome);
    });
}

// `getDeferredCount` is left out (W9-05); what the engine hands back shows the same.
#[test]
fn defer_suppresses_observation_and_re_injects_after_timeout() {
    run(async {
        let engine = ObservationEngine::new();
        engine.register(repeating(Vec::new()));
        engine.defer(obs(S::Build, "Deferred build warning", 50.0), 5.0);
        assert_eq!(engine.collect().len(), 0);
        advance_ms(3 * 60_000);
        assert_eq!(engine.collect().len(), 0);
        advance_ms(3 * 60_000);
        assert_eq!(summaries(&engine.collect()), ["Deferred build warning"]);
        // Nothing is held any more.
        advance_ms(120 * 60_000);
        assert_eq!(engine.collect().len(), 0);
    });
}

#[test]
fn get_deferred_count_returns_accurate_count() {
    run(async {
        let engine = ObservationEngine::new();
        engine.defer(obs(S::Build, "Warning 1", 40.0), 10.0);
        engine.defer(obs(S::Test, "Warning 2", 30.0), 20.0);
        assert!(engine.collect().is_empty());
        advance_ms(11 * 60_000);
        engine.register(repeating(Vec::new()));
        assert_eq!(summaries(&engine.collect()), ["Warning 1"]);
        advance_ms(10 * 60_000);
        assert_eq!(summaries(&engine.collect()), ["Warning 2"]);
    });
}

#[test]
fn creates_observation_with_defaults() {
    run(async {
        advance_ms(1);
        let o = create_observation(S::Git, "test summary", ObservationOptions::default());
        assert_eq!(o.source, S::Git);
        assert_eq!(o.summary.to_string_lossy(), "test summary");
        assert_eq!(o.priority, 50.0);
        assert!(o.actionable);
        assert!(!o.id.is_empty());
        assert!(o.timestamp > 0.0);
    });
}

#[test]
fn creates_observation_with_custom_values() {
    let mut context = Object::new();
    context.insert("errorCount", Value::from(3.0));
    let o = create_observation(
        S::Build,
        "Build failed",
        ObservationOptions {
            priority: Some(90.0),
            context: Some(context.clone()),
            actionable: Some(true),
        },
    );
    assert_eq!(o.priority, 90.0);
    assert_eq!(o.context, context);
}
