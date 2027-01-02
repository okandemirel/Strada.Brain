//! "the time box (scope gate on, W09)" and "the campaign's own calls are made for their
//! campaign (task #73)".

use sb_acceptance::campaign::model::{CampaignState, MilestoneStatus};
use sb_acceptance::campaign::scope_types::OwnershipReason;

use super::gate::queued_ids;
use super::last_milestone::at_the_gate;
use super::*;

fn with_box(build: Build) -> Harness {
    build.harness_with(|options, _| options.milestone_time_box_ms = Some(60_000.0))
}

fn overrun(h: &Harness) {
    h.complete(Done::failed(
        "ran out of steps",
        TerminalKey::MaxStepsReached,
    ));
}

/// The milestone has run past its box.
fn started_hours_ago(h: &Harness, id: &str, hours: f64) {
    h.change(id, |c| {
        c.milestones[0].evidence.started_at_ms = Some(sb_rt::date_now() - hours * 3_600_000.0);
    });
}

fn owned(campaign: &StoredCampaign, id: &str) -> Vec<String> {
    let rows = &campaign.requirements.as_ref().unwrap().rows;
    rows.iter()
        .filter(|r| r.owner.as_deref() == Some(id))
        .map(label_of)
        .collect()
}

#[test]
fn splits_the_open_rows_half_stay_in_gdd_order_the_rest_move_to_a_split_sprint_and_the_directive_names_the_kept_rows()
 {
    sb_rt::run(async {
        let h = with_box(Build::on().failing(|_| true));
        let id = h.start().await.id.clone();
        started_hours_ago(&h, &id, 2.0);
        overrun(&h);
        h.until("the split sprint", || {
            h.get(&id).milestones.iter().any(|m| m.spec.id == "m1-tb1")
        })
        .await;
        let now = h.get(&id);
        let m1 = &now.milestones[0];
        let split = &now.milestones[1];
        assert_eq!(split.spec.id, "m1-tb1");
        // `split.timeBoxSplitFrom`, which only the stored row holds, at the original's place.
        let stored = split
            .stored
            .0
            .as_deref()
            .and_then(Value::as_object)
            .unwrap();
        assert_eq!(stored.get("timeBoxSplitFrom"), Some(&Value::from("m1")));
        let keys: Vec<String> = stored.iter().map(|(k, _)| k.to_string_lossy()).collect();
        let at = keys.iter().position(|k| k == "attempts").unwrap();
        assert_eq!(keys[at + 1..at + 3], ["timeBoxSplitFrom", "requirementIds"]);
        // Three open rows: two stay (⌈3/2⌉), one moves.
        assert_eq!(owned(&now, "m1"), ["EF-1", "EF-2"]);
        assert_eq!(owned(&now, "m1-tb1"), ["EF-3"]);
        let moved = by_label(&now, "EF-3");
        assert_eq!(
            moved.ownership.last().map(|o| o.reason),
            Some(OwnershipReason::TimeBoxSplit)
        );
        assert!(prompt(m1).contains("EF-1"));
        assert!(prompt(m1).contains("EF-2"));
        assert!(!prompt(m1).contains("report precisely what remains"));
        assert!(prompt(m1).contains("time-box split 1"));
        h.end().await;
    })
    .unwrap();
}

#[test]
fn a_third_overrun_parks_a_milestone_that_owns_rows_instead_of_stopping_the_campaign_and_the_ladder_moves_on()
 {
    sb_rt::run(async {
        let h = with_box(Build::on().failing(|label| label == "EF-2"));
        let id = h.start().await.id.clone();
        // Past two narrowings already, with no attempt left.
        h.change(&id, |c| {
            let m = &mut c.milestones[0];
            m.evidence.started_at_ms = Some(sb_rt::date_now() - 5.0 * 3_600_000.0);
            m.budgets.time_box_escalations = Some(2.0);
            m.budgets.attempts = 2.0;
        });
        overrun(&h);
        h.submitted(2).await;
        let now = h.get(&id);
        let m1 = &now.milestones[0];
        assert_eq!(now.state, CampaignState::Executing);
        assert_eq!(now.current_milestone, 1.0);
        assert_eq!(m1.status, MilestoneStatus::Failed);
        assert_eq!(m1.evidence.parked.as_ref().map(|p| p.queued.len()), Some(3));
        let mut queued = queued_ids(&now);
        queued.sort();
        let mut expected: Vec<String> = ["EF-1", "EF-2", "EF-3"]
            .iter()
            .map(|label| by_label(&now, label).rid)
            .collect();
        expected.sort();
        assert_eq!(queued, expected);
        assert!(
            h.told
                .borrow()
                .iter()
                .any(|m| m.contains("PARKED") && m.contains("time box"))
        );
        h.end().await;
    })
    .unwrap();
}

#[test]
fn never_splits_the_last_planned_milestone_into_one_after_it_its_rows_stay_half_of_them_first() {
    sb_rt::run(async {
        let h = with_box(Build::on().one_rung().failing(|_| true));
        let id = h.start().await.id.clone();
        started_hours_ago(&h, &id, 2.0);
        overrun(&h);
        h.until("the first escalation", || {
            h.get(&id).milestones[0].budgets.time_box_escalations == Some(1.0)
        })
        .await;
        let now = h.get(&id);
        let m1 = &now.milestones[0];
        // Still the delivery sprint: nothing was inserted after it, and it owns every row it
        // owned.
        let ids: Vec<&str> = now.milestones.iter().map(|m| m.spec.id.as_str()).collect();
        assert_eq!(ids, ["m1"]);
        assert!(owned(&now, "m1").len() > 2);
        assert!(prompt(m1).contains("EF-1"));
        assert!(prompt(m1).contains("stay with this sprint"));
        assert!(!prompt(m1).contains("report precisely what remains"));
        assert!(!prompt(m1).contains("time-box split"));
        h.end().await;
    })
    .unwrap();
}

#[test]
fn the_writer_s_write_and_repair_calls_and_the_planner_s_ledger_and_coverage_calls_run_in_the_campaign_s_billing_scope()
 {
    sb_rt::run(async {
        // Who is in scope when each call starts: the campaign a ledger row would name.
        let seen: Rc<Seen> = Rc::default();
        let author = Author::scripted(Script {
            seen: Some(seen.clone()),
            ..Script::default()
        });
        let mut build = Build::on()
            .one_rung()
            .author(author)
            .unregistered_until_regenerated();
        build.seen = seen.clone();
        let h = build.harness();
        let id = h.start().await.id.clone();
        // The one rung is the final one, its delivery bounces spent: the delivery gate decides
        // on this settle.
        at_the_gate(&h, &id, None);
        h.complete(Done::default());
        h.in_state(&id, CampaignState::Failed).await;
        let seen = seen.0.borrow().clone();
        let calls: Vec<&str> = seen.iter().map(|(call, _)| *call).collect();
        assert_eq!(
            calls,
            [
                "planMilestones",
                "complete",
                "write",
                "regenerate",
                "auditCoverage"
            ]
        );
        assert!(
            seen.iter()
                .all(|(_, campaign)| campaign.as_deref() == Some(&id)),
            "{seen:?}"
        );
        h.end().await;
    })
    .unwrap();
}
