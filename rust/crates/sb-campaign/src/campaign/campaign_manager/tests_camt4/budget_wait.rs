//! `src/campaign/campaign-budget-wait.test.ts`: a budget refusal is not the sprint's failure.
//! The executor parks the refused run; the campaign holds its sprint for that, charges nothing
//! however long the window stays shut, and does not count the wait against the time box.

use std::rc::Rc;

use sb_contracts::tasks::types::TaskStatus;
use sb_tasks::tasks::budget_wait::BUDGET_WAIT_MARKER;

use crate::campaign::campaign_budget_wait::BUDGET_RECHECK_HORIZON_MS;

use super::super::commands::CampaignContext;
use super::{CampaignManager, Rig, advance, js, plan, run_test, wait_for, write};

const HOUR: f64 = 60.0 * 60_000.0;

/// The executor's block: the row carries the text, the event repeats it.
fn park(rig: &Rig, id: &str) {
    let parked = format!(
        "Mission parked on the budget window. {BUDGET_WAIT_MARKER} Last blocker: the wallet"
    );
    rig.tasks.mark_terminal(id, TaskStatus::Blocked);
    rig.tasks.set_result(id, &parked);
    rig.tasks.set_updated_at(id, sb_rt::date_now());
    rig.tasks.emit("task:blocked", id, &parked);
}

fn context() -> CampaignContext {
    CampaignContext {
        chat_id: "chat-1".into(),
        channel_type: "web".into(),
        user_id: "u1".into(),
        conversation_id: None,
    }
}

fn started() -> (Rig, Rc<CampaignManager>) {
    sb_rt::use_virtual_time();
    let rig = Rig::new("project");
    write(rig.path("docs/Orchard_GDD.md"), "# Orchard GDD");
    rig.planner.ladder.borrow_mut().ladder.milestones.extend([
        plan("Sprint A", "build the orchards"),
        plan("Sprint B", "deliver"),
    ]);
    let mut options = rig.options();
    options.retry_adoption_grace_ms = Some(10.0);
    options.milestone_time_box_ms = Some(2.0 * HOUR);
    let manager = CampaignManager::new(options);
    manager.attach_events();
    (rig, manager)
}

/// A campaign with its first sprint submitted.
async fn building(rig: &Rig, manager: &CampaignManager) -> String {
    let campaign = manager
        .start_from_gdd(&context(), &js("# GDD"), Some("docs/Orchard_GDD.md"))
        .unwrap();
    let tasks = rig.tasks.clone();
    wait_for("the sprint", || tasks.submitted() == 1).await;
    campaign.with(|c| c.id.clone())
}

#[test]
fn holds_the_sprint_charging_nothing_for_as_long_as_the_executor_keeps_it_parked() {
    run_test(async {
        let (rig, manager) = started();
        let id = building(&rig, &manager).await;

        for _ in 0..12 {
            park(&rig, "task_1");
            advance(HOUR).await;
        }

        assert_eq!(rig.tasks.submitted(), 1);
        assert_eq!(rig.get(&id).milestones[0].budgets.attempts, 1.0);
        assert_eq!(rig.get(&id).state.as_str(), "executing");
    });
}

#[test]
fn submits_the_sprint_again_uncharged_when_the_parked_runs_recheck_is_gone() {
    run_test(async {
        let (rig, manager) = started();
        let id = building(&rig, &manager).await;

        park(&rig, "task_1");
        advance(BUDGET_RECHECK_HORIZON_MS + 2.0 * 60_000.0).await;

        let tasks = rig.tasks.clone();
        wait_for("the resubmit", || tasks.submitted() == 2).await;
        assert_eq!(rig.get(&id).milestones[0].budgets.attempts, 1.0);
    });
}

#[test]
fn does_not_count_the_wait_against_the_sprints_time_box() {
    run_test(async {
        let (rig, manager) = started();
        let id = building(&rig, &manager).await;
        for _ in 0..6 {
            park(&rig, "task_1");
            advance(HOUR).await;
        }
        // The window drained: the executor resumes the run under a new task.
        rig.tasks.retry("task_1");
        advance(HOUR).await;

        let sprint = rig.get(&id).milestones[0].clone();
        assert_eq!(sprint.evidence.task_id.as_deref(), Some("task_2"));
        assert_eq!(sprint.budgets.time_box_escalations.unwrap_or(0.0), 0.0);
        assert_eq!(rig.tasks.submitted(), 2);
    });
}

#[test]
fn holds_the_gdd_draft_the_same_way_with_no_revision_round_spent() {
    run_test(async {
        let (rig, manager) = started();
        let campaign = manager
            .start_from_idea(&context(), &js("an orchard game"))
            .unwrap();
        let tasks = rig.tasks.clone();
        wait_for("the draft", || tasks.submitted() == 1).await;

        for _ in 0..4 {
            park(&rig, "task_1");
            advance(HOUR).await;
        }
        assert_eq!(rig.tasks.submitted(), 1);
        advance(BUDGET_RECHECK_HORIZON_MS).await;

        wait_for("the second draft", || tasks.submitted() == 2).await;
        assert_eq!(rig.tasks.prompt(1), rig.tasks.prompt(0));
        let id = campaign.with(|c| c.id.clone());
        assert_eq!(rig.get(&id).draft_attempts, 0.0);
    });
}
