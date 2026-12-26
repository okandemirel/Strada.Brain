//! A case's calls on one fresh database and virtual time, as `runCase` in the recorder makes
//! them, and the comparison of what they leave.

mod extra;
mod inputs;
mod normal;
mod world;

use std::path::Path;

use sb_js::json::Value;
use sb_replay::{Case, Outcome};

use world::World;

/// What the recorder's clock reads when a case begins.
const RECORDED_T0: f64 = 2_000_000_000_000.0;
const WEEK_MS: f64 = 7.0 * 24.0 * 60.0 * 60.0 * 1000.0;

fn run_case(steps: Vec<Value>) -> (f64, Vec<Value>) {
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        // The same time of the same day of a week, so that weeks end where they did.
        let into_week = (sb_rt::date_now() - RECORDED_T0).rem_euclid(WEEK_MS);
        sb_rt::sleep(WEEK_MS - into_week).await;
        let t0 = sb_rt::date_now();
        sb_learning::test_hooks::set_now(None);
        sb_records::host::test_hooks::set_now(None);
        let world = World::new(t0);
        let mut results = Vec::new();
        for step in &steps {
            results.push(world.step(step).await);
        }
        world.close();
        (t0, results)
    })
    .unwrap()
}

pub fn check(path: &Path) {
    let cases: Vec<Case> = sb_replay::load(path).unwrap();
    assert!(!cases.is_empty());
    let mut failures = Vec::new();
    for case in &cases {
        let steps = case.input.as_array().unwrap().to_vec();
        let Outcome::Ok(expected) = &case.expect else {
            panic!("{}: the recorder failed", case.name);
        };
        let expected = expected.as_array().unwrap().to_vec();
        let (t0, actual) = run_case(steps.clone());
        let expected = normal::normal(RECORDED_T0, &expected);
        let actual = normal::normal(t0, &actual);
        for (i, (want, got)) in expected.iter().zip(&actual).enumerate() {
            if let Some(diff) = normal::difference(want, got, "") {
                failures.push(format!(
                    "{}: step {i} {}: {diff}",
                    case.name,
                    normal::short(&steps[i])
                ));
                break;
            }
        }
        assert_eq!(expected.len(), actual.len(), "{}", case.name);
    }
    assert!(
        failures.is_empty(),
        "{} of {} cases differ:\n{}",
        failures.len(),
        cases.len(),
        failures
            .iter()
            .take(12)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
