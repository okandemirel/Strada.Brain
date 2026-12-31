//! Lines 5108-5149: what a requirement is, and what a report may headline.

use sb_acceptance::campaign::model::{Campaign, CampaignState, MilestoneStatus};

use super::support::*;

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
