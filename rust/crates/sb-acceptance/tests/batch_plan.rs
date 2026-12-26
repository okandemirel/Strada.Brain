//! `campaign/batch-plan.test.ts`.

use sb_acceptance::campaign::batch_plan::*;
use sb_acceptance::campaign::producer_evidence::{PLAY_RUN_BUDGET_MS, sessions_that_fit_one_run};

fn input(catalogue: Option<f64>, played: &[f64], deadline: f64) -> BatchPlanInput {
    BatchPlanInput {
        catalogue,
        played: played.to_vec(),
        round_seconds: None,
        deadline_seconds: Some(deadline),
        boot_seconds: Some(30.0),
    }
}

/// `toMatchObject({ kind, sessions })`.
fn expect(input: &BatchPlanInput, kind: &str, sessions: &str) {
    let plan = plan_session_batch(input);
    assert_eq!(plan.kind(), kind);
    assert_eq!(plan.request().expect("runnable").sessions, sessions);
}

#[test]
fn discovers_an_unknown_catalogue_with_one_session() {
    expect(&input(None, &[], 45.0), "discover", "1");
    expect(&input(None, &[], 465.0), "discover", "1");
}

#[test]
fn clips_a_known_catalogue_and_walks_it_across_runs() {
    let all: Vec<f64> = (1..=13).map(f64::from).collect();
    expect(&input(Some(4.0), &[], 465.0), "batch", "1-4");
    expect(&input(Some(13.0), &[], 45.0), "batch", "1-12");
    expect(&input(Some(13.0), &all[..12], 45.0), "batch", "13");
    expect(
        &input(Some(13.0), &[1.0, 3.0], 45.0),
        "batch",
        "2,4,5,6,7,8,9,10,11,12,13",
    );
    expect(&input(Some(13.0), &all, 45.0), "covered", "1-12");
    expect(&input(Some(4.0), &[], 45.0), "batch", "1-4");
}

#[test]
fn a_legal_round_whose_headroom_overshoots_the_budget_is_trimmed_and_disclosed() {
    assert_eq!(sessions_that_fit_one_run(2715.0, 30.0, None), 0.0);
    let largest = largest_deadline_that_fits(30.0, None);
    assert_eq!(
        largest,
        ((PLAY_RUN_BUDGET_MS - 45_000.0 - 30_000.0) / 1000.0).floor() - 5.0
    );
    let plan = plan_session_batch(&BatchPlanInput {
        round_seconds: Some(1800.0),
        ..input(Some(2.0), &[], 2715.0)
    });
    assert_eq!(plan.kind(), "batch");
    let request = plan.request().expect("runnable");
    assert_eq!(request.sessions, "1");
    assert_eq!(request.deadline_seconds, largest);
    assert!(
        request
            .trimmed
            .as_deref()
            .expect("disclosed")
            .contains("trimmed from 2715 s")
    );
}

#[test]
fn a_round_that_exceeds_one_runs_budget_is_refused_by_name() {
    let plan = plan_session_batch(&BatchPlanInput {
        round_seconds: Some(3000.0),
        ..input(Some(2.0), &[], 4515.0)
    });
    assert_eq!(plan.kind(), "unfit");
    let BatchPlan::Unfit { reason } = plan else {
        panic!("unfit")
    };
    assert!(reason.contains("a round of 3000 s cannot be played in one run"));
    assert!(reason.contains("no resumable run is available"));
}
