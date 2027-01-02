//! The task manager as the dashboard takes it: its events and the monitor's buttons (unit
//! W12-APP2, W10-BOOT2.6).

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_app::core::bootstrap::task_feed::ManagerFeed;
use sb_contracts::AppError;
use sb_contracts::dashboard::task_feed::{TaskFeed, TaskManagerEvent, TaskRecovery};
use sb_contracts::tasks::orchestrator_contract::{IBackgroundExecutor, ProgressSink};
use sb_contracts::tasks::types::{Task, TaskCancelReason, TaskProgressUpdate, TaskStatus};
use sb_js::JsString;
use sb_records::tasks::task_storage::TaskStorage;
use sb_tasks::tasks::task_manager::{SubmitOptions, TaskManager};

/// An executor that takes a task and does nothing with it.
struct Idle;

impl IBackgroundExecutor for Idle {
    fn enqueue(&self, _: Task, _: sb_rt::AbortSignal, _: ProgressSink) -> Result<(), AppError> {
        Ok(())
    }

    fn pause_conversation(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }

    fn resume_conversation(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }

    fn is_conversation_paused(&self, _: &str) -> Result<bool, AppError> {
        Ok(false)
    }
}

fn manager(dir: &sb_replay::TempDir) -> Rc<TaskManager> {
    let storage = Rc::new(TaskStorage::new(
        sb_sqlite::Db::spawn().unwrap(),
        dir.join("tasks.db"),
    ));
    storage.initialize().unwrap();
    TaskManager::new(storage, Rc::new(Idle), None)
}

fn submit(manager: &TaskManager, prompt: &str, goal_root: Option<&str>) -> Task {
    let options = SubmitOptions {
        user_id: Some("ada".to_owned()),
        goal_root_id: goal_root.map(str::to_owned),
        ..SubmitOptions::default()
    };
    manager
        .submit("chat-7", "web", &JsString::from(prompt), options)
        .unwrap()
}

#[test]
fn six_of_the_managers_events_reach_the_feed_with_their_fields() {
    let dir = sb_replay::TempDir::new().unwrap();
    sb_rt::run(async move {
        let manager = manager(&dir);
        let feed = ManagerFeed::new(manager.clone());
        let heard: Rc<RefCell<Vec<TaskManagerEvent>>> = Rc::default();
        for name in [
            "task:created",
            "task:progress",
            "task:completed",
            "task:failed",
            "task:blocked",
            "task:cancelled",
        ] {
            let heard = heard.clone();
            feed.events().on(name, move |event| {
                heard.borrow_mut().push(event.clone());
                Ok(())
            });
        }
        let take = || {
            heard
                .borrow_mut()
                .drain(..)
                .map(|event| format!("{event:?}"))
                .collect::<Vec<_>>()
        };
        let show = |event: TaskManagerEvent| vec![format!("{event:?}")];
        let created = |task: &Task| TaskManagerEvent::Created {
            id: task.id.to_string(),
            chat_id: Some("chat-7".to_owned()),
            user_id: Some("ada".to_owned()),
            title: Some(task.title.clone()),
            prompt: Some(task.prompt.clone()),
        };

        let done = submit(&manager, "Paint the north wall", None);
        assert_eq!(take(), show(created(&done)));
        let scope = feed.get_status(&done.id).unwrap().unwrap();
        assert_eq!(
            (scope.chat_id.as_str(), scope.user_id.as_deref()),
            ("chat-7", Some("ada"))
        );
        assert!(feed.get_status("absent").unwrap().is_none());

        // A change of status and a pause are not forwarded.
        manager
            .update_status(&done.id, TaskStatus::Executing)
            .unwrap();
        assert!(manager.pause_task(&done.id).unwrap());
        assert_eq!(take(), Vec::<String>::new());

        let message = TaskProgressUpdate::Text("half the wall".into());
        manager.add_progress(&done.id, &message).unwrap();
        assert_eq!(
            take(),
            show(TaskManagerEvent::Progress {
                task_id: done.id.to_string(),
                message,
            })
        );
        manager.complete(&done.id, &"painted".into()).unwrap();
        assert_eq!(
            take(),
            show(TaskManagerEvent::Completed {
                task_id: done.id.to_string()
            })
        );

        let broken = submit(&manager, "Hang the door", None);
        take();
        manager.fail(&broken.id, &"no hinges".into()).unwrap();
        assert_eq!(
            take(),
            show(TaskManagerEvent::Failed {
                task_id: broken.id.to_string(),
                error: "no hinges".into()
            })
        );

        let stuck = submit(&manager, "Fit the window", None);
        take();
        manager.block(&stuck.id, &"which glass?".into()).unwrap();
        assert_eq!(
            take(),
            show(TaskManagerEvent::Blocked {
                task_id: stuck.id.to_string(),
                checkpoint: "which glass?".into()
            })
        );
        assert!(feed.cancel(&stuck.id, TaskCancelReason::User).unwrap());
        assert_eq!(
            take(),
            show(TaskManagerEvent::Cancelled {
                task_id: stuck.id.to_string()
            })
        );
    })
    .unwrap();
}

#[test]
fn the_monitors_buttons_say_whether_there_was_a_task_to_act_on() {
    let dir = sb_replay::TempDir::new().unwrap();
    sb_rt::run(async move {
        let manager = manager(&dir);
        let feed = ManagerFeed::new(manager.clone());
        let failed = |prompt: &str, root: Option<&str>| {
            let task = submit(&manager, prompt, root);
            manager.fail(&task.id, &"it fell".into()).unwrap();
            task
        };
        let paused = |prompt: &str, root: Option<&str>| {
            let task = submit(&manager, prompt, root);
            manager
                .update_status(&task.id, TaskStatus::Executing)
                .unwrap();
            assert!(manager.pause_task(&task.id).unwrap());
            task
        };
        let stop = TaskCancelReason::User;

        assert!(feed.retry_task(&failed("one", None).id).unwrap());
        assert!(!feed.retry_task("absent").unwrap());
        assert!(feed.resume_task(&paused("two", None).id).unwrap());
        assert!(!feed.resume_task("absent").unwrap());
        assert!(
            feed.cancel(&submit(&manager, "three", None).id, stop)
                .unwrap()
        );
        assert!(!feed.cancel("absent", stop).unwrap());

        failed("four", Some("root-retry"));
        assert!(feed.retry_goal_root("root-retry", None).unwrap());
        assert!(!feed.retry_goal_root("absent", None).unwrap());
        paused("five", Some("root-resume"));
        assert!(feed.resume_goal_root("root-resume").unwrap());
        assert!(!feed.resume_goal_root("absent").unwrap());
        submit(&manager, "six", Some("root-cancel"));
        assert!(feed.cancel_goal_root("root-cancel", stop).unwrap());
        assert!(!feed.cancel_goal_root("absent", stop).unwrap());
    })
    .unwrap();
}
