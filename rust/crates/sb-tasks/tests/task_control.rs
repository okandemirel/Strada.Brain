//! The manager behind `TaskControl`: the options it hands on, and listeners added and removed as
//! `EventEmitter` does it.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::tasks::types::{SupervisorMode, TaskStatus, TaskWorkspacePolicy};
use sb_contracts::traits::{
    TaskControl, TaskControlSubmitOptions, TaskControlSubmitOptionsSupervisorMode, TaskListener,
};

use support::{Stores, run};

type Heard = Rc<RefCell<Vec<String>>>;

fn listener(name: &'static str, heard: &Heard) -> TaskListener {
    let heard = heard.clone();
    Rc::new(move |id| {
        heard.borrow_mut().push(format!("{name} {id}"));
        Ok(())
    })
}

#[test]
fn keeps_a_prompt_cut_in_the_middle_of_a_pair() {
    run(async {
        let stores = Stores::new();
        let (manager, _) = stores.manager();
        let tasks: &dyn TaskControl = &*manager;
        let cut = sb_js::JsString::from_units(vec![0x67, 0xd83d]);
        let task = tasks
            .submit_text("c".into(), "web".into(), cut.clone(), None)
            .unwrap();
        assert_eq!(task.prompt, cut);
    });
}

#[test]
fn takes_off_the_listener_added_last() {
    run(async {
        let stores = Stores::new();
        let (manager, _) = stores.manager();
        let tasks: &dyn TaskControl = &*manager;
        let heard = Heard::default();
        let (a, b) = (listener("a", &heard), listener("b", &heard));
        for added in [&a, &b, &a] {
            tasks.on("task:cancelled", added.clone());
        }
        let cancelled = |prompt: &str| {
            let task = tasks
                .submit("c".into(), "web".into(), prompt.into(), None)
                .unwrap();
            tasks.cancel(task.id.clone()).unwrap();
            let lines = std::mem::take(&mut *heard.borrow_mut());
            let id = format!(" {}", task.id);
            lines
                .iter()
                .map(|line| line.replace(&id, ""))
                .collect::<Vec<_>>()
        };
        assert_eq!(cancelled("one"), ["a", "b", "a"]);
        // Another event, and a listener never added: nothing goes.
        tasks.off("task:failed", &a);
        tasks.off("task:cancelled", &listener("a", &heard));
        assert_eq!(cancelled("two"), ["a", "b", "a"]);
        tasks.off("task:cancelled", &a);
        assert_eq!(cancelled("three"), ["a", "b"]);
        tasks.off("task:cancelled", &a);
        tasks.off("task:cancelled", &a);
        assert_eq!(cancelled("four"), ["b"]);
    });
}

#[test]
fn hands_the_options_on() {
    run(async {
        let stores = Stores::new();
        let (manager, _) = stores.manager();
        let tasks: &dyn TaskControl = &*manager;
        let task = tasks
            .submit(
                "c".into(),
                "web".into(),
                "work".into(),
                Some(TaskControlSubmitOptions {
                    workspace_policy: Some("none".into()),
                    supervisor_mode: Some(TaskControlSubmitOptionsSupervisorMode::Off),
                    campaign_id: Some("k1".into()),
                    goal_root_id: Some("g1".into()),
                    trigger_name: Some("t".into()),
                    origin: None,
                    goal_tree: None,
                    force_shared_planning: None,
                    user_content: None,
                    attachments: None,
                    orchestrator: None,
                    conversation_id: None,
                    user_id: None,
                    parent_id: None,
                    agent_id: None,
                }),
            )
            .unwrap();
        let kept = tasks.get_status(task.id.clone()).unwrap().unwrap();
        assert_eq!(kept.workspace_policy, Some(TaskWorkspacePolicy::None));
        assert_eq!(kept.supervisor_mode, Some(SupervisorMode::Off));
        assert_eq!(kept.campaign_id.as_deref(), Some("k1"));
        assert_eq!(kept.goal_root_id.as_deref(), Some("g1"));
        assert_eq!(kept.trigger_name.as_deref(), Some("t"));
        tasks.fail(task.id.clone(), "broken".into()).unwrap();
        let failed = tasks.get_status(task.id).unwrap().unwrap();
        assert_eq!(failed.status, TaskStatus::Failed);
    });
}
