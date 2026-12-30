//! `src/tasks/task-manager.test.ts`, over real stores.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{MessageContent, UserContent};
use sb_contracts::channels::channel_messages_interface::{Attachment, AttachmentType};
use sb_contracts::daemon::daemon_types::TaskOrigin;
use sb_contracts::tasks::orchestrator_contract::IOrchestrator;
use sb_contracts::tasks::types::{
    Task, TaskCancelReason, TaskProgressKind, TaskProgressSignal, TaskProgressUpdate, TaskStatus,
    TaskWorkspacePolicy,
};
use sb_contracts::traits::{TaskControl, TaskListener};
use sb_contracts::types::index::ImageSource;
use sb_records::checkpoint_store::{Checkpoint, CheckpointStage};
use sb_rt::{date_now, sleep};
use sb_tasks::tasks::task_manager::{SubmitOptions, TaskEvent, TaskManager};
use sb_values::tasks::interruption::{SYSTEM_INTERRUPTION_MARKER, system_interrupted};

use support::{Executor, Stores, column, goal_tree, js, run, string, task};

const DAY_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;

struct NoOrchestrator;

impl IOrchestrator for NoOrchestrator {
    fn create_agent_core_port(&self) -> Result<Rc<dyn std::any::Any>, AppError> {
        Err(AppError::new("no port"))
    }
    fn get_agent_core_clock(&self) -> Result<Rc<dyn std::any::Any>, AppError> {
        Err(AppError::new("no clock"))
    }
}

fn with_status(id: &str, status: TaskStatus) -> Task {
    Task { status, ..task(id) }
}

/// Every event of this name: the task id and the text it carries.
fn heard(manager: &TaskManager, event: &'static str) -> Rc<RefCell<Vec<(String, String)>>> {
    let seen: Rc<RefCell<Vec<(String, String)>>> = Rc::default();
    let into = seen.clone();
    manager.on(event, move |e| {
        let said = match e {
            TaskEvent::Completed { result, .. } | TaskEvent::Blocked { result, .. } => {
                result.to_string()
            }
            TaskEvent::Failed { error, .. } => error.to_string(),
            _ => String::new(),
        };
        into.borrow_mut().push((e.task_id().to_owned(), said));
        Ok(())
    });
    seen
}

fn submit(manager: &TaskManager, prompt: &str, options: SubmitOptions) -> Task {
    manager
        .submit("chat-1", "cli", &js(prompt), options)
        .unwrap()
}

fn last_enqueued(executor: &Executor) -> Task {
    executor.enqueued.borrow().last().unwrap().clone()
}

#[test]
fn fails_active_tasks_during_shutdown_cleanup() {
    run(async {
        let stores = Stores::new();
        stores.save(&task("task_test123"));
        let (manager, _) = stores.manager();
        let failed = heard(&manager, "task:failed");

        manager
            .fail_active_tasks_on_shutdown(Some(&js("Shutdown cleanup.")))
            .unwrap();

        let row = stores.load("task_test123");
        assert_eq!(row.status, TaskStatus::Blocked);
        assert_eq!(
            string(row.result.as_ref()),
            format!("{SYSTEM_INTERRUPTION_MARKER} Shutdown cleanup.")
        );
        assert!(system_interrupted(row.result.as_ref()));
        assert!(failed.borrow().is_empty());
    });
}

#[test]
fn aborts_tracked_controllers_while_failing_active_tasks_on_shutdown() {
    run(async {
        let stores = Stores::new();
        let (manager, executor) = stores.manager();
        submit(&manager, "do the thing", SubmitOptions::default());

        manager.fail_active_tasks_on_shutdown(None).unwrap();

        assert_eq!(executor.aborts.get(), 1);
    });
}

#[test]
fn does_not_overwrite_terminal_task_status_during_shutdown_races() {
    run(async {
        let stores = Stores::new();
        stores.save(&with_status("task_test123", TaskStatus::Failed));
        stores.watch_writes();
        let (manager, _) = stores.manager();

        manager
            .update_status("task_test123", TaskStatus::Executing)
            .unwrap();

        assert!(stores.writes().is_empty());
        assert_eq!(stores.load("task_test123").status, TaskStatus::Failed);
    });
}

#[test]
fn strips_provider_reasoning_artifacts_before_completing_a_task() {
    run(async {
        let stores = Stores::new();
        stores.save(&task("task_reasoning123"));
        let (manager, _) = stores.manager();
        let completed = heard(&manager, "task:completed");

        manager
            .complete(
                "task_reasoning123",
                &js("<reasoning>\ninternal\n</reasoning>\n\nVisible answer."),
            )
            .unwrap();

        let row = stores.load("task_reasoning123");
        assert_eq!(string(row.result.as_ref()), "Visible answer.");
        assert_eq!(
            *completed.borrow(),
            [("task_reasoning123".to_owned(), "Visible answer.".to_owned())]
        );
    });
}

#[test]
fn counts_only_foreground_tasks_when_agent_core_asks_for_active_user_work() {
    run(async {
        let stores = Stores::new();
        for (id, chat, channel) in [
            ("task_user123", "cli-local", "cli"),
            ("task_goal123", "chat-2", "goal"),
            ("task_daemon123", "daemon", "daemon"),
            ("task_agent123", "agent-core", "daemon"),
        ] {
            stores.save(&Task {
                chat_id: chat.to_owned(),
                channel_type: channel.to_owned(),
                ..task(id)
            });
        }
        let (manager, _) = stores.manager();
        let excluded = ["cli-local".to_owned()];

        assert_eq!(manager.count_active_foreground_tasks(&excluded).unwrap(), 1);
        assert!(manager.has_active_foreground_tasks(&excluded).unwrap());
    });
}

#[test]
fn does_not_count_parked_tasks_paused_waiting_for_input_as_active_foreground_work() {
    run(async {
        let stores = Stores::new();
        stores.save(&with_status("task_paused", TaskStatus::Paused));
        stores.save(&with_status("task_waiting", TaskStatus::WaitingForInput));
        let (manager, _) = stores.manager();

        assert_eq!(manager.count_active_foreground_tasks(&[]).unwrap(), 0);
        assert!(!manager.has_active_foreground_tasks(&[]).unwrap());
    });
}

#[test]
fn counts_foreground_work_without_loading_progress_history_and_prunes_history_at_boot() {
    run(async {
        // With the progress table gone, only a read that leaves progress alone still works.
        let stores = Stores::new();
        stores.save(&task("task_live"));
        let (manager, _) = stores.manager();
        stores.sql("tasks.db", "DROP TABLE task_progress");
        assert_eq!(manager.count_active_foreground_tasks(&[]).unwrap(), 1);
        assert!(manager.list_all_active_tasks().is_err());

        let stores = Stores::new();
        let old = date_now() - 31.0 * DAY_MS;
        stores.save(&Task {
            created_at: old,
            updated_at: old,
            completed_at: Some(old),
            ..with_status("task_old", TaskStatus::Completed)
        });
        let (manager, _) = stores.manager();
        manager.recover_on_startup().unwrap();
        assert!(manager.get_status("task_old").unwrap().is_none());
    });
}

#[test]
fn prunes_stale_executing_paused_goal_trees_at_boot_keeping_retained_roots() {
    run(async {
        let stores = Stores::new();
        let goals = stores.goals();
        let now = date_now();
        // Trees last changed this many days ago; the bound is 90, taken a few seconds each way.
        let past = 90.0 + 5_000.0 / DAY_MS;
        let within = 90.0 - 5_000.0 / DAY_MS;
        for (root, status, days) in [
            ("goal_campaign", "executing", 200.0),
            ("goal_recent_task", "paused", 100.0),
            ("goal_old_task", "paused", 100.0),
            ("goal_nobody", "executing", past),
            ("goal_young", "executing", within),
        ] {
            goals
                .upsert_tree(&goal_tree(root, false), Some(status))
                .unwrap();
            let at = now - days * DAY_MS;
            stores.sql(
                "goals.db",
                &format!(
                    "UPDATE goal_trees SET updated_at = {at} WHERE root_id = '{root}'; \
                     UPDATE goal_nodes SET updated_at = {at} WHERE root_id = '{root}'"
                ),
            );
        }
        for (id, root, campaign, days) in [
            ("task_campaign", "goal_campaign", Some("camp_1"), 200.0),
            ("task_recent", "goal_recent_task", None, within),
            ("task_older", "goal_old_task", None, past),
        ] {
            let at = now - days * DAY_MS;
            stores.save(&Task {
                goal_root_id: Some(root.to_owned()),
                campaign_id: campaign.map(str::to_owned),
                created_at: at,
                updated_at: at,
                ..with_status(id, TaskStatus::Paused)
            });
        }
        let (manager, _) = stores.manager_with(&goals);

        manager.recover_on_startup().unwrap();

        let kept = |root: &str| goals.get_tree(root).unwrap().is_some();
        assert!(kept("goal_campaign"));
        assert!(kept("goal_recent_task"));
        assert!(!kept("goal_old_task"));
        assert!(!kept("goal_nobody"));
        assert!(kept("goal_young"));
    });
}

#[test]
fn stores_the_user_facing_summary_when_structured_progress_is_provided() {
    run(async {
        let stores = Stores::new();
        stores.save(&task("task_progress123"));
        let (manager, _) = stores.manager();
        let summary = "Aşama: doğrulama. Son aksiyon: son değişiklikleri build ve kalite kontrollerine soktum. Sıradaki adım: çıkan sinyalleri teyit edip sonucu paylaşacağım.";

        manager
            .add_progress(
                "task_progress123",
                &TaskProgressUpdate::Signal(TaskProgressSignal {
                    kind: TaskProgressKind::parse("verification").unwrap(),
                    message: js("Verification required before completion"),
                    user_summary: Some(js(summary)),
                    reason: None,
                    files: None,
                    tool_names: None,
                    delegation_type: None,
                }),
            )
            .unwrap();

        let progress = stores.load("task_progress123").progress;
        assert_eq!(progress.len(), 1);
        assert_eq!(progress[0].message.to_string(), summary);
    });
}

#[test]
fn a_retry_keeps_serving_the_same_campaign_so_its_spend_is_still_attributed_round_11_4() {
    run(async {
        let stores = Stores::new();
        let (manager, _) = stores.manager();

        let first = submit(
            &manager,
            "a campaign milestone",
            SubmitOptions {
                campaign_id: Some("camp_7".to_owned()),
                ..SubmitOptions::default()
            },
        );
        assert_eq!(
            stores.load(&first.id).campaign_id.as_deref(),
            Some("camp_7")
        );
        manager
            .block(&first.id, &js("Transient failure — provider blink."))
            .unwrap();
        let retry = manager.retry_task(&first.id).unwrap().unwrap();

        assert_eq!(retry.campaign_id.as_deref(), Some("camp_7"));
        assert_eq!(
            stores.load(&retry.id).campaign_id.as_deref(),
            Some("camp_7")
        );
    });
}

#[test]
fn creates_a_new_retry_attempt_for_a_failed_standalone_task() {
    run(async {
        let stores = Stores::new();
        stores.save(&Task {
            error: Some(js("Build failed")),
            ..with_status("task_failed123", TaskStatus::Failed)
        });
        let (manager, executor) = stores.manager();

        let next = manager.retry_task("task_failed123").unwrap().unwrap();

        assert_eq!(next.parent_id.as_deref(), Some("task_failed123"));
        assert_eq!(next.status, TaskStatus::Pending);
        assert!(
            next.prompt
                .to_string()
                .contains("Previous background execution failed or stalled")
        );
        assert_eq!(
            stores.load(&next.id).parent_id.as_deref(),
            Some("task_failed123")
        );
        assert_eq!(executor.enqueued.borrow().len(), 1);
    });
}

#[test]
fn does_not_let_an_enqueue_overflow_throw_escape_submit() {
    run(async {
        let stores = Stores::new();
        let (manager, executor) = stores.manager();
        *executor.on_enqueue.borrow_mut() = Some(Box::new(|_| {
            Err(AppError::new("Task queue full (max 100). Try again later."))
        }));

        let result = manager.submit(
            "chat-1",
            "cli",
            &js("do the thing"),
            SubmitOptions::default(),
        );

        let submitted = result.unwrap();
        assert_eq!(executor.enqueued.borrow().len(), 1);
        // The rejected task's controller is gone: cancelling it aborts nothing.
        assert!(manager.cancel(&submitted.id, None).unwrap());
        assert_eq!(executor.aborts.get(), 0);
    });
}

#[test]
fn releases_the_conversation_lock_when_cancelling_a_paused_task() {
    run(async {
        let stores = Stores::new();
        stores.save(&Task {
            chat_id: "chat-x".to_owned(),
            ..with_status("task_paused1", TaskStatus::Paused)
        });
        let (manager, executor) = stores.manager();

        assert!(manager.cancel("task_paused1", None).unwrap());

        assert_eq!(executor.resumed.borrow().len(), 1);
        let row = stores.load("task_paused1");
        assert_eq!(row.status, TaskStatus::Cancelled);
        assert_eq!(row.cancel_reason, None);
    });
}

fn cancelled(id: &str, reason: Option<TaskCancelReason>) -> Task {
    Task {
        chat_id: "chat-x".to_owned(),
        cancel_reason: reason,
        ..with_status(id, TaskStatus::Cancelled)
    }
}

#[test]
fn a_deliberate_cancel_of_a_terminal_row_emits_the_stop_and_an_unmarked_row_can_be_upgraded_codex_2026_09_11_l_1_l_6()
 {
    run(async {
        let stores = Stores::new();
        stores.save(&cancelled("task_sup2", Some(TaskCancelReason::Superseded)));
        let (manager, _) = stores.manager();
        let stops = heard(&manager, "task:cancelled");

        assert!(
            manager
                .cancel("task_sup2", Some(TaskCancelReason::User))
                .unwrap()
        );
        assert_eq!(*stops.borrow(), [("task_sup2".to_owned(), String::new())]);

        let legacy = Stores::new();
        legacy.save(&cancelled("task_legacy", None));
        let (manager, _) = legacy.manager();
        let stops = heard(&manager, "task:cancelled");

        assert!(
            manager
                .cancel("task_legacy", Some(TaskCancelReason::User))
                .unwrap()
        );
        assert_eq!(
            legacy.load("task_legacy").cancel_reason,
            Some(TaskCancelReason::User)
        );
        assert_eq!(*stops.borrow(), [("task_legacy".to_owned(), String::new())]);

        // An automatic retirement of an unmarked row changes nothing.
        legacy.save(&cancelled("task_legacy2", None));
        legacy.watch_writes();
        assert!(
            !manager
                .cancel("task_legacy2", Some(TaskCancelReason::Superseded))
                .unwrap()
        );
        assert!(
            !manager
                .cancel("task_legacy", Some(TaskCancelReason::Superseded))
                .unwrap()
        );
        assert!(legacy.writes().is_empty());
    });
}

#[test]
fn a_deliberate_cancel_withdraws_a_supersession_and_leaves_other_terminal_rows_alone_codex_2026_09_11_j_3()
 {
    run(async {
        let stores = Stores::new();
        stores.save(&cancelled("task_sup", Some(TaskCancelReason::Superseded)));
        let (manager, _) = stores.manager();
        assert!(
            manager
                .cancel("task_sup", Some(TaskCancelReason::User))
                .unwrap()
        );
        assert_eq!(
            stores.load("task_sup").cancel_reason,
            Some(TaskCancelReason::User)
        );

        // The row is superseded again, as the original's stub still answers.
        stores.sql(
            "tasks.db",
            "UPDATE tasks SET cancel_reason = 'superseded' WHERE id = 'task_sup'",
        );
        stores.watch_writes();
        assert!(
            !manager
                .cancel("task_sup", Some(TaskCancelReason::Superseded))
                .unwrap()
        );
        assert!(!manager.cancel("task_sup", None).unwrap());
        assert!(stores.writes().is_empty());

        stores.save(&Task {
            chat_id: "chat-x".to_owned(),
            ..with_status("task_done", TaskStatus::Completed)
        });
        assert!(!manager.cancel("task_done", None).unwrap());
        assert!(stores.writes().is_empty());
    });
}

#[test]
fn creates_a_goal_retry_attempt_that_preserves_completed_checkpoints() {
    run(async {
        let stores = Stores::new();
        let goals = stores.goals();
        goals
            .upsert_tree(&goal_tree("goal_root", true), None)
            .unwrap();
        stores.save(&Task {
            goal_root_id: Some("goal_root".to_owned()),
            prompt: js("Repair the pipeline"),
            ..with_status("task_goal123", TaskStatus::Failed)
        });
        let (manager, executor) = stores.manager_with(&goals);

        let next = manager
            .retry_goal_root("goal_root", Some("goal_failed"))
            .unwrap()
            .unwrap();

        let tree = next.goal_tree.as_ref().unwrap();
        let status = |id: &str| {
            tree.nodes
                .iter()
                .find(|(key, _)| key.as_str() == id)
                .map(|(_, node)| node.status.as_str())
        };
        assert_eq!(status("goal_failed"), Some("pending"));
        assert_eq!(status("goal_pending"), Some("pending"));
        assert_eq!(next.parent_id.as_deref(), Some("task_goal123"));
        assert_eq!(next.goal_root_id.as_deref(), Some("goal_root"));
        assert_eq!(next.force_shared_planning, Some(true));
        assert_eq!(executor.enqueued.borrow().len(), 1);
    });
}

#[test]
fn marks_user_tasks_blocked_on_startup_recovery_so_they_can_be_resumed() {
    run(async {
        let stores = Stores::new();
        let goals = stores.goals();
        goals
            .upsert_tree(&goal_tree("goal_root", false), Some("executing"))
            .unwrap();
        stores.save(&Task {
            origin: Some(TaskOrigin::User),
            goal_root_id: Some("goal_root".to_owned()),
            ..task("task_resume123")
        });
        let (manager, _) = stores.manager_with(&goals);
        let paused = heard(&manager, "task:paused");

        manager.recover_on_startup().unwrap();

        let row = stores.load("task_resume123");
        assert_eq!(row.status, TaskStatus::Paused);
        assert!(string(row.error.as_ref()).contains("Resume is available"));
        assert_eq!(
            goals.get_tree_status("goal_root").unwrap(),
            Some(js("paused"))
        );
        assert!(!paused.borrow().is_empty());
    });
}

#[test]
fn replays_the_nearest_non_replay_ancestors_prompt_not_the_stale_lineage_roots() {
    run(async {
        let stores = Stores::new();
        let row = |id: &str, parent: Option<&str>, prompt: &str| Task {
            parent_id: parent.map(str::to_owned),
            prompt: js(prompt),
            ..with_status(id, TaskStatus::Failed)
        };
        stores.save(&row("task_A", None, "OLD ROOT PROMPT (no gate)"));
        stores.save(&row(
            "task_B",
            Some("task_A"),
            "FRESH PROMPT [DELIVERY GATE — latest measurement]",
        ));
        stores.save(&row(
            "task_C",
            Some("task_B"),
            "Previous background execution was interrupted. Resume from the strongest checkpoint.\n\nOriginal request: OLD ROOT PROMPT (no gate)",
        ));
        let (manager, executor) = stores.manager();

        manager.retry_task("task_C").unwrap();

        assert_eq!(executor.enqueued.borrow().len(), 1);
        let prompt = last_enqueued(&executor).prompt.to_string();
        assert!(
            prompt.contains("Original request: FRESH PROMPT [DELIVERY GATE — latest measurement]")
        );
        assert!(!prompt.contains("OLD ROOT PROMPT"));

        manager.retry_task("task_B").unwrap();
        assert_eq!(executor.enqueued.borrow().len(), 2);
        assert!(
            last_enqueued(&executor)
                .prompt
                .to_string()
                .contains("Original request: FRESH PROMPT")
        );
    });
}

#[test]
fn leaves_a_task_submitted_by_this_process_alone_it_is_live_not_interrupted() {
    run(async {
        let stores = Stores::new();
        stores.save(&Task {
            origin: Some(TaskOrigin::User),
            created_at: date_now() - 60_000.0,
            ..task("task_old")
        });
        let (manager, _) = stores.manager();
        let live = submit(
            &manager,
            "attempt 2, delivery gate attached",
            SubmitOptions::default(),
        );
        manager
            .update_status(&live.id, TaskStatus::Executing)
            .unwrap();
        stores.watch_writes();

        manager.recover_on_startup().unwrap();

        assert!(!stores.writes().contains(&live.id));
        assert_eq!(stores.load(&live.id).status, TaskStatus::Executing);
        assert_eq!(stores.load("task_old").status, TaskStatus::Paused);
    });
}

#[test]
fn recovers_a_dead_processs_task_stamped_ahead_of_this_boots_clock_tasks_supervisor_5() {
    run(async {
        let stores = Stores::new();
        stores.save(&Task {
            origin: Some(TaskOrigin::User),
            created_at: date_now() + 5.0 * 60_000.0,
            ..task("task_orphan")
        });
        let (manager, _) = stores.manager();

        manager.recover_on_startup().unwrap();

        let row = stores.load("task_orphan");
        assert!(string(row.error.as_ref()).contains("system restart"));
        assert_eq!(row.status, TaskStatus::Paused);
    });
}

#[test]
fn leaves_a_recovered_user_task_paused_not_failed_update_error_must_not_clobber_paused() {
    run(async {
        let stores = Stores::new();
        stores.save(&Task {
            origin: Some(TaskOrigin::User),
            ..task("task_order123")
        });
        let (manager, _) = stores.manager();

        manager.recover_on_startup().unwrap();

        let row = stores.load("task_order123");
        assert_eq!(row.status, TaskStatus::Paused);
        assert!(system_interrupted(row.error.as_ref()));
    });
}

#[test]
fn a_daemon_task_interrupted_by_a_restart_is_failed_with_the_system_marker() {
    run(async {
        let stores = Stores::new();
        stores.save(&Task {
            origin: Some(TaskOrigin::Daemon),
            ..task("task_daemon1")
        });
        let (manager, _) = stores.manager();

        manager.recover_on_startup().unwrap();

        let row = stores.load("task_daemon1");
        assert_eq!(row.status, TaskStatus::Failed);
        assert!(system_interrupted(row.error.as_ref()));
        assert!(string(row.error.as_ref()).contains("system restart"));
    });
}

#[test]
fn a_replay_keeps_the_live_orchestrator_and_workspace_policy_the_task_was_submitted_with() {
    run(async {
        let stores = Stores::new();
        let (manager, executor) = stores.manager();
        let agent: Rc<dyn IOrchestrator> = Rc::new(NoOrchestrator);

        let first = submit(
            &manager,
            "an agent's own overnight mission",
            SubmitOptions {
                orchestrator: Some(agent.clone()),
                workspace_policy: Some(TaskWorkspacePolicy::None),
                ..SubmitOptions::default()
            },
        );
        assert!(stores.load(&first.id).orchestrator.is_none());

        manager
            .block(&first.id, &js("Transient failure — provider blink."))
            .unwrap();
        let retry = manager.retry_task(&first.id).unwrap().unwrap();

        let enqueued = executor.enqueued.borrow()[1].clone();
        assert_eq!(enqueued.id, retry.id);
        assert!(Rc::ptr_eq(enqueued.orchestrator.as_ref().unwrap(), &agent));
        assert_eq!(enqueued.workspace_policy, Some(TaskWorkspacePolicy::None));
        assert_eq!(
            stores.load(&retry.id).workspace_policy,
            Some(TaskWorkspacePolicy::None)
        );
    });
}

#[test]
fn a_replay_keeps_the_rich_input_fields_the_task_was_submitted_with_attachments_user_content_force_shared_planning()
 {
    run(async {
        let stores = Stores::new();
        let (manager, executor) = stores.manager();
        let attachments = vec![Attachment {
            r#type: AttachmentType::Image,
            name: "layout.png".to_owned(),
            url: None,
            data: Some(b"png-bytes".to_vec()),
            mime_type: Some("image/png".to_owned()),
            size: Some(9.0),
        }];
        let content = UserContent::Blocks(vec![
            MessageContent::Text {
                text: js("match this layout"),
            },
            MessageContent::Image {
                source: ImageSource::Base64 {
                    media_type: "image/png".to_owned(),
                    data: "cG5n".to_owned(),
                },
            },
        ]);

        let first = submit(
            &manager,
            "match the attached layout",
            SubmitOptions {
                attachments: Some(attachments),
                user_content: Some(content.clone()),
                force_shared_planning: Some(true),
                ..SubmitOptions::default()
            },
        );
        manager
            .block(&first.id, &js("Transient failure — provider blink."))
            .unwrap();
        let retry = manager.retry_task(&first.id).unwrap().unwrap();

        let enqueued = executor.enqueued.borrow()[1].clone();
        assert_eq!(enqueued.id, retry.id);
        let carried = enqueued.attachments.as_ref().unwrap();
        assert_eq!(carried.len(), 1);
        assert_eq!(carried[0].name, "layout.png");
        assert_eq!(carried[0].mime_type.as_deref(), Some("image/png"));
        assert_eq!(carried[0].data.as_deref(), Some(&b"png-bytes"[..]));
        assert_eq!(enqueued.user_content, Some(content));
        assert_eq!(enqueued.force_shared_planning, Some(true));
        let row = stores.load(&retry.id);
        assert_eq!(row.force_shared_planning, Some(true));
        assert_eq!(row.attachments.map(|a| a.len()), Some(1));
    });
}

#[test]
fn a_paused_rich_input_task_keeps_force_shared_planning_across_resume_too() {
    run(async {
        let stores = Stores::new();
        let (manager, executor) = stores.manager();

        let first = submit(
            &manager,
            "match the attached layout",
            SubmitOptions {
                force_shared_planning: Some(true),
                ..SubmitOptions::default()
            },
        );
        manager
            .update_status(&first.id, TaskStatus::Executing)
            .unwrap();
        assert!(manager.pause_task(&first.id).unwrap());
        let resumed = manager.resume_task(&first.id).unwrap().unwrap();

        let enqueued = executor.enqueued.borrow()[1].clone();
        assert_eq!(enqueued.id, resumed.id);
        assert_eq!(enqueued.force_shared_planning, Some(true));
    });
}

#[test]
fn resumes_a_paused_goal_root_and_refuses_one_that_is_still_running_or_done() {
    run(async {
        let row = |status| Task {
            goal_root_id: Some("goal_root".to_owned()),
            chat_id: "chat-x".to_owned(),
            prompt: js("Mission: finish the thing"),
            ..with_status("task_p", status)
        };
        let stores = Stores::new();
        stores.save(&row(TaskStatus::Paused));
        let (manager, _) = stores.manager();
        assert!(manager.resume_goal_root("goal_root").unwrap().is_some());

        for status in [
            TaskStatus::Executing,
            TaskStatus::Planning,
            TaskStatus::Pending,
            TaskStatus::Completed,
        ] {
            let stores = Stores::new();
            stores.save(&row(status));
            let (manager, _) = stores.manager();
            assert!(
                manager.resume_goal_root("goal_root").unwrap().is_none(),
                "{}",
                status.as_str()
            );
        }
    });
}

#[test]
fn delivers_the_terminal_event_to_every_subscriber() {
    run(async {
        let stores = Stores::new();
        stores.save(&task("task_l"));
        stores.save(&task("task_l2"));
        let (manager, _) = stores.manager();
        let seen: Rc<RefCell<Vec<&str>>> = Rc::default();
        manager.on("task:completed", |_| {
            Err(AppError::new("the campaign handler blew up"))
        });
        let into = seen.clone();
        manager.on("task:completed", move |_| {
            into.borrow_mut().push("second");
            Ok(())
        });
        let into = seen.clone();
        manager.once("task:completed", move |_| {
            into.borrow_mut().push("once");
            Ok(())
        });

        manager.complete("task_l", &js("done")).unwrap();
        assert_eq!(*seen.borrow(), ["second", "once"]);

        seen.borrow_mut().clear();
        manager.complete("task_l2", &js("done again")).unwrap();
        assert_eq!(*seen.borrow(), ["second"]);
    });
}

#[test]
fn stores_and_emits_a_long_final_answer_whole_with_secrets_redacted_sec_3() {
    run(async {
        let stores = Stores::new();
        stores.save(&task("task_long"));
        let (manager, _) = stores.manager();
        let key = [
            "sk-proj-",
            "abc123DEF456ghi789JKL012mno345PQR678stu901VWX234",
        ]
        .concat();
        let passed = "All tests pass.\n".repeat(1000);
        let answer = format!("{passed}key was {key}");
        let completed = heard(&manager, "task:completed");

        manager.complete("task_long", &js(&answer)).unwrap();

        let stored = string(stores.load("task_long").result.as_ref());
        assert!(stored.starts_with(&passed));
        assert!(!stored.contains(&key));
        assert!(!stored.contains("(truncated)"));
        assert_eq!(completed.borrow()[0].1, stored);
    });
}

#[test]
fn does_the_same_for_a_failure() {
    run(async {
        let stores = Stores::new();
        stores.save(&task("task_f"));
        let (manager, _) = stores.manager();
        let seen = Rc::new(Cell::new(0));
        manager.on("task:failed", |_| Err(AppError::new("boom")));
        let into = seen.clone();
        manager.on("task:failed", move |_| {
            into.set(into.get() + 1);
            Ok(())
        });

        manager.fail("task_f", &js("it broke")).unwrap();

        assert_eq!(seen.get(), 1);
    });
}

#[test]
fn does_not_overwrite_a_cancel_and_does_not_complete_twice() {
    run(async {
        let stores = Stores::new();
        stores.save(&with_status("task_c", TaskStatus::Cancelled));
        stores.watch_writes();
        let (manager, _) = stores.manager();
        let emitted = heard(&manager, "task:completed");

        manager
            .complete("task_c", &js("the work finished after the cancel"))
            .unwrap();
        assert!(stores.writes().is_empty());
        assert!(emitted.borrow().is_empty());

        stores.sql("tasks.db", "UPDATE tasks SET status = 'completed'");
        stores.writes();
        manager.complete("task_c", &js("again")).unwrap();
        assert!(stores.writes().is_empty());
        assert!(emitted.borrow().is_empty());

        stores.sql("tasks.db", "UPDATE tasks SET status = 'executing'");
        stores.writes();
        manager.complete("task_c", &js("done")).unwrap();
        assert_eq!(stores.writes(), ["task_c"]);
        assert_eq!(emitted.borrow().len(), 1);
        assert_eq!(string(stores.load("task_c").result.as_ref()), "done");
    });
}

/// A second between the steps of a lineage, so a continuation is newer than its parent.
async fn step() {
    sleep(1_000.0).await;
}

#[test]
fn crash_resume_on_boot_2_child_completes_boot_3_submits_nothing() {
    run(async {
        let stores = Stores::new();
        let (boot1, _) = stores.manager();
        let a = submit(&boot1, "ship the feature", SubmitOptions::default());
        boot1.update_status(&a.id, TaskStatus::Executing).unwrap();

        step().await;
        let (boot2, _) = stores.manager();
        boot2.recover_on_startup().unwrap();
        step().await;
        let ids: Vec<String> = boot2
            .list_paused_by_restart(None)
            .unwrap()
            .into_iter()
            .map(|t| t.id)
            .collect();
        assert_eq!(ids, std::slice::from_ref(&a.id));
        let b = boot2.resume_task(&a.id).unwrap().unwrap();
        let parent = stores.load(&a.id);
        assert_eq!(parent.status, TaskStatus::Cancelled);
        assert_eq!(parent.cancel_reason, Some(TaskCancelReason::Superseded));
        boot2.update_status(&b.id, TaskStatus::Executing).unwrap();
        boot2.complete(&b.id, &js("done")).unwrap();

        step().await;
        let (boot3, exec3) = stores.manager();
        boot3.recover_on_startup().unwrap();
        assert!(boot3.list_paused_by_restart(None).unwrap().is_empty());
        assert!(boot3.resume_task(&a.id).unwrap().is_none());
        assert!(exec3.enqueued.borrow().is_empty());
        assert!(
            stores
                .storage
                .list_active_by_chat_id("chat-1")
                .unwrap()
                .is_empty()
        );
    });
}

#[test]
fn heals_a_paused_row_an_older_version_left_behind_after_its_continuation_completed() {
    run(async {
        let stores = Stores::new();
        let (manager, _) = stores.manager();
        let a = submit(&manager, "ship the feature", SubmitOptions::default());
        step().await;
        let b = submit(
            &manager,
            "resume: ship the feature",
            SubmitOptions {
                parent_id: Some(a.id.clone()),
                ..SubmitOptions::default()
            },
        );
        manager.update_status(&b.id, TaskStatus::Executing).unwrap();
        manager.complete(&b.id, &js("done")).unwrap();
        stores
            .storage
            .update_error(&a.id, &js("Task interrupted by system restart."))
            .unwrap();
        stores
            .storage
            .update_status(&a.id, TaskStatus::Paused)
            .unwrap();

        step().await;
        let (next_boot, exec) = stores.manager();
        next_boot.recover_on_startup().unwrap();
        assert_eq!(stores.load(&a.id).status, TaskStatus::Cancelled);
        assert!(next_boot.list_paused_by_restart(None).unwrap().is_empty());
        assert!(next_boot.resume_task(&a.id).unwrap().is_none());
        assert!(exec.enqueued.borrow().is_empty());
    });
}

#[test]
fn pause_then_resume_leaves_only_the_continuation_active() {
    run(async {
        let stores = Stores::new();
        let (manager, _) = stores.manager();
        let a = submit(&manager, "ship the feature", SubmitOptions::default());
        manager.update_status(&a.id, TaskStatus::Executing).unwrap();
        assert!(manager.pause_task(&a.id).unwrap());
        step().await;
        let b = manager.resume_task(&a.id).unwrap().unwrap();

        let active: Vec<String> = stores
            .storage
            .list_active_by_chat_id("chat-1")
            .unwrap()
            .into_iter()
            .map(|t| t.id)
            .collect();
        assert_eq!(active, [b.id]);
    });
}

#[test]
fn a_goal_backed_resume_retires_the_parent_and_keeps_the_continuation_the_goal_roots_latest_task() {
    run(async {
        let stores = Stores::new();
        let goals = stores.goals();
        goals
            .upsert_tree(&goal_tree("goal_root", true), None)
            .unwrap();
        let (manager, _) = stores.manager_with(&goals);
        let a = submit(
            &manager,
            "Repair the pipeline",
            SubmitOptions {
                goal_root_id: Some("goal_root".to_owned()),
                ..SubmitOptions::default()
            },
        );
        manager.update_status(&a.id, TaskStatus::Paused).unwrap();
        step().await;
        let b = manager.resume_task(&a.id).unwrap().unwrap();

        assert_eq!(stores.load(&a.id).status, TaskStatus::Cancelled);
        let latest = stores
            .storage
            .find_latest_by_goal_root("goal_root")
            .unwrap();
        assert_eq!(latest.map(|t| t.id), Some(b.id));
    });
}

#[test]
fn leaves_the_parent_resumable_when_the_queue_refused_the_continuation() {
    run(async {
        let stores = Stores::new();
        let (manager, executor) = stores.manager();
        let a = submit(&manager, "ship the feature", SubmitOptions::default());
        manager.update_status(&a.id, TaskStatus::Paused).unwrap();
        let storage = stores.storage.clone();
        *executor.on_enqueue.borrow_mut() = Some(Box::new(move |refused| {
            storage
                .update_error(&refused.id, &js("Task queue full"))
                .unwrap();
            Err(AppError::new("Task queue full"))
        }));

        manager.resume_task(&a.id).unwrap();

        assert_eq!(executor.enqueued.borrow().len(), 2);
        assert_eq!(stores.load(&a.id).status, TaskStatus::Paused);
    });
}

/// Notes every checkpoint written, as the columns and the payload the store was given.
fn watch_saves(stores: &Stores) {
    stores.sql(
        "checkpoints.db",
        "CREATE TABLE seen (payload TEXT); \
         CREATE TRIGGER seen_insert BEFORE INSERT ON task_checkpoints \
         BEGIN INSERT INTO seen VALUES (NEW.payload); END",
    );
}

fn saved(stores: &Stores) -> Vec<sb_js::json::Value> {
    stores
        .rows("checkpoints.db", "SELECT payload FROM seen ORDER BY rowid")
        .iter()
        .map(|row| sb_js::json::parse(column(row, "payload").as_str()).unwrap())
        .collect()
}

fn field(value: &sb_js::json::Value, key: &str) -> String {
    value
        .get(key)
        .and_then(sb_js::json::Value::as_str)
        .map(ToString::to_string)
        .unwrap_or_default()
}

#[test]
fn merges_with_the_existing_checkpoint_instead_of_clobbering_its_touched_files() {
    run(async {
        let stores = Stores::new();
        stores.save(&task("task_pause1"));
        let checkpoints = stores.checkpoints();
        let mut rolling = Checkpoint::new(
            "task_pause1",
            "chat-1",
            1.0,
            CheckpointStage::ProviderFailed,
            "test prompt",
            vec![js("Assets/Scripts/WeatherVane.cs")],
        );
        rolling.set("stage", "tool_error");
        checkpoints.save(&rolling).await.unwrap();
        watch_saves(&stores);
        // The pause's save is refused.
        stores.sql(
            "checkpoints.db",
            "CREATE TRIGGER disk_full AFTER INSERT ON seen BEGIN SELECT RAISE(FAIL, 'disk full'); END",
        );
        let (manager, _) = stores.manager();
        manager.set_checkpoint_store(checkpoints.clone());

        assert!(manager.pause_task("task_pause1").unwrap());
        sleep(1.0).await;

        let kept = checkpoints
            .load_by_task_id_sync(&js("task_pause1"))
            .unwrap()
            .unwrap();
        assert_eq!(kept.stage(), Some(&js("tool_error")));

        let saves = saved(&stores);
        assert_eq!(saves.len(), 1);
        assert_eq!(field(&saves[0], "stage"), "manual_pause");
        let touched = saves[0]
            .get("touchedFiles")
            .and_then(sb_js::json::Value::as_array)
            .unwrap();
        assert_eq!(touched.len(), 1);
        assert_eq!(
            touched[0].as_str(),
            Some(&js("Assets/Scripts/WeatherVane.cs"))
        );
    });
}

#[test]
fn records_the_tasks_owner_channel_and_conversation_for_the_resume() {
    run(async {
        let stores = Stores::new();
        stores.save(&Task {
            chat_id: "conn-5b1d".to_owned(),
            channel_type: "web".to_owned(),
            conversation_id: Some("profile-7".to_owned()),
            user_id: Some("profile-7".to_owned()),
            ..task("task_pause2")
        });
        let checkpoints = stores.checkpoints();
        watch_saves(&stores);
        let (manager, _) = stores.manager();
        manager.set_checkpoint_store(checkpoints);

        assert!(manager.pause_task("task_pause2").unwrap());

        let saves = saved(&stores);
        assert_eq!(saves.len(), 1);
        for (key, value) in [
            ("chatId", "conn-5b1d"),
            ("userId", "profile-7"),
            ("channelType", "web"),
            ("conversationId", "profile-7"),
        ] {
            assert_eq!(field(&saves[0], key), value, "{key}");
        }
    });
}

#[test]
fn cancel_and_listeners_work_through_the_task_control_trait() {
    run(async {
        let stores = Stores::new();
        let (manager, executor) = stores.manager();
        let control: Rc<dyn TaskControl> = manager;
        let first = control
            .submit("chat-1".into(), "cli".into(), "first".into(), None)
            .unwrap();
        let second = control
            .submit("chat-1".into(), "cli".into(), "second".into(), None)
            .unwrap();
        let seen: Rc<RefCell<Vec<String>>> = Rc::default();
        let into = seen.clone();
        let listener: TaskListener = Rc::new(move |id: &str| {
            into.borrow_mut().push(id.to_owned());
            Ok(())
        });
        control.on("task:cancelled", listener.clone());

        control.cancel(first.id.clone()).unwrap();

        assert_eq!(stores.load(&first.id).status, TaskStatus::Cancelled);
        assert_eq!(executor.aborts.get(), 1);
        assert_eq!(*seen.borrow(), std::slice::from_ref(&first.id));

        control.off("task:cancelled", &listener);
        control.cancel(second.id.clone()).unwrap();

        assert_eq!(stores.load(&second.id).status, TaskStatus::Cancelled);
        assert_eq!(*seen.borrow(), [first.id]);
    });
}
