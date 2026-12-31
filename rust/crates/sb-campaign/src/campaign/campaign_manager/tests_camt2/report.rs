//! Lines 5108-5149: what a requirement is, and what a report may headline.

use sb_acceptance::campaign::model::{Campaign, CampaignState, MilestoneStatus};

use super::support::*;
use crate::campaign::campaign_manager::ledger_sync::requirement_key;

fn key(text_of: &str) -> String {
    text(&requirement_key(&js(text_of)).unwrap())
}

#[test]
fn a_requirement_is_not_its_diagnostics() {
    let base = "EVIDENCE UNAVAILABLE — no tool for it in this run: audio generator unavailable";
    assert_eq!(
        key(&format!("{base}, attempt 1")),
        key(&format!("{base}, attempt 2"))
    );
    assert_eq!(key(&format!("{base} (attempt 3 of 5)")), key(base));
    assert_eq!(key(&format!("{base} — try 7")), key(base));
    assert_eq!(
        key("Shop: absent at 2026-09-12T21:14:00Z"),
        key("Shop: absent")
    );
    assert_eq!(key("Shop: absent run a1b2c3d4"), key("Shop: absent"));
    // …and two different requirements are still different.
    assert_ne!(key("Save: absent"), key("Shop: absent"));
    // A number that is part of what was asked for is not a diagnostic tail.
    assert_eq!(key("The game ships 12 levels"), "The game ships 12 levels");
}

#[test]
fn never_headlines_a_campaign_that_is_not_done_as_complete() {
    case(async |fx| {
        let report = async |change: &dyn Fn(&mut Campaign)| {
            let mut row = campaign("c1", "chat1", &fx.root);
            row.gdd_path = Some("docs/Game_GDD.md".into());
            row.state = CampaignState::Done;
            row.milestones = vec![milestone(
                "m1",
                "Sprint A",
                "p",
                MilestoneStatus::Green,
                1.0,
            )];
            change(&mut row);
            let built = fx
                .manager()
                .build_delivery_report(&cell(row), false)
                .await
                .unwrap();
            text(&built)
        };
        let unopened = report(&|c| {
            c.state = CampaignState::Failed;
            c.last_error = Some(js("no entry scene could be opened"));
        })
        .await;
        assert!(unopened.contains("NOT DELIVERED"));
        assert!(unopened.contains("no entry scene"));
        let silent = report(&|c| c.state = CampaignState::Failed).await;
        assert!(silent.contains("recorded no cause"));
        // A record with no sprint at all says so instead of reading as a delivery.
        let empty = report(&|c| c.milestones.clear()).await;
        assert!(empty.contains("carries no sprint at all"));
        // …and a campaign that really is done still reads as delivered.
        assert!(report(&|_| {}).await.contains("game build complete"));
    });
}
