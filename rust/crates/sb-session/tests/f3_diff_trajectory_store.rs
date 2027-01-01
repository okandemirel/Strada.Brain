//! F3-DIFF 3: the trajectory phase-signal retriever of `sb-kernel` over the real learning store of
//! `sb-learning`. This is the crate that sees both.

#![allow(clippy::unwrap_used)]

#[allow(dead_code)]
#[path = "../../sb-learning/tests/common/records.rs"]
mod records;

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::ExecutionPhase;
use sb_contracts::learning::types::Trajectory;
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_kernel::agent_core::routing::trajectory_phase_signal_retriever::*;
use sb_learning::learning::storage::learning_storage::{LearningStorage, TrajectoryQuery};
use sb_replay::TempDir;
use sb_sqlite::Db;

const NOW: f64 = 1_800_000_000_000.0;

struct Real(LearningStorage);

impl ReplayStorage for Real {
    fn get_trajectories(&self, limit: f64) -> Result<Vec<Trajectory>, AppError> {
        let options = TrajectoryQuery {
            since: None,
            limit: Some(limit),
        };
        Ok(self.0.get_trajectories(&options)?)
    }

    fn get_latest_trajectory_verdict_scores(
        &self,
        trajectory_ids: &[String],
    ) -> Result<Vec<(String, f64)>, AppError> {
        let scores = self
            .0
            .get_latest_trajectory_verdict_scores(trajectory_ids)?;
        Ok(scores.into_iter().map(|(id, s)| (id, s.score)).collect())
    }
}

fn text(value: &Value, key: &str) -> Option<JsString> {
    value.get(key).and_then(Value::as_str).cloned()
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value.get(key).unwrap().as_array().unwrap()
}

#[test]
fn signals_over_the_real_store_equal_the_originals() {
    // The store arms its flush timer on the runtime.
    sb_rt::run(async { compare() }).expect("a runtime");
}

fn compare() {
    sb_learning::test_hooks::set_now(Some(NOW));
    sb_records::host::test_hooks::set_now(Some(NOW));
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-session/F3-DIFF/cases.json"
    );
    let fixture = json::parse(&sb_replay::read_to_string(path).unwrap()).unwrap();
    let mut compared = 0;
    for case in list(&fixture, "cases") {
        let name = text(case, "name").unwrap().to_string_lossy();
        let input = case.get("in").unwrap();
        let dir = TempDir::new().unwrap();
        let db = Db::spawn().unwrap();
        let storage =
            LearningStorage::with_strada_home(db, dir.join("learning.db"), dir.join("home"));
        storage.initialize().unwrap();
        for t in list(input, "trajectories") {
            storage.create_trajectory(records::trajectory(t)).unwrap();
        }
        storage.flush().unwrap();
        for v in list(input, "verdicts") {
            storage.record_verdict(&records::verdict(v)).unwrap();
        }
        let limit = input.get("limit").and_then(Value::as_number);
        let retriever = TrajectoryPhaseSignalRetriever::new(Rc::new(Real(storage)), limit);
        for (query, expected) in list(input, "queries").iter().zip(list(case, "ok")) {
            let phase = text(query, "phase").unwrap().to_string_lossy();
            let task = text(query, "taskDescription").unwrap();
            let world = text(query, "projectWorldFingerprint").map(|w| w.to_string_lossy());
            let signals = retriever
                .get_signals_for_task(&SignalQuery {
                    task_description: &task.to_string_lossy(),
                    phase: ExecutionPhase::parse(&phase).unwrap(),
                    project_world_fingerprint: world.as_deref(),
                })
                .unwrap();
            let expected = expected.as_array().unwrap();
            assert_eq!(signals.len(), expected.len(), "{name} {phase}");
            for (got, want) in signals.iter().zip(expected) {
                let number = |key: &str| want.get(key).and_then(Value::as_number).unwrap();
                assert_eq!(
                    got.provider,
                    text(want, "provider").unwrap().to_string_lossy()
                );
                assert_eq!(
                    [
                        got.sample_size,
                        got.same_world_matches,
                        got.verdict_sample_size,
                        got.verdict_score,
                        got.latest_timestamp,
                        got.score,
                    ],
                    [
                        number("sampleSize"),
                        number("sameWorldMatches"),
                        number("verdictSampleSize"),
                        number("verdictScore"),
                        number("latestTimestamp"),
                        number("score"),
                    ],
                    "{name} {phase} {}",
                    got.provider
                );
                compared += 1;
            }
        }
    }
    assert!(compared > 20, "{compared}");
}
