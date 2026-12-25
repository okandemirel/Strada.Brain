//! The history side of the cases of `src/history/project-history-campaign.test.ts`.
//! `CampaignManager` is another unit's: what it hands the recorder (`campaign-manager.ts`,
//! the GDD approval, `recordProjectHistory` and `storeDeliveryPackage`) stands in for it.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, dead_code)]

mod common;
#[path = "rec1_common/history.rs"]
mod history;
mod rec1_common;
#[path = "rec1_common/storage.rs"]
mod storage;

use std::rc::Rc;

use history::*;
use sb_contracts::AppError;
use sb_js::JsString;
use sb_js::json::Value;
use sb_records::history::project_history::{
    ProjectHistoryEvent, ProjectHistoryStore, ProjectHistoryVersion, ReadProjectHistoryQuery,
};
use sb_records::history::project_history_recorder::{
    ProjectHistoryRecorder, ProjectHistoryRecorderInput, ProjectHistoryRecorderOwner,
    create_project_history_recorder, safe_record_project_history,
};
use storage::*;

const OWNER: &str = "okan";
const OTHER: &str = "someone-else";
const ROOT: &str = "/invented/project";
const CAMPAIGN: &str = "campaign_1_test";

fn fact(
    kind: &str,
    summary: &str,
    revision: &str,
    sha: Option<&str>,
    payload: &str,
    dedupe_key: &str,
) -> ProjectHistoryRecorderInput {
    ProjectHistoryRecorderInput {
        kind: kind.into(),
        summary: summary.into(),
        owner: Some(ProjectHistoryRecorderOwner {
            user_id: Some(OWNER.into()),
            ..Default::default()
        }),
        version: Some(ProjectHistoryVersion {
            campaign_revision: Some(revision.into()),
            commit_sha: sha.map(JsString::from),
        }),
        payload: Some(input(payload).as_object().unwrap().clone()),
        project_id: None,
        dedupe_key: Some(dedupe_key.into()),
    }
}

fn approval() -> ProjectHistoryRecorderInput {
    fact(
        "decision",
        &format!("GDD approved for {CAMPAIGN}"),
        "gdd-r1",
        None,
        r#"{"campaignId":"campaign_1_test","decision":"approved","gate":"gdd-approval","gddPath":"docs/Game_GDD.md",
            "gddSha256":"0f","gddRevision":1,"draftAttempts":0,"channelType":"web"}"#,
        &format!("{CAMPAIGN}:gdd-approval:1:0f"),
    )
}

fn milestone(
    id: &str,
    title: &str,
    status: &str,
    sha: Option<&str>,
) -> ProjectHistoryRecorderInput {
    fact(
        "milestone",
        &format!("{title} — {status}"),
        "gdd-r0",
        sha,
        &format!(
            r#"{{"campaignId":"{CAMPAIGN}","milestoneId":"{id}","status":"{status}","attempts":1,"testVerdict":"42/42"}}"#
        ),
        &format!("{CAMPAIGN}:{id}:{status}:1"),
    )
}

fn delivery(revision: u32, sha256: &str) -> ProjectHistoryRecorderInput {
    fact(
        "delivery",
        &format!("Invented game — delivery package revision {revision}"),
        &format!("pkg-r{revision}"),
        None,
        &format!(
            r#"{{"campaignId":"{CAMPAIGN}","campaignState":"done","packageRevision":{revision},"documentSha256":"{sha256}",
                "gddRevision":3,"completeness":{{"present":1,"of":2,"failed":0,"missing":1,"notMeasured":0}}}}"#
        ),
        &format!("{CAMPAIGN}:delivery:{revision}:{sha256}"),
    )
}

struct World {
    t: Fresh,
    recorder: ProjectHistoryRecorder,
    history: ProjectHistoryStore,
}

fn world() -> World {
    let t = fresh();
    let recorder = create_project_history_recorder(Rc::clone(&t.storage), ROOT);
    let history = ProjectHistoryStore::new(Rc::clone(&t.storage));
    World {
        t,
        recorder,
        history,
    }
}

impl World {
    fn record(&self, input: &ProjectHistoryRecorderInput) -> Option<ProjectHistoryEvent> {
        safe_record_project_history(Some(&self.recorder), input).unwrap()
    }

    fn events_of(&self, kind: &str, viewer: &str) -> Vec<ProjectHistoryEvent> {
        self.history
            .list(&ReadProjectHistoryQuery {
                kinds: Some(vec![kind.into()]),
                ..ask(Some(viewer), Some(100.0))
            })
            .unwrap()
    }
}

fn payload_has(event: &ProjectHistoryEvent, expected: &str) {
    for (key, value) in input(expected).as_object().unwrap().iter() {
        assert_eq!(
            event.payload.get(key.to_string_lossy().as_str()),
            Some(value)
        );
    }
}

fn owned_by_the_campaigns_user(event: &ProjectHistoryEvent) {
    assert_eq!(event.owner.scope, JsString::from("user"));
    assert_eq!(event.owner.user_id, Some(OWNER.into()));
}

#[test]
fn records_who_approved_what_bound_to_the_gdd_revision_and_shows_it_to_nobody_else() {
    let w = world();
    w.record(&approval());
    let decisions = w.events_of("decision", OWNER);
    assert_eq!(decisions.len(), 1);
    let decision = &decisions[0];
    assert_eq!(
        summaries(&decisions),
        [format!("GDD approved for {CAMPAIGN}")]
    );
    owned_by_the_campaigns_user(decision);
    assert_eq!(decision.project_id, JsString::from(ROOT));
    assert_eq!(decision.version.campaign_revision, Some("gdd-r1".into()));
    payload_has(
        decision,
        r#"{"campaignId":"campaign_1_test","decision":"approved","gate":"gdd-approval","gddPath":"docs/Game_GDD.md","gddRevision":1,"channelType":"web"}"#,
    );
    assert!(matches!(
        decision.payload.get("gddSha256"),
        Some(Value::String(_))
    ));
    assert!(
        w.history
            .list(&ask(Some(OTHER), Some(100.0)))
            .unwrap()
            .is_empty()
    );
    assert_eq!(w.history.get(&decision.id, Some(OTHER)).unwrap(), None);
    w.t.storage.close().unwrap();
    let reopened = storage_at(&w.t.dir, &w.t.file);
    reopened.initialize().unwrap();
    let after = ProjectHistoryStore::new(Rc::clone(&reopened))
        .get(&decision.id, Some(OWNER))
        .unwrap()
        .unwrap();
    assert_eq!(after.version.campaign_revision, Some("gdd-r1".into()));
    reopened.close().unwrap();
}

#[test]
fn records_the_approval_once_however_many_times_the_gate_is_re_entered() {
    let w = world();
    assert!(w.record(&approval()).is_some());
    assert!(w.record(&approval()).is_none());
    assert_eq!(w.events_of("decision", OWNER).len(), 1);
}

#[test]
fn records_a_green_and_a_failed_milestone_with_the_commit_each_landed_as() {
    let w = world();
    w.record(&milestone(
        "m1",
        "Sprint A",
        "green",
        Some("aaaaaaaaaaaa1111"),
    ));
    w.record(&milestone("m2", "Sprint B", "failed", None));
    let milestones = w.events_of("milestone", OWNER);
    let mut names = summaries(&milestones);
    names.sort();
    assert_eq!(names, ["Sprint A — green", "Sprint B — failed"]);
    let green = milestones
        .iter()
        .find(|e| e.summary.to_string_lossy().contains("Sprint A"))
        .unwrap();
    owned_by_the_campaigns_user(green);
    assert_eq!(green.version.commit_sha, Some("aaaaaaaaaaaa1111".into()));
    payload_has(
        green,
        r#"{"campaignId":"campaign_1_test","milestoneId":"m1","status":"green","attempts":1,"testVerdict":"42/42"}"#,
    );
    assert!(w.events_of("milestone", OTHER).is_empty());
}

#[test]
fn records_a_milestone_outcome_once_not_once_per_save() {
    let w = world();
    for _ in 0..3 {
        w.record(&milestone("m1", "Sprint A", "green", None));
    }
    assert_eq!(
        summaries(&w.events_of("milestone", OWNER)),
        ["Sprint A — green"]
    );
}

#[test]
fn records_the_campaigns_own_terminal_state() {
    let w = world();
    w.record(&fact(
        "milestone",
        &format!("Campaign {CAMPAIGN} — cancelled"),
        "gdd-r0",
        None,
        r#"{"campaignId":"campaign_1_test","state":"cancelled","milestones":0,"green":0}"#,
        &format!("{CAMPAIGN}:campaign:cancelled"),
    ));
    let terminal = w.events_of("milestone", OWNER);
    assert_eq!(terminal.len(), 1);
    owned_by_the_campaigns_user(&terminal[0]);
    payload_has(
        &terminal[0],
        r#"{"campaignId":"campaign_1_test","state":"cancelled"}"#,
    );
}

#[test]
fn records_the_delivery_with_its_campaign_revision_and_completeness() {
    let w = world();
    w.record(&delivery(1, "d1"));
    let deliveries = w.events_of("delivery", OWNER);
    assert_eq!(deliveries.len(), 1);
    let one = &deliveries[0];
    assert_eq!(one.version.campaign_revision, Some("pkg-r1".into()));
    owned_by_the_campaigns_user(one);
    payload_has(
        one,
        r#"{"campaignId":"campaign_1_test","packageRevision":1,"gddRevision":3}"#,
    );
    assert!(one.payload.get("completeness").is_some());
    assert!(matches!(
        one.payload.get("documentSha256"),
        Some(Value::String(_))
    ));
    assert!(w.events_of("delivery", OTHER).is_empty());
}

/// The package store decides what is a new revision; the history keeps one event for each.
#[test]
fn gives_every_stored_package_revision_its_own_delivery_event() {
    let w = world();
    w.record(&delivery(1, "d1"));
    w.record(&delivery(1, "d1"));
    let revisions = |w: &World| {
        let mut all: Vec<String> = w
            .events_of("delivery", OWNER)
            .iter()
            .map(|e| {
                e.version
                    .campaign_revision
                    .clone()
                    .unwrap()
                    .to_string_lossy()
            })
            .collect();
        all.sort();
        all
    };
    assert_eq!(revisions(&w), ["pkg-r1"]);
    w.record(&delivery(2, "d2"));
    assert_eq!(revisions(&w), ["pkg-r1", "pkg-r2"]);
    for event in w.events_of("delivery", OWNER) {
        owned_by_the_campaigns_user(&event);
    }
}

#[test]
fn still_delivers_when_the_history_recorder_throws() {
    let thrower: ProjectHistoryRecorder = Rc::new(|_| Err(AppError::new("history is on fire")));
    let result = safe_record_project_history(Some(&thrower), &delivery(1, "d1"));
    assert_eq!(result.unwrap(), None);
}

#[test]
fn records_nothing_when_no_recorder_is_wired() {
    let w = world();
    for input in [approval(), delivery(1, "d1")] {
        assert_eq!(safe_record_project_history(None, &input).unwrap(), None);
    }
    let count = query(&w.t.file, "SELECT COUNT(*) AS n FROM project_history");
    assert_eq!(count[0].get("n").and_then(Value::as_number), Some(0.0));
}
