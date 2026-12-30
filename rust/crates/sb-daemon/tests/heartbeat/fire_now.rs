//! `HeartbeatLoop.fireNow`: a manual fire takes the tick's path, gates included.

use std::cell::RefCell;
use std::rc::Rc;

use sb_budget::budget::budget_types::BudgetSource;
use sb_contracts::AppError;
use sb_contracts::daemon::daemon_types::{CircuitState, TriggerMetadata, TriggerType};
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_contracts::traits::{TaskControl, TaskControlSubmitOptions, TaskListener};
use sb_daemon::daemon::dedup::trigger_deduplicator::TriggerDeduplicator;
use sb_daemon::daemon::heartbeat_loop::{HeartbeatLoop, TriggerFireGate, TriggerFireOutcome};
use sb_daemon::daemon::triggers::cron_trigger::CronTrigger;

use super::support::*;
use crate::common::world::Tasks;
use crate::triggers_b::{set_time, world};

fn submitted(task_id: &str) -> TriggerFireOutcome {
    TriggerFireOutcome::Submitted {
        task_id: task_id.to_owned(),
    }
}

fn refusal(outcome: TriggerFireOutcome) -> (TriggerFireGate, String) {
    match outcome {
        TriggerFireOutcome::Refused { gate, reason } => (gate, reason),
        other => panic!("not refused: {other:?}"),
    }
}

/// The task manager, keeping the options of each submit whole.
struct Options {
    tasks: Rc<Tasks>,
    seen: RefCell<Vec<TaskControlSubmitOptions>>,
}

impl TaskControl for Options {
    fn submit(
        &self,
        chat_id: String,
        channel_type: String,
        prompt: String,
        options: Option<TaskControlSubmitOptions>,
    ) -> Result<Task, AppError> {
        self.seen.borrow_mut().extend(options.clone());
        self.tasks.submit(chat_id, channel_type, prompt, options)
    }
    fn get_status(&self, id: String) -> Result<Option<Task>, AppError> {
        self.tasks.get_status(id)
    }
    fn list_active_tasks(&self, chat_id: String) -> Result<Vec<Task>, AppError> {
        self.tasks.list_active_tasks(chat_id)
    }
    fn list_all_active_tasks(&self) -> Result<Vec<Task>, AppError> {
        self.tasks.list_all_active_tasks()
    }
    fn fail(&self, task_id: String, error: String) -> Result<(), AppError> {
        self.tasks.fail(task_id, error)
    }
    fn has_active_foreground_tasks(&self) -> Result<bool, AppError> {
        self.tasks.has_active_foreground_tasks()
    }
    fn on(&self, event_name: &'static str, listener: TaskListener) {
        self.tasks.on(event_name, listener);
    }
    fn off(&self, event_name: &'static str, listener: &TaskListener) {
        self.tasks.off(event_name, listener);
    }
}

#[test]
fn runs_the_triggers_action_submits_its_task_off_schedule_and_records_the_fire() {
    world(async {
        let rig = Rig::new();
        let trigger = rig.trigger("nightly", false); // a cron with no occurrence due
        let manager = Rc::new(Options {
            tasks: rig.tasks.clone(),
            seen: RefCell::default(),
        });
        let mut parts = rig.parts();
        parts.task_manager = manager.clone();
        let heartbeat = HeartbeatLoop::new(parts);
        heartbeat.start().unwrap();

        assert_eq!(
            heartbeat.fire_now("nightly", None).unwrap(),
            submitted("task_1")
        );

        assert_eq!(rig.submits("chatId"), ["daemon"]);
        assert_eq!(rig.submits("channelType"), ["daemon"]);
        assert_eq!(rig.prompts(), ["Trigger: nightly"]);
        let seen = manager.seen.borrow();
        let [options] = seen.as_slice() else {
            panic!("one submit with options")
        };
        // `{ origin, triggerName }` and nothing else.
        let TaskControlSubmitOptions {
            origin,
            trigger_name,
            workspace_policy,
            supervisor_mode,
            goal_tree,
            force_shared_planning,
            user_content,
            attachments,
            orchestrator,
            conversation_id,
            user_id,
            parent_id,
            goal_root_id,
            agent_id,
            campaign_id,
        } = options;
        assert_eq!(origin.map(|o| o.as_str()), Some("daemon"));
        assert_eq!(trigger_name.as_deref(), Some("nightly"));
        assert!(workspace_policy.is_none() && supervisor_mode.is_none() && goal_tree.is_none());
        assert!(force_shared_planning.is_none() && user_content.is_none());
        assert!(attachments.is_none() && orchestrator.is_none());
        assert!(conversation_id.is_none() && user_id.is_none() && parent_id.is_none());
        assert!(goal_root_id.is_none() && agent_id.is_none() && campaign_id.is_none());

        assert_eq!(trigger.fired.get(), 1);
        assert!(rig.history().iter().any(|row| row.trigger_name == "nightly"
            && row.result == "success"
            && row.task_id.as_deref() == Some("task_1")));
        assert!(
            rig.events
                .fired()
                .iter()
                .any(|e| { e.trigger_name == "nightly" && e.task_id.as_deref() == Some("task_1") })
        );
        heartbeat.stop().unwrap();
    });
}

#[test]
fn is_refused_when_the_daemon_budget_is_exhausted_and_nothing_fires() {
    world(async {
        let rig = Rig::new();
        rig.money.used_usd.set(15.0);
        let trigger = rig.trigger("nightly", false);
        let heartbeat = rig.started();

        let (gate, reason) = refusal(heartbeat.fire_now("nightly", None).unwrap());

        assert_eq!(gate, TriggerFireGate::BudgetExceeded);
        assert_eq!(reason, "the daemon budget is exhausted ($15.00 of $10.00)");
        assert_eq!(trigger.fired.get(), 0);
        assert_eq!(rig.submitted(), 0);
        assert!(
            rig.events
                .exceeded()
                .iter()
                .any(|(_, used, limit)| (*used, *limit) == (15.0, 10.0))
        );
        heartbeat.stop().unwrap();
    });
}

#[test]
fn is_refused_by_the_unified_daemon_sub_limit_as_a_tick_is() {
    world(async {
        let rig = Rig::new();
        let manager = unified();
        daemon_sub_limit(&manager, 5.0);
        spend(&manager, 6.0, BudgetSource::Daemon, None);
        let heartbeat = rig.heartbeat();
        heartbeat.set_unified_budget_manager(manager);
        rig.trigger("nightly", false);
        heartbeat.start().unwrap();

        let (gate, reason) = refusal(heartbeat.fire_now("nightly", None).unwrap());
        assert_eq!(gate, TriggerFireGate::BudgetExceeded);
        assert_eq!(
            reason,
            "the daemon daily sub-limit is reached ($6.00 of $5.00)"
        );
        assert_eq!(rig.submitted(), 0);
        heartbeat.stop().unwrap();
    });
}

fn deploy(due: bool) -> Stub {
    let mut stub = Stub::new("deploy-readiness", due);
    stub.kind = TriggerType::Deploy;
    stub.description = "Deployment readiness detection".to_owned();
    stub
}

#[test]
fn queues_an_approval_only_triggers_action_for_approval_instead_of_running_a_task() {
    world(async {
        let rig = Rig::new();
        let trigger = rig.register(deploy(true));
        let queue = rig.queue();
        let enqueue = queue.clone();
        *trigger.on_fire.borrow_mut() = Some(Box::new(move || {
            let mut params = sb_js::json::Object::new();
            params.insert("proposalId", "p-1");
            enqueue
                .enqueue("deployment", &params, Some("deploy-readiness"), None)
                .unwrap();
        }));
        let heartbeat = rig.started();

        assert_eq!(
            heartbeat.fire_now("deploy-readiness", None).unwrap(),
            TriggerFireOutcome::Approval
        );
        let pending = queue.get_pending().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].tool_name, "deployment");
        assert_eq!(pending[0].trigger_name.as_deref(), Some("deploy-readiness"));
        assert_eq!(
            pending[0]
                .params
                .get("proposalId")
                .and_then(sb_js::json::Value::as_str),
            Some(&"p-1".into())
        );
        assert_eq!(rig.submitted(), 0);
        heartbeat.stop().unwrap();
    });
}

#[test]
fn does_not_override_the_deploy_triggers_own_gates() {
    world(async {
        let rig = Rig::new();
        let trigger = rig.register(deploy(false));
        let heartbeat = rig.started();

        let (gate, _) = refusal(heartbeat.fire_now("deploy-readiness", None).unwrap());
        assert_eq!(gate, TriggerFireGate::NotDue);
        assert_eq!(trigger.fired.get(), 0);
        assert!(rig.queue().get_pending().unwrap().is_empty());
        heartbeat.stop().unwrap();
    });
}

#[test]
fn does_not_invent_work_for_an_event_driven_trigger_with_nothing_waiting() {
    world(async {
        let rig = Rig::new();
        let mut stub = Stub::new("assets", false);
        stub.kind = TriggerType::FileWatch;
        rig.register(stub);
        let heartbeat = rig.started();

        let (gate, reason) = refusal(heartbeat.fire_now("assets", None).unwrap());
        assert_eq!(gate, TriggerFireGate::NotDue);
        assert_eq!(reason, "no file changes are waiting");
        assert_eq!(rig.submitted(), 0);
        heartbeat.stop().unwrap();
    });
}

#[test]
fn is_refused_while_the_triggers_circuit_breaker_is_open() {
    world(async {
        let rig = Rig::new();
        rig.storage
            .upsert_circuit_state(
                "nightly",
                CircuitState::Open,
                3.0,
                Some(sb_rt::date_now()),
                60_000.0,
            )
            .unwrap();
        let trigger = rig.trigger("nightly", false);
        let heartbeat = rig.started();

        let (gate, reason) = refusal(heartbeat.fire_now("nightly", None).unwrap());

        assert_eq!(gate, TriggerFireGate::CircuitOpen);
        assert!(reason.contains("strada daemon reset nightly"), "{reason}");
        assert_eq!(trigger.fired.get(), 0);
        heartbeat.stop().unwrap();
    });
}

#[test]
fn is_refused_within_the_triggers_cooldown_like_a_scheduled_fire() {
    world(async {
        let mut rig = Rig::new();
        rig.deduplicator = Some(Rc::new(TriggerDeduplicator::new(300_000.0)));
        let mut stub = Stub::new("nightly", false);
        stub.cooldown_seconds = Some(600.0);
        rig.register(stub);
        let heartbeat = rig.started();

        assert_eq!(
            heartbeat.fire_now("nightly", None).unwrap(),
            submitted("task_1")
        );
        rig.set_status("task_1", TaskStatus::Completed);
        advance(60_000.0).await;

        let (gate, reason) = refusal(heartbeat.fire_now("nightly", None).unwrap());
        assert_eq!(gate, TriggerFireGate::Deduplicated);
        assert_eq!(reason, "it fired within its cooldown (600s)");
        assert_eq!(rig.submitted(), 1);
        heartbeat.stop().unwrap();
    });
}

#[test]
fn is_refused_while_the_triggers_previous_task_still_runs() {
    world(async {
        let rig = Rig::new();
        rig.trigger("nightly", false);
        let heartbeat = rig.started();

        assert_eq!(
            heartbeat.fire_now("nightly", None).unwrap(),
            submitted("task_1")
        );
        let (gate, reason) = refusal(heartbeat.fire_now("nightly", None).unwrap());
        assert_eq!(gate, TriggerFireGate::TaskActive);
        assert_eq!(reason, "its previous task task_1 is still running");
        assert_eq!(rig.submitted(), 1);
        heartbeat.stop().unwrap();
    });
}

#[test]
fn names_an_unknown_trigger_and_fires_nothing_while_the_heartbeat_is_stopped() {
    world(async {
        let rig = Rig::new();
        let trigger = rig.trigger("nightly", false);
        let heartbeat = rig.started();
        assert_eq!(
            heartbeat.fire_now("nope", None).unwrap(),
            TriggerFireOutcome::NotFound
        );

        heartbeat.stop().unwrap();
        let (gate, _) = refusal(heartbeat.fire_now("nightly", None).unwrap());
        assert_eq!(gate, TriggerFireGate::Stopped);
        assert_eq!(trigger.fired.get(), 0);
    });
}

#[test]
fn consumes_a_cron_occurrence_that_is_due_so_the_next_tick_does_not_run_it_again() {
    world(async {
        let rig = Rig::new();
        set_time(9.0, 26.0, 10.0, 0.0, 30.0);
        let metadata = TriggerMetadata {
            name: "hourly".to_owned(),
            description: "Hourly sweep".into(),
            r#type: TriggerType::Cron,
            cooldown_seconds: None,
        };
        let hourly = CronTrigger::new(metadata, "0 * * * *", Some("UTC")).unwrap();
        rig.registry.register(Rc::new(hourly)).unwrap();
        let heartbeat = rig.started();

        set_time(9.0, 26.0, 11.0, 0.0, 30.0); // the 11:00 occurrence is due
        assert_eq!(
            heartbeat.fire_now("hourly", None).unwrap(),
            submitted("task_1")
        );
        rig.set_status("task_1", TaskStatus::Completed);

        set_time(9.0, 26.0, 11.0, 1.0, 30.0);
        heartbeat.clone().tick().await.unwrap();
        assert_eq!(rig.submitted(), 1);

        set_time(9.0, 26.0, 12.0, 0.0, 30.0);
        heartbeat.clone().tick().await.unwrap();
        assert_eq!(rig.submitted(), 2);
        heartbeat.stop().unwrap();
    });
}
