//! `src/daemon/heartbeat-loop.shipped-triggers.test.ts`: the triggers this repository ships, run
//! through the parser and the real loop, and the real-tree guardian. The bootstrap stage
//! `loadDaemonTriggersStage` is not ported; `load` below makes the triggers as it does.

#![allow(clippy::unwrap_used)]

mod common;
mod triggers_b;

#[path = "heartbeat/support.rs"]
mod support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use common::world::{Tasks, Trace};
use sb_contracts::AppError;
use sb_contracts::daemon::daemon_types::{
    HeartbeatTriggerDef, ITrigger, TriggerMetadata, TriggerType,
};
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_contracts::traits::{TaskControl, TaskControlSubmitOptions, TaskListener};
use sb_daemon::daemon::heartbeat_loop::HeartbeatLoop;
use sb_daemon::daemon::heartbeat_parser::{TimeConfig, parse_heartbeat_file};
use sb_daemon::daemon::real_tree_guardian::{
    GuardianMessenger, RealTreeGuardian, RealTreeGuardianOptions, RealTreeVerifier, VerifierAnswer,
};
use sb_daemon::daemon::triggers::cron_trigger::CronTrigger;
use support::Rig;
use triggers_b::{at, set_time, world};

const MINUTE_MS: f64 = 60_000.0;
/// Two hours of one-minute heartbeat ticks: 24 occurrences of a 5-minute cron.
const TICKS: u32 = 120;

/// A task manager whose tasks finish at once, so overlap suppression never hides a fire.
struct Finishing(Rc<Tasks>);

impl TaskControl for Finishing {
    fn submit(
        &self,
        chat_id: String,
        channel_type: String,
        prompt: String,
        options: Option<TaskControlSubmitOptions>,
    ) -> Result<Task, AppError> {
        self.0.submit(chat_id, channel_type, prompt, options)
    }
    fn get_status(&self, id: String) -> Result<Option<Task>, AppError> {
        Ok(self.0.get_status(id)?.map(|mut task| {
            task.status = TaskStatus::Completed;
            task
        }))
    }
    fn list_active_tasks(&self, chat_id: String) -> Result<Vec<Task>, AppError> {
        self.0.list_active_tasks(chat_id)
    }
    fn list_all_active_tasks(&self) -> Result<Vec<Task>, AppError> {
        self.0.list_all_active_tasks()
    }
    fn fail(&self, task_id: String, error: String) -> Result<(), AppError> {
        self.0.fail(task_id, error)
    }
    fn has_active_foreground_tasks(&self) -> Result<bool, AppError> {
        Ok(false)
    }
    fn on(&self, event_name: &'static str, listener: TaskListener) {
        self.0.on(event_name, listener);
    }
    fn off(&self, event_name: &'static str, listener: &TaskListener) {
        self.0.off(event_name, listener);
    }
}

/// `loadDaemonTriggersStage` for the kinds these cases have: the shipped file has no trigger
/// today, the control has a cron one, and another kind would need its own arm.
fn load(rig: &Rig, content: &str) {
    let triggers = &rig.config.triggers;
    let times = TimeConfig {
        morning_hour: triggers.checklist_morning_hour,
        afternoon_hour: triggers.checklist_afternoon_hour,
        evening_hour: triggers.checklist_evening_hour,
    };
    for def in parse_heartbeat_file(content, Some(times)) {
        let trigger: Rc<dyn ITrigger> = match def {
            HeartbeatTriggerDef::Cron(def) => {
                if def.base.enabled == Some(false) {
                    continue;
                }
                let metadata = TriggerMetadata {
                    name: def.base.name,
                    description: def.base.action,
                    r#type: TriggerType::Cron,
                    cooldown_seconds: def.base.cooldown,
                };
                Rc::new(CronTrigger::new(metadata, &def.cron, Some(&rig.config.timezone)).unwrap())
            }
            other => panic!("the harness does not load this trigger: {other:?}"),
        };
        rig.registry.register(trigger).unwrap();
    }
}

struct Run {
    triggers: usize,
    prompts: Vec<String>,
    origins: Vec<String>,
    fired: Vec<String>,
}

/// Loads `content`, then runs the heartbeat for [`TICKS`] minutes. Returns what reached a
/// provider's doorstep.
async fn run_heartbeat(content: &str) -> Run {
    set_time(3.0, 2.0, 8.0, 0.0, 0.0);
    let start = at(3.0, 2.0, 8.0, 0.0, 0.0);
    let mut rig = Rig::new();
    rig.identity = false;
    load(&rig, content);
    let mut parts = rig.parts();
    parts.task_manager = Rc::new(Finishing(rig.tasks.clone()));
    let heartbeat = HeartbeatLoop::new(parts);
    heartbeat.start().unwrap();
    for minute in 1..=TICKS {
        let ahead = start + f64::from(minute) * MINUTE_MS - sb_rt::date_now();
        sb_rt::pass_virtual_time(ahead as u64);
        heartbeat.clone().tick().await.unwrap();
    }
    heartbeat.stop().unwrap();
    assert_eq!(
        rig.events.named("daemon:tick").len(),
        TICKS as usize,
        "every minute ticked"
    );
    Run {
        triggers: rig.registry.count(),
        prompts: rig.prompts(),
        origins: rig.submits("origin"),
        fired: rig
            .events
            .fired()
            .into_iter()
            .map(|e| e.trigger_name)
            .collect(),
    }
}

#[test]
fn open_no_task_and_fire_nothing_a_model_would_be_asked_about_for_two_hours_of_heartbeat() {
    world(async {
        // The repository root: where a source checkout's daemon reads HEARTBEAT.md.
        let shipped =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../HEARTBEAT.md");
        let content = std::fs::read_to_string(shipped).unwrap();

        let run = run_heartbeat(&content).await;

        assert_eq!(run.prompts, Vec::<String>::new());
        assert_eq!(run.fired, Vec::<String>::new());
    });
}

#[test]
fn control_the_same_harness_does_see_a_cron_triggers_tasks() {
    world(async {
        // Invented content, not the shipped file: a cron trigger whose action is a sentence.
        let fixture = [
            "# Daemon triggers",
            "",
            "### oven-log",
            "- type: cron",
            "- cron: */5 * * * *",
            "- action: Summarise the bakery oven log",
            "- cooldown: 300",
            "",
        ]
        .join("\n");

        let run = run_heartbeat(&fixture).await;

        assert_eq!(run.triggers, 1);
        // One task every five minutes for two hours, each one a model run.
        let every_fifth = (TICKS / 5) as usize;
        assert_eq!(run.prompts.len(), every_fifth);
        assert_eq!(run.prompts[0], "Summarise the bakery oven log");
        assert_eq!(run.origins[0], "daemon");
        assert_eq!(run.fired.len(), every_fifth);
    });
}

#[test]
fn the_guardian_opens_no_task_on_a_green_tree_and_one_task_naming_the_error_on_a_red_one() {
    world(async {
        let tasks = Rc::new(Tasks::new(Rc::new(Trace::default())));
        let notes: Rc<RefCell<Vec<String>>> = Rc::default();
        let red = Rc::new(Cell::new(false));
        let verified = Rc::new(Cell::new(0));
        let verify: RealTreeVerifier = {
            let (red, verified) = (red.clone(), verified.clone());
            Rc::new(move |_| {
                verified.set(verified.get() + 1);
                let answer = if red.get() {
                    VerifierAnswer {
                        ok: false,
                        ran: Some(true),
                        detail:
                            "Assets/Oven.cs(12,5): error CS0103: The name 'crust' does not exist"
                                .into(),
                    }
                } else {
                    VerifierAnswer {
                        ok: true,
                        ran: Some(true),
                        detail: "compile succeeded".into(),
                    }
                };
                Box::pin(std::future::ready(Ok(answer)))
            })
        };
        let messenger: GuardianMessenger = {
            let notes = notes.clone();
            Rc::new(move |_, text| {
                notes.borrow_mut().push(text.to_string_lossy());
                Box::pin(std::future::ready(Ok(())))
            })
        };
        let clock = Rc::new(Cell::new(0.0));
        let now = clock.clone();
        let guardian = RealTreeGuardian::new(RealTreeGuardianOptions {
            task_manager: Rc::new(Finishing(tasks.clone())),
            verify,
            play: None,
            project_root: "/projects/bakery".to_owned(),
            messenger: Some(messenger),
            chat_id: None,
            interval_ms: None,
            now: Some(Rc::new(move || now.get())),
            first_check_delay_ms: None,
            write_back_check_delay_ms: None,
        });
        let submits = || tasks.trace.submits.borrow().clone();

        for _ in 0..8 {
            clock.set(clock.get() + 15.0 * MINUTE_MS);
            guardian.tick(false).await.unwrap();
        }
        assert_eq!(verified.get(), 8);
        assert!(submits().is_empty());

        red.set(true);
        clock.set(clock.get() + 15.0 * MINUTE_MS);
        guardian.tick(false).await.unwrap();

        let submitted = submits();
        assert_eq!(submitted.len(), 1);
        let member = |key: &str| match &submitted[0] {
            sb_js::json::Value::Object(o) => o
                .get(key)
                .and_then(sb_js::json::Value::as_str)
                .map(|s| s.to_string_lossy())
                .unwrap(),
            _ => panic!("not a submit"),
        };
        assert!(member("prompt").contains("CS0103"));
        assert_eq!(member("origin"), "daemon");
        assert!(notes.borrow().iter().any(|note| note.contains("CS0103")));
    });
}
