//! `src/learning/run-provenance.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_rt::learning::run_provenance::{
    CAMPAIGN_TAG_PREFIX, RunProvenance, provenance_tags, run_provenance, with_run_provenance,
};
use sb_rt::{start, yield_now};

fn run_of(run_id: &str, campaign_id: Option<&str>) -> Option<RunProvenance> {
    Some(RunProvenance {
        run_id: Some(run_id.to_owned()),
        campaign_id: campaign_id.map(str::to_owned),
        unattended: None,
    })
}

fn tags(tags: &[&str]) -> Vec<String> {
    tags.iter().map(|t| (*t).to_owned()).collect()
}

fn run_id() -> Option<String> {
    run_provenance().and_then(|p| p.run_id)
}

#[test]
fn is_nothing_outside_a_run() {
    assert_eq!(run_provenance(), None);
    assert_eq!(provenance_tags(&tags(&["chain"])), tags(&["chain"]));
}

#[test]
fn holds_for_the_work_a_run_starts_including_after_an_await() {
    sb_rt::run(async {
        let work = with_run_provenance(run_of("task_1", Some("campaign_9")), || {
            start(async {
                assert_eq!(run_id().as_deref(), Some("task_1"));
                yield_now().await;
                let campaign = run_provenance().and_then(|p| p.campaign_id);
                assert_eq!(campaign.as_deref(), Some("campaign_9"));
            })
        });
        work.await;
        assert_eq!(run_provenance(), None);
    })
    .unwrap();
}

#[test]
fn does_not_let_a_nested_run_inherit_the_identity_of_the_task_that_started_it() {
    with_run_provenance(run_of("task_1", Some("campaign_9")), || {
        with_run_provenance(None, || {
            assert_eq!(run_provenance(), None);
            assert_eq!(provenance_tags(&[]), tags(&[]));
        });
        assert_eq!(run_id().as_deref(), Some("task_1"));
    });
}

#[test]
fn tags_the_campaign_once_and_never_the_run_id() {
    with_run_provenance(run_of("task_1", Some("campaign_9")), || {
        let tag = format!("{CAMPAIGN_TAG_PREFIX}campaign_9");
        assert_eq!(
            provenance_tags(&tags(&["chain"])),
            vec!["chain".to_owned(), tag.clone()]
        );
        assert_eq!(provenance_tags(std::slice::from_ref(&tag)), vec![tag]);
        assert!(!provenance_tags(&[]).iter().any(|t| t.contains("task_1")));
    });
}

#[test]
fn adds_no_tag_for_a_run_that_serves_no_campaign() {
    with_run_provenance(run_of("task_1", None), || {
        assert_eq!(provenance_tags(&tags(&["chain"])), tags(&["chain"]));
    });
    with_run_provenance(run_of("task_1", Some("")), || {
        assert_eq!(provenance_tags(&[]), tags(&[]));
    });
}
