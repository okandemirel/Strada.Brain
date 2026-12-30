//! Start, stop, restarts, what fires and what only asks for approval.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::daemon::daemon_types::{
    BaseTriggerDef, ChecklistItem, ChecklistPriority, ChecklistTriggerDef, ITrigger,
    TriggerMetadata, TriggerState, TriggerType,
};
use sb_contracts::tasks::types::TaskStatus;
use sb_daemon::daemon::dedup::trigger_deduplicator::TriggerDeduplicator;
use sb_daemon::daemon::trigger_registry::TriggerRegistry;
use sb_daemon::daemon::triggers::checklist_trigger::ChecklistTrigger;
use sb_daemon::daemon::triggers::cron_trigger::CronTrigger;
use sb_js::JsString;

use super::support::*;
use crate::triggers_b::{at, set_time, world};

#[test]
fn start_begins_interval_is_running_returns_true() {
    world(async {
        let rig = Rig::new();
        let heartbeat = rig.heartbeat();
        assert!(!heartbeat.is_running());
        heartbeat.start().unwrap();
        assert!(heartbeat.is_running());
        heartbeat.stop().unwrap();
    });
}

#[test]
fn stop_clears_interval_and_sets_running_to_false() {
    world(async {
        let rig = Rig::new();
        let heartbeat = rig.started();
        assert!(heartbeat.is_running());
        heartbeat.stop().unwrap();
        assert!(!heartbeat.is_running());
        advance(INTERVAL_MS * 3.0).await;
        assert!(rig.events.named("daemon:tick").is_empty());
    });
}

#[test]
fn start_stores_daemon_was_running_state() {
    world(async {
        let rig = Rig::new();
        let heartbeat = rig.started();
        assert_eq!(
            rig.storage.get_daemon_state("daemon_was_running").unwrap(),
            Some("true".to_owned())
        );
        heartbeat.stop().unwrap();
    });
}

#[test]
fn stop_stores_daemon_was_running_false() {
    world(async {
        let rig = Rig::new();
        let heartbeat = rig.started();
        heartbeat.stop().unwrap();
        assert_eq!(
            rig.storage.get_daemon_state("daemon_was_running").unwrap(),
            Some("false".to_owned())
        );
    });
}

#[test]
fn stop_then_start_keeps_every_trigger_armed() {
    world(async {
        let rig = Rig::new();
        let mut stub = Stub::new("watch-1", true);
        stub.disposable = true;
        let trigger = rig.register(stub);

        let heartbeat = rig.started();
        heartbeat.stop().unwrap();
        heartbeat.start().unwrap();

        assert_eq!(trigger.disposed.get(), 0);
        assert_eq!(heartbeat.get_daemon_status().unwrap().trigger_count, 1.0);

        advance(INTERVAL_MS + 10.0).await;
        assert_eq!(rig.submitted(), 1);
        heartbeat.stop().unwrap();
    });
}

fn checklist() -> Rc<ChecklistTrigger> {
    let def = ChecklistTriggerDef {
        base: BaseTriggerDef {
            name: "audit".to_owned(),
            action: "Work the checklist".into(),
            timeout: None,
            enabled: None,
            cooldown: None,
        },
        items: vec![ChecklistItem {
            text: "Audit dependencies for vulnerabilities".into(),
            checked: false,
            priority: ChecklistPriority::Medium,
            schedule: None,
            multiline_description: None,
        }],
    };
    Rc::new(ChecklistTrigger::new(&def, Some("UTC")).unwrap())
}

/// The `restartWith` of the original: a new process with one new trigger over the same storage.
fn restart_with(
    rig: &mut Rig,
    heartbeat: &sb_daemon::daemon::heartbeat_loop::HeartbeatLoop,
    trigger: Rc<dyn ITrigger>,
) -> sb_daemon::daemon::heartbeat_loop::HeartbeatLoop {
    heartbeat.stop().unwrap();
    rig.registry = Rc::new(TriggerRegistry::new());
    rig.registry.register(trigger).unwrap();
    rig.started()
}

#[test]
fn an_unscheduled_checklist_item_fires_once_not_once_per_process_start() {
    world(async {
        let mut rig = Rig::new();
        set_time(9.0, 2.0, 10.0, 0.0, 17.0);
        rig.registry.register(checklist()).unwrap();
        let first = rig.started();
        first.clone().tick().await.unwrap();
        assert_eq!(rig.submitted(), 1);
        rig.set_status("task_1", TaskStatus::Completed);

        set_time(9.0, 2.0, 11.0, 0.0, 17.0);
        let second = restart_with(&mut rig, &first, checklist());
        second.clone().tick().await.unwrap();

        assert_eq!(rig.submitted(), 1);
        second.stop().unwrap();
    });
}

fn nightly_cron() -> Rc<CronTrigger> {
    let metadata = TriggerMetadata {
        name: "nightly".to_owned(),
        description: "Nightly job".into(),
        r#type: TriggerType::Cron,
        cooldown_seconds: None,
    };
    Rc::new(CronTrigger::new(metadata, "0 3 * * *", Some("UTC")).unwrap())
}

#[test]
fn a_cron_occurrence_that_fell_while_the_daemon_was_down_runs_on_restart() {
    world(async {
        let mut rig = Rig::new();
        set_time(9.0, 2.0, 2.0, 50.0, 0.0);
        rig.registry.register(nightly_cron()).unwrap();
        let first = rig.started();
        set_time(9.0, 2.0, 2.0, 55.0, 17.0);
        first.clone().tick().await.unwrap();
        assert_eq!(rig.submitted(), 0);

        // Down from 02:56 to 03:10: the new process's trigger is born after 03:00.
        set_time(9.0, 2.0, 3.0, 10.0, 0.0);
        let reborn = nightly_cron();
        set_time(9.0, 2.0, 3.0, 10.0, 17.0);
        let second = restart_with(&mut rig, &first, reborn);
        second.clone().tick().await.unwrap();

        assert_eq!(rig.submitted(), 1);
        // …once: the next look does not run it again.
        rig.set_status("task_1", TaskStatus::Completed);
        set_time(9.0, 2.0, 3.0, 11.0, 17.0);
        second.clone().tick().await.unwrap();
        assert_eq!(rig.submitted(), 1);
        second.stop().unwrap();
    });
}

#[test]
fn shutdown_stops_the_loop_and_disposes_every_trigger() {
    world(async {
        let rig = Rig::new();
        let mut stub = Stub::new("watch-2", false);
        stub.disposable = true;
        let trigger = rig.register(stub);

        let heartbeat = rig.started();
        heartbeat.clone().shutdown().await.unwrap();

        assert!(!heartbeat.is_running());
        assert_eq!(trigger.disposed.get(), 1);
    });
}

/// A trigger that rewrites its description when it fires, as file watchers do.
#[derive(Default)]
struct Rewriting {
    pending: RefCell<Vec<&'static str>>,
    fired_description: RefCell<Option<String>>,
}

impl Rewriting {
    fn describe(&self) -> String {
        let changes: Vec<String> = self
            .pending
            .borrow()
            .iter()
            .map(|f| format!("{f} changed"))
            .collect();
        format!(
            "File changes detected: {}. Action: Review changed files",
            changes.join(", ")
        )
    }
}

impl ITrigger for Rewriting {
    fn metadata(&self) -> TriggerMetadata {
        let description = self.fired_description.borrow().clone();
        TriggerMetadata {
            name: "watch".to_owned(),
            description: description
                .unwrap_or_else(|| "Review changed files".to_owned())
                .as_str()
                .into(),
            r#type: TriggerType::FileWatch,
            cooldown_seconds: None,
        }
    }
    fn should_fire(&self, _: f64) -> Result<bool, AppError> {
        Ok(!self.pending.borrow().is_empty())
    }
    fn preview_fire_description(&self, _: f64) -> Option<Result<JsString, AppError>> {
        Some(Ok(self.describe().as_str().into()))
    }
    fn on_fired(&self, _: f64) -> Result<(), AppError> {
        let description = self.describe();
        *self.fired_description.borrow_mut() = Some(description);
        self.pending.borrow_mut().clear();
        Ok(())
    }
    fn get_next_run(&self) -> Result<Option<f64>, AppError> {
        Ok(None)
    }
    fn get_state(&self) -> TriggerState {
        TriggerState::Active
    }
}

#[test]
fn content_dedup_judges_the_fire_being_evaluated_not_the_previous_one() {
    world(async {
        let mut rig = Rig::new();
        let trigger = Rc::new(Rewriting::default());
        rig.registry.register(trigger.clone()).unwrap();
        rig.deduplicator = Some(Rc::new(TriggerDeduplicator::new(300_000.0)));
        let heartbeat = rig.started();
        let t0 = at(9.0, 2.0, 10.0, 0.0, 0.0);

        // t0: X changes -> fires, prompt names X. Its task settles before the next tick.
        set_time(9.0, 2.0, 10.0, 0.0, 0.0);
        trigger.pending.borrow_mut().push("X.cs");
        heartbeat.clone().tick().await.unwrap();
        rig.set_status("task_1", TaskStatus::Completed);

        // t0+60s: X changes again -> byte-identical summary -> a true duplicate, suppressed.
        set_time(9.0, 2.0, 10.0, 1.0, 0.0);
        trigger.pending.borrow_mut().push("X.cs");
        heartbeat.clone().tick().await.unwrap();

        // t0+120s: Y changes too -> new content -> must fire, not be called a duplicate.
        set_time(9.0, 2.0, 10.0, 2.0, 0.0);
        trigger.pending.borrow_mut().push("Y.cs");
        heartbeat.clone().tick().await.unwrap();

        let prompts = rig.prompts();
        assert_eq!(prompts.len(), 2);
        assert!(prompts[0].contains("X.cs changed"));
        assert!(!prompts[0].contains("Y.cs"));
        assert!(prompts[1].contains("Y.cs changed"));
        let history = rig.history();
        let deduplicated: Vec<_> = history
            .iter()
            .filter(|row| row.result == "deduplicated")
            .collect();
        assert_eq!(deduplicated.len(), 1);
        assert_eq!(deduplicated[0].timestamp, t0 + 60_000.0);
        heartbeat.stop().unwrap();
    });
}

fn deploy_stub() -> Stub {
    let mut stub = Stub::new("deploy-readiness", true);
    stub.kind = TriggerType::Deploy;
    stub.description = "Deployment readiness detection".to_owned();
    stub
}

#[test]
fn an_approval_only_deploy_trigger_fires_without_submitting_an_agent_task() {
    world(async {
        let rig = Rig::new();
        let deploy = rig.register(deploy_stub());
        rig.trigger("nightly", true);

        let heartbeat = rig.started();
        heartbeat.clone().tick().await.unwrap();

        assert_eq!(deploy.fired.get(), 1);
        assert_eq!(rig.prompts(), ["Trigger: nightly"]);
        assert!(
            rig.history()
                .iter()
                .any(|row| row.trigger_name == "deploy-readiness" && row.result == "success")
        );
        assert!(logged("info").iter().any(|line| {
            line.starts_with("Trigger fired (approval-only; no task submitted)")
                && line.contains(r#""trigger":"deploy-readiness""#)
        }));
        heartbeat.stop().unwrap();
    });
}

#[test]
fn an_approval_only_deploy_fire_is_still_announced_and_still_counts_as_activity() {
    world(async {
        let rig = Rig::new();
        rig.register(deploy_stub());

        let heartbeat = rig.started();
        heartbeat.clone().tick().await.unwrap();

        let fired = rig.events.fired();
        assert_eq!(fired.len(), 1);
        assert_eq!(fired[0].trigger_name, "deploy-readiness");
        // No task was submitted, so the event must not name one.
        assert_eq!(fired[0].task_id, None);
        assert_eq!(rig.submitted(), 0);
        assert_eq!(rig.activity.0.get(), 1);
        heartbeat.stop().unwrap();
    });
}

#[test]
fn skips_trigger_submission_while_a_foreground_task_is_active_and_idle_pause_is_enabled() {
    world(async {
        let mut rig = Rig::new();
        rig.config.heartbeat.idle_pause = true;
        rig.tasks.foreground.set(true);
        rig.trigger("foreground-pause", true);

        let heartbeat = rig.started();
        heartbeat.clone().tick().await.unwrap();

        assert_eq!(rig.submitted(), 0);
        // The members are `{ trigger }` and the logger's own `service`, nothing else.
        let line = logged("debug")
            .into_iter()
            .find(|line| line.starts_with("Trigger skipped (foreground task active)"))
            .unwrap();
        let members = sb_js::json::parse(line.get(line.find('{').unwrap()..).unwrap()).unwrap();
        let sb_js::json::Value::Object(members) = &members else {
            panic!("no members: {line}");
        };
        let mut keys: Vec<String> = members.iter().map(|(k, _)| k.to_string_lossy()).collect();
        keys.sort();
        assert_eq!(keys, ["service", "trigger"]);
        assert_eq!(
            members.get("trigger").and_then(sb_js::json::Value::as_str),
            Some(&"foreground-pause".into())
        );
        heartbeat.stop().unwrap();
    });
}
