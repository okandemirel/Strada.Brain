//! `src/learning/ledger-exposure.test.ts`.

#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

#[path = "common/records.rs"]
mod records;

#[path = "lrn3_ledger_support/mod.rs"]
mod support;

use sb_contracts::learning::types::Instinct;
use sb_learning::learning::ledger::*;
use sb_learning::learning::storage::learning_storage::*;
use support::*;

const T0: f64 = 1_700_000_000_000.0;

fn add(storage: &LearningStorage, over: &str) -> Instinct {
    let made = instinct(T0, over);
    storage.create_instinct(&made, None).unwrap();
    made
}

fn credit(storage: &LearningStorage, id: &str, settled_at: f64, exposed_at: Option<f64>) {
    let mut row = credit_row(id, settled_at, false);
    row.confidence_after = 0.7;
    row.exposed_at = exposed_at;
    storage.record_instinct_credit(&row).unwrap();
}

fn retire(storage: &LearningStorage, id: &str, at: f64) {
    retire_guidance(storage, id, "wrong", "okan", None, Some(at)).unwrap();
}

mod exposure_time_and_settlement_time_are_different_facts {
    use super::*;

    #[test]
    fn proof_a_run_exposed_before_the_retirement_whose_credit_settles_after_is_not_a_leak() {
        with_storage(|storage| {
            let i = add(&storage, "{}");
            credit(&storage, &i.id, T0 + HOUR, None);
            retire(&storage, &i.id, T0 + 2.0 * HOUR);
            credit(&storage, &i.id, T0 + 3.0 * HOUR, Some(T0 + HOUR));

            let entry = ledger(&storage, &i.id, Some(T0 + 4.0 * HOUR));
            assert_eq!(entry.effect.runs_after_retirement, 0.0);
            assert_eq!(
                entry.effect.runs_settled_after_retirement_exposed_before,
                1.0
            );
            let rendered = render(&entry);
            assert!(!rendered.contains("something is still applying it"));
            assert!(rendered.contains("settled after the retirement"));
        });
    }

    #[test]
    fn guard_a_run_genuinely_exposed_after_the_retirement_is_still_counted_as_a_leak() {
        with_storage(|storage| {
            let i = add(&storage, "{}");
            retire(&storage, &i.id, T0 + HOUR);
            credit(&storage, &i.id, T0 + 3.0 * HOUR, Some(T0 + 2.0 * HOUR));

            let entry = ledger(&storage, &i.id, Some(T0 + 4.0 * HOUR));
            assert_eq!(entry.effect.runs_after_retirement, 1.0);
            assert!(render(&entry).contains("something is still applying it"));
        });
    }

    #[test]
    fn a_credit_with_no_recorded_exposure_time_is_reported_as_unknown() {
        with_storage(|storage| {
            let i = add(&storage, "{}");
            retire(&storage, &i.id, T0 + HOUR);
            credit(&storage, &i.id, T0 + 2.0 * HOUR, None);

            let entry = ledger(&storage, &i.id, Some(T0 + 4.0 * HOUR));
            assert_eq!(entry.effect.runs_after_retirement_exposure_unknown, 1.0);
            assert!(render(&entry).contains("exposure time was never recorded"));
        });
    }

    #[test]
    fn proof_an_active_derived_artifact_prevents_a_completed_time_to_no_effect_measurement() {
        with_storage(|storage| {
            let i = add(&storage, r#"{"status":"deprecated"}"#);
            credit(&storage, &i.id, T0 + HOUR, Some(T0 + HOUR));
            storage
                .upsert_runtime_artifact(&artifact(T0, &i.id, "active", None))
                .unwrap();

            let entry = ledger(&storage, &i.id, Some(T0 + 5.0 * HOUR));
            assert_eq!(entry.effect.ms_from_first_negative_to_no_effect, None);
            assert_eq!(entry.effect.no_effect_at, None);
            let pending = entry.effect.no_effect_pending_reason.clone().unwrap();
            assert!(pending.to_string_lossy().contains("artifact"));
            assert!(render(&entry).contains("has NOT stopped having an effect"));
        });
    }

    #[test]
    fn guard_with_every_carrier_stopped_the_measure_completes_and_runs_to_the_last_carrier() {
        with_storage(|storage| {
            let i = add(&storage, "{}");
            credit(&storage, &i.id, T0 + HOUR, Some(T0 + HOUR));
            storage
                .upsert_runtime_artifact(&artifact(T0, &i.id, "active", None))
                .unwrap();
            retire(&storage, &i.id, T0 + 4.0 * HOUR);

            let entry = ledger(&storage, &i.id, Some(T0 + 9.0 * HOUR));
            assert!(entry.effect.live_artifacts.is_empty());
            assert_eq!(entry.effect.no_effect_at, Some((T0 + 4.0 * HOUR).into()));
            assert_eq!(
                entry.effect.ms_from_first_negative_to_no_effect,
                Some(3.0 * HOUR)
            );
            assert!(
                render(&entry).contains("time from the first evidence against it to no effect")
            );
        });
    }

    #[test]
    fn the_measure_runs_to_the_last_carrier_even_when_an_artifact_outlives_the_status_change() {
        with_storage(|storage| {
            let at = T0 + 2.0 * HOUR;
            let i = add(
                &storage,
                &format!(r#"{{"status":"deprecated","updatedAt":{at}}}"#),
            );
            credit(&storage, &i.id, T0 + HOUR, Some(T0 + HOUR));
            storage
                .upsert_runtime_artifact(&artifact(T0, &i.id, "retired", Some(T0 + 6.0 * HOUR)))
                .unwrap();

            let entry = ledger(&storage, &i.id, Some(T0 + 9.0 * HOUR));
            assert_eq!(entry.effect.no_effect_at, Some((T0 + 6.0 * HOUR).into()));
            assert_eq!(
                entry.effect.ms_from_first_negative_to_no_effect,
                Some(5.0 * HOUR)
            );
        });
    }
}
