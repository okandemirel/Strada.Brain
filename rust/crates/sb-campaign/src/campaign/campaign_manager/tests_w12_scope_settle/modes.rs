//! "shadow records and decides nothing (W09)" and "off is today's path (W09)".

use std::path::Path;

use sb_acceptance::campaign::model::MilestoneStatus;

use super::*;

/// The decisions a mode made of one stuck completion with EF-2 failing.
async fn decisions(mode: ScopeGateMode) -> (Harness, StoredCampaign) {
    let h = Build::new(mode).failing(|label| label == "EF-2").harness();
    let id = h.start().await.id.clone();
    h.complete(Done {
        result: "Sprint done.".into(),
        ..Done::key(TerminalKey::TaskStuck)
    });
    h.at_milestone(&id, 1.0).await;
    h.submitted(2).await;
    let campaign = h.get(&id);
    (h, campaign)
}

fn view(campaign: &StoredCampaign) -> Vec<(String, MilestoneStatus, f64)> {
    campaign
        .milestones
        .iter()
        .map(|m| (m.spec.id.clone(), m.status, m.budgets.attempts))
        .collect()
}

#[test]
fn the_same_settles_make_the_same_decisions_as_off_with_a_verdict_recorded_and_the_checks_taken_back_out_of_the_project()
 {
    sb_rt::run(async {
        let (off, off_c) = decisions(ScopeGateMode::Off).await;
        let (shadow, shadow_c) = decisions(ScopeGateMode::Shadow).await;
        assert_eq!(view(&shadow_c), view(&off_c));
        assert_eq!(shadow_c.state, off_c.state);
        assert_eq!(shadow.tasks.submitted(), off.tasks.submitted());
        // Off read nothing; shadow judged, recorded, and committed nothing.
        assert!(off_c.milestones[0].evidence.scope_verdict.is_none());
        assert!(
            off.storage
                .list_judgements(&off_c.id, None)
                .unwrap()
                .is_empty()
        );
        let recorded = verdict(&shadow_c.milestones[0]);
        assert_eq!(recorded.mode, ScopeGateMode::Shadow);
        assert!(!recorded.green);
        let judged = shadow.storage.list_judgements(&shadow_c.id, None).unwrap();
        assert_eq!(judged.len(), 1);
        assert!(!shadow.git_log().contains("acceptance checks"));
        assert!(!Path::new(&format!("{}/{ACCEPTANCE_DIR}", shadow.root)).exists());
        assert!(!shadow.runner_calls.borrow().is_empty());
        off.end().await;
        shadow.end().await;
    })
    .unwrap();
}

#[test]
fn off_calls_no_writer_and_no_runner_writes_no_verdict_and_settles_a_stuck_completion_as_before() {
    sb_rt::run(async {
        let h = Build::new(ScopeGateMode::Off).harness();
        let id = h.start().await.id.clone();
        h.complete(Done::key(TerminalKey::TaskStuck));
        h.at_milestone(&id, 1.0).await;
        h.submitted(2).await;
        assert_eq!(h.author.writes.get(), 0);
        assert!(h.runner_calls.borrow().is_empty());
        let c = h.get(&id);
        assert!(c.requirements.is_none());
        assert_eq!(c.milestones[0].status, MilestoneStatus::Green);
        assert!(c.milestones[0].evidence.scope_verdict.is_none());
        h.end().await;
    })
    .unwrap();
}
