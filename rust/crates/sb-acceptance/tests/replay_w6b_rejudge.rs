//! `rejudge` cases that replay stored verdicts (`cases-b-rejudge.json`): they read the stored
//! input with the campaign codec.

#![allow(clippy::unwrap_used)]

mod w6b;

#[path = "w6b/run.rs"]
mod run;

#[test]
fn stored_verdict_cases() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-acceptance/W6-ACC4/cases-b-rejudge.json");
    assert!(sb_replay::assert_replay(&path, run::run).total > 0);
}

/// The run is read before the worker's words are asked about.
#[test]
fn asks_for_the_stamps_before_the_prose() {
    use sb_acceptance::campaign::scope_report::{RecordedTip, RejudgeDeps, rejudge_campaign};
    use sb_acceptance::campaign::scope_types::parse_scope_gate_mode;

    let asked = std::cell::RefCell::new(Vec::new());
    let campaign = w6b::campaign(
        &sb_js::json::parse(
            r#"{"id":"c1","milestones":[{"id":"m1","title":"T","prompt":"p","status":"green","attempts":0}],
                "requirements":{"version":1,"gddSha256":"s","gddRevision":1,"extractedAtMs":1,"rows":[],
                "overflow":{"count":0,"sections":[]},"numberingGaps":[],"llmAdded":0}}"#,
        )
        .unwrap(),
    );
    let judged = rejudge_campaign(
        &campaign,
        &RejudgeDeps {
            judgements: &[],
            sources: &[],
            tip_of: &|_| {
                asked.borrow_mut().push("tip");
                Some(RecordedTip {
                    status: "completed".to_owned(),
                    result: Some("all good".into()),
                    run_integrity: None,
                })
            },
            stamps_in: &|_| {
                asked.borrow_mut().push("stamps");
                Vec::new()
            },
            prose_failure: &|_| {
                asked.borrow_mut().push("prose");
                false
            },
            mode: parse_scope_gate_mode(Some("on")).mode,
        },
    );
    assert!(judged[0].judgement.is_some());
    assert_eq!(*asked.borrow(), ["tip", "stamps", "prose"]);
}
