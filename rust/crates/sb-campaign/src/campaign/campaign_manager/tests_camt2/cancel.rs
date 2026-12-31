//! Cancellation, supersession, lineage and revival appointments.

use sb_acceptance::campaign::model::{CampaignState, MilestoneStatus};
use sb_contracts::tasks::types::{TaskCancelReason, TaskStatus};

use super::support::*;
use crate::campaign::campaign_manager::CampaignCell;

const USER: Option<TaskCancelReason> = Some(TaskCancelReason::User);
const SUPERSEDED: Option<TaskCancelReason> = Some(TaskCancelReason::Superseded);

async fn started(fx: &Fx) -> String {
    let id = fx.start_gdd("# GDD", Some("docs/Game_GDD.md"));
    fx.wait_submitted(1).await;
    id
}

fn last_error(fx: &Fx, id: &str) -> String {
    fx.get(id).last_error.as_ref().map(text).unwrap_or_default()
}

fn set_task(fx: &Fx, id: &str, task: &str) {
    let mut stored = fx.get(id);
    stored.campaign.milestones[0].evidence.task_id = Some(task.to_owned());
    fx.save(&stored);
}

#[test]
fn retiring_a_campaign_cancels_every_live_task_of_its_lineage_not_just_the_tip() {
    case(async |fx| {
        let id = fx.to_final("# GDD").await;
        // An older descendant of the first sprint's lineage, still blocked, carrying a prompt
        // that matches no milestone, with a live tip beyond it.
        let tasks = fx.tasks();
        let orphan = tasks.add_retry("task_1", TaskStatus::Blocked);
        tasks.set_prompt(&orphan, "an unrelated continuation");
        let tip = tasks.add_retry(&orphan, TaskStatus::Executing);
        tasks.set_prompt(&tip, "an unrelated continuation");

        fx.settle_task("green, shipping", "task_3");
        fx.wait_state(&id, CampaignState::Done).await;

        wait!(fx.tasks().cancelled().contains(&orphan));
        wait!(fx.tasks().cancelled().contains(&tip));
    });
}

#[test]
fn a_supersession_event_does_not_stop_the_replacement_it_made_way_for() {
    case(async |fx| {
        let id = started(&fx).await;
        let tasks = fx.tasks();
        let replacement = tasks.add_retry("task_1", TaskStatus::Blocked);
        tasks.set_prompt(&replacement, &tasks.prompt_at(0));
        set_task(&fx, &id, &replacement);
        tasks.cancel_task("task_1", SUPERSEDED);
        tasks.emit("task:cancelled", "task_1", "cancelled");
        sleep(200.0).await;

        assert!(!last_error(&fx, &id).contains("was cancelled"));
        assert_ne!(fx.state(&id), CampaignState::Failed);
    });
}

#[test]
fn a_stop_order_in_the_middle_of_the_lineage_is_found() {
    case(async |fx| {
        let id = started(&fx).await;
        let tasks = fx.tasks();
        let mut chain = Vec::new();
        let mut end = "task_1".to_owned();
        for _ in 0..10 {
            end = tasks.add_retry(&end, TaskStatus::Blocked);
            chain.push(end.clone());
        }
        let middle = chain[5].clone();
        let tip = chain.last().unwrap().clone();
        for task in [&middle, &tip] {
            tasks.set_prompt(task, &tasks.prompt_at(0));
        }
        tasks.cancel_task(&middle, USER);
        tasks.emit("task:blocked", &tip, "still stuck");

        fx.wait_state(&id, CampaignState::Failed).await;
        assert!(last_error(&fx, &id).contains("NOT DELIVERED"));
    });
}

#[test]
fn the_lineage_walk_looks_at_the_milestones_own_task_first() {
    case(async |fx| {
        started(&fx).await;
        let tasks = fx.tasks();
        let mut chain: Vec<String> = Vec::new();
        for _ in 0..5 {
            let parent = chain.last().map_or("task_1", String::as_str).to_owned();
            chain.push(tasks.add_retry(&parent, TaskStatus::Blocked));
        }
        tasks.record_asked();
        fx.manager().lineage_was_cancelled_on_purpose("task_1");
        let asked = tasks.asked();
        let at = |id: &str| asked.iter().position(|a| a == id);
        // The nodes only the walk touches.
        let first_middle = chain[..chain.len() - 1]
            .iter()
            .filter_map(|id| at(id))
            .min()
            .unwrap();
        assert!(at("task_1").unwrap() < first_middle);
    });
}

#[test]
fn a_cancelled_task_under_a_live_child_still_stops_the_campaign() {
    case(async |fx| {
        let id = started(&fx).await;
        let tasks = fx.tasks();
        let child = tasks.add_retry("task_1", TaskStatus::Executing);
        tasks.set_prompt(&child, &tasks.prompt_at(0));
        tasks.cancel_task("task_1", USER);
        tasks.emit("task:cancelled", "task_1", "cancelled");

        fx.wait_state(&id, CampaignState::Failed).await;
        assert!(last_error(&fx, &id).contains("NOT DELIVERED"));
        wait!(fx.tasks().cancelled().contains(&child));
    });
}

#[test]
fn a_cancel_on_an_adopted_lineages_ancestor_still_reaches_the_campaign() {
    case(async |fx| {
        let id = started(&fx).await;
        let tasks = fx.tasks();
        let adopted = tasks.add_retry("task_1", TaskStatus::Executing);
        tasks.set_prompt(&adopted, &tasks.prompt_at(0));
        set_task(&fx, &id, &adopted);
        tasks.mark_terminal("task_1", TaskStatus::Blocked);
        tasks.cancel_task("task_1", USER);
        tasks.emit("task:cancelled", "task_1", "cancelled");

        fx.wait_state(&id, CampaignState::Failed).await;
        assert!(last_error(&fx, &id).contains("NOT DELIVERED"));
    });
}

#[test]
fn the_same_shape_with_a_supersession_keeps_working() {
    case(async |fx| {
        let id = started(&fx).await;
        let tasks = fx.tasks();
        let child = tasks.add_retry("task_1", TaskStatus::Executing);
        tasks.set_prompt(&child, &tasks.prompt_at(0));
        tasks.cancel_task("task_1", SUPERSEDED);
        tasks.emit("task:cancelled", "task_1", "cancelled");
        sleep(250.0).await;
        assert_ne!(fx.state(&id), CampaignState::Failed);
    });
}

#[test]
fn a_sprint_cancelled_on_purpose_stops_the_campaign_instead_of_continuing_its_work() {
    case(async |fx| {
        let id = started(&fx).await;
        fx.tasks().cancel_task("task_1", USER);
        fx.tasks().emit("task:cancelled", "task_1", "cancelled");
        fx.wait_state(&id, CampaignState::Failed).await;
        wait!(!fx.messages.borrow().is_empty() && fx.last_message().contains("was cancelled"));
        let after = fx.get(&id);
        assert_eq!(fx.submitted(), 1);
        assert_eq!(after.auto_revive_at, None);
        assert!(last_error(&fx, &id).contains("NOT DELIVERED"));
    });
}

#[test]
fn an_executor_cancellation_is_not_a_persons_stop_order() {
    case(async |fx| {
        let id = started(&fx).await;
        fx.tasks().cancel_task("task_1", None);
        fx.tasks().emit("task:cancelled", "task_1", "cancelled");
        sleep(250.0).await;
        assert!(!last_error(&fx, &id).contains("was cancelled"));
        assert!(!fx.messages_text(" ").contains("the campaign stops here"));
    });
}

#[test]
fn the_campaigns_own_supersession_is_not_a_stop_order() {
    case(async |fx| {
        let id = started(&fx).await;
        fx.tasks().cancel_task("task_1", SUPERSEDED);
        fx.tasks().emit("task:cancelled", "task_1", "cancelled");
        sleep(200.0).await;
        assert!(!last_error(&fx, &id).contains("was cancelled"));
        assert!(!fx.messages_text(" ").contains("the campaign stops here"));
    });
}

#[test]
fn a_revival_after_a_deliberate_stop_starts_a_new_lineage() {
    case(async |fx| {
        let id = started(&fx).await;
        fx.tasks().cancel_task("task_1", USER);
        let mut stopped = fx.get(&id);
        stopped.campaign.state = CampaignState::Failed;
        stopped.campaign.milestones[0].evidence.task_id = Some("task_1".into());
        fx.save(&stopped);

        assert!(
            fx.manager()
                .try_handle_revive("cli-local", &js("kampanya devam"), None, None)
                .await
                .unwrap()
        );
        wait!(fx.submitted() > 1);
        wait!(fx.task_of(&id, 0).as_deref() != Some("task_1"));
        let new_task = fx.task_of(&id, 0).unwrap();
        assert_eq!(fx.tasks().parent_of(&new_task), None);
    });
}

#[test]
fn a_busy_project_postpones_the_appointment_instead_of_losing_it() {
    case(async |fx| {
        let id = started(&fx).await;
        let mut busy = fx.get(&id);
        busy.campaign.state = CampaignState::Failed;
        let due = now() - 1_000.0;
        busy.campaign.auto_revive_at = Some(due);
        fx.save(&busy);
        let other = fx.start_gdd_in("cli-other", "# Other GDD", Some("docs/Game_GDD.md"));
        assert_ne!(other.with(|c| c.id.clone()), id);

        fx.manager().schedule_auto_revive(&id, 10.0, Some(due));
        sleep(200.0).await;

        let after = fx.get(&id);
        assert!(after.auto_revive_at.unwrap() > now());
        assert_eq!(after.state, CampaignState::Failed);
    });
}

#[test]
fn an_older_revival_timer_cannot_fire_a_newer_appointment_early() {
    case(async |fx| {
        let id = started(&fx).await;
        let mut parked = fx.get(&id);
        parked.campaign.state = CampaignState::Failed;
        let first = now() + 5_000.0;
        parked.campaign.auto_revive_at = Some(first);
        fx.save(&parked);
        fx.manager().schedule_auto_revive(&id, 10.0, Some(first));
        let mut reparked = fx.get(&id);
        let second = now() + 60_000.0;
        reparked.campaign.auto_revive_at = Some(second);
        fx.save(&reparked);

        sleep(200.0).await;
        assert_eq!(fx.submitted(), 1);
        assert_eq!(fx.get(&id).auto_revive_at, Some(second));
    });
}

#[test]
fn a_cancel_during_the_revival_pause_cancels_the_revival() {
    case(async |fx| {
        let id = started(&fx).await;
        let mut parked = fx.get(&id);
        parked.campaign.state = CampaignState::Failed;
        parked.campaign.auto_revive_at = Some(now() + 10_000.0);
        parked.campaign.milestones[0].evidence.task_id = Some("task_1".into());
        fx.save(&parked);
        fx.tasks().cancel_task("task_1", USER);

        let before = fx.submitted();
        fx.manager().schedule_auto_revive(&id, 10.0, None);
        wait!(fx.get(&id).auto_revive_at.is_none());
        sleep(200.0).await;
        assert_eq!(fx.submitted(), before);
        assert!(last_error(&fx, &id).contains("cancelled while its retry was pending"));
    });
}

#[test]
fn a_recorded_stop_blocks_the_next_submission_and_delivery() {
    case(async |fx| {
        let id = started(&fx).await;
        let mut stored = fx.get(&id);
        stored.campaign.stop_requested_at = Some(now());
        fx.save(&stored);
        let before = fx.submitted();

        fx.manager()
            .submit_current_milestone(&CampaignCell::new(fx.get(&id)), None)
            .unwrap();
        assert_eq!(fx.submitted(), before);

        let mut staged = fx.get(&id);
        let mut first = staged.milestones[0].clone();
        first.status = MilestoneStatus::Green;
        let mut last = milestone(
            "mlast",
            "Final delivery proofs",
            "prove it",
            MilestoneStatus::Running,
            0.0,
        );
        last.evidence.task_id = Some("task_p12".into());
        staged.campaign.milestones = vec![first, last];
        staged.campaign.current_milestone = 1.0;
        staged.campaign.state = CampaignState::Executing;
        staged.campaign.stop_requested_at = Some(now());
        fx.save(&staged);
        fx.settle_task("green, shipping", "task_p12");
        sleep(250.0).await;

        assert_ne!(fx.state(&id), CampaignState::Done);
    });
}

#[test]
fn a_stop_queued_against_an_old_generation_does_not_fail_the_revived_campaign() {
    case(async |fx| {
        let id = started(&fx).await;
        let task = fx.task_of(&id, 0).unwrap();

        fx.tasks().cancel_task(&task, USER);
        fx.tasks().emit("task:cancelled", &task, "");
        fx.wait_state(&id, CampaignState::Failed).await;
        assert!(fx.get(&id).stop_requested_at.unwrap() > 0.0);

        fx.manager()
            .try_handle_revive("cli-local", &js("kampanya devam"), None, None)
            .await
            .unwrap();
        wait!(fx.state(&id) != CampaignState::Failed);
        let revived = fx.get(&id);
        assert!(revived.stop_generation.unwrap_or(0.0) > 0.0);
        assert_eq!(revived.stop_requested_at, None);

        fx.tasks().emit("task:cancelled", &task, "");
        sleep(120.0).await;
        assert_ne!(fx.state(&id), CampaignState::Failed);
    });
}

#[test]
fn a_siblings_cancellation_event_reaches_the_campaign() {
    case(async |fx| {
        let id = started(&fx).await;
        let root = fx.task_of(&id, 0).unwrap();
        let tasks = fx.tasks();
        let sibling_a = tasks.submit_retry("cli-local", "retry A", &root);
        let sibling_b = tasks.submit_retry("cli-local", "retry B", &root);
        set_task(&fx, &id, &sibling_b);
        tasks.cancel_task(&sibling_a, USER);
        tasks.emit("task:cancelled", &sibling_a, "");

        fx.wait_state(&id, CampaignState::Failed).await;
        assert!(last_error(&fx, &id).contains("cancelled"));
    });
}

#[test]
fn a_stop_on_a_sibling_retry_stops_the_campaign_too() {
    case(async |fx| {
        let id = started(&fx).await;
        let root = fx.task_of(&id, 0).unwrap();
        let tasks = fx.tasks();
        let sibling_a = tasks.submit_retry("cli-local", "retry A", &root);
        let sibling_b = tasks.submit_retry("cli-local", "retry B", &root);
        tasks.cancel_task(&sibling_a, USER);
        set_task(&fx, &id, &sibling_b);

        assert!(fx.manager().lineage_was_cancelled_on_purpose(&sibling_b));
    });
}
