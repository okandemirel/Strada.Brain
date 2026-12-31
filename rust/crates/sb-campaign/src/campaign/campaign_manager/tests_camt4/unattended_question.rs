//! `src/campaign/campaign-unattended-question.test.ts`: a campaign sprint that stopped on a
//! question has nobody to answer it, so the resubmitted attempt is told to decide for itself.

use sb_contracts::tasks::types::TaskStatus;
use sb_tasks::tasks::pending_question::{CAMPAIGN_QUESTION_NOTICE, QUESTION_NOTICE};

use super::super::commands::CampaignContext;
use super::{CampaignManager, Rig, js, plan, run_test, wait_for, write};

/// The first and the second prompt, the first sprint's task having blocked with `result`.
async fn prompts_after_blocking(result: &str) -> (String, String) {
    let rig = Rig::new("");
    write(rig.path("docs/Orchard_GDD.md"), "# Orchard GDD");
    rig.planner
        .ladder
        .borrow_mut()
        .ladder
        .milestones
        .push(plan("A", "build"));
    let mut options = rig.options();
    options.retry_adoption_grace_ms = Some(5.0);
    let manager = CampaignManager::new(options);
    manager.attach_events();
    let ctx = CampaignContext {
        chat_id: "c".into(),
        channel_type: "web".into(),
        user_id: "u".into(),
        conversation_id: None,
    };
    manager
        .start_from_gdd(&ctx, &js("# GDD"), Some("docs/Orchard_GDD.md"))
        .unwrap();
    let tasks = rig.tasks.clone();
    wait_for("the sprint", || tasks.submitted() == 1).await;
    tasks.mark_terminal("task_1", TaskStatus::Blocked);
    tasks.set_result("task_1", result);
    tasks.emit("task:blocked", "task_1", result);
    wait_for("the resubmit", || tasks.submitted() == 2).await;
    let prompts = (tasks.prompt(0), tasks.prompt(1));
    manager.dispose().unwrap().await;
    prompts
}

#[test]
fn is_told_that_nobody_will_answer() {
    for notice in [CAMPAIGN_QUESTION_NOTICE, QUESTION_NOTICE] {
        run_test(async move {
            let result = format!("Seeds or seasons?\n\n{notice}");
            let (first, second) = prompts_after_blocking(&result).await;

            assert!(!first.contains("UNATTENDED RUN"));
            assert!(second.contains("UNATTENDED RUN"));
        });
    }
}

#[test]
fn an_ordinary_block_is_not() {
    run_test(async {
        let (_, second) = prompts_after_blocking("compile failed with 3 errors").await;

        assert!(!second.contains("UNATTENDED RUN"));
    });
}
