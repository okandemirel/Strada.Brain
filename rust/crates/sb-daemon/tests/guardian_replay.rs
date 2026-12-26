//! Scripted lives of the original real-tree guardian, replayed step by step.

#![allow(clippy::unwrap_used)]

mod w9dmn2;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_contracts::traits::{
    TaskControl, TaskControlSubmitOptions, TaskControlSubmitOptionsSupervisorMode,
};
use sb_contracts::{AppError, LocalFuture};
use sb_daemon::daemon::real_tree_guardian::{
    GuardianMessenger, RealTreeGuardian, RealTreeGuardianOptions, RealTreeVerifier, VerifierAnswer,
    compact_compile_detail, count_compile_errors,
};
use sb_js::JsString;
use sb_js::json::Value;
use sb_replay::{Case, Outcome, TempDir, number, object};
use w9dmn2::{
    BASE, advance, array, fixture, flag, logged, member, num, number_or_null, one, pair, some,
    string, task, text,
};

#[derive(Default)]
struct Shared {
    trace: RefCell<Vec<Value>>,
    tasks: RefCell<Vec<(String, Option<TaskStatus>)>>,
    last: RefCell<Option<String>>,
    foreground: Cell<bool>,
    messenger_fails: Cell<bool>,
    cancel_throws: Cell<bool>,
    messenger_delay: Cell<f64>,
    /// The call of the task manager that throws.
    throwing: RefCell<String>,
    verdict: RefCell<Value>,
    play_verdict: RefCell<Value>,
}

struct Manager(Rc<Shared>);

impl Manager {
    fn guard(&self, call: &str) -> Result<(), AppError> {
        if *self.0.throwing.borrow() == call {
            return Err(AppError::new(format!("{call} refused")));
        }
        Ok(())
    }

    fn status(&self, id: &str) -> Option<TaskStatus> {
        self.0
            .tasks
            .borrow()
            .iter()
            .find(|(known, _)| known == id)
            .and_then(|(_, status)| *status)
    }

    fn set(&self, id: &str, status: Option<TaskStatus>) {
        let mut tasks = self.0.tasks.borrow_mut();
        // A removed task frees its number, as the script's map does.
        if status.is_none() {
            tasks.retain(|(known, _)| known != id);
            return;
        }
        match tasks.iter_mut().find(|(known, _)| known == id) {
            Some(entry) => entry.1 = status,
            None => tasks.push((id.to_owned(), status)),
        }
    }
}

impl TaskControl for Manager {
    fn submit(
        &self,
        chat_id: String,
        channel_type: String,
        prompt: String,
        options: Option<TaskControlSubmitOptions>,
    ) -> Result<Task, AppError> {
        self.guard("submit")?;
        let id = format!("task-{}", self.0.tasks.borrow().len() + 1);
        *self.0.last.borrow_mut() = Some(id.clone());
        self.set(&id, Some(TaskStatus::Pending));
        let options = options.expect("the guardian always gives options");
        let mode = options.supervisor_mode.map(|mode| match mode {
            TaskControlSubmitOptionsSupervisorMode::Auto => text("auto"),
            TaskControlSubmitOptionsSupervisorMode::Off => text("off"),
        });
        self.0.trace.borrow_mut().push(one(
            "submit",
            object([
                ("chatId", text(chat_id)),
                ("channelType", text(channel_type)),
                ("prompt", text(prompt)),
                (
                    "options",
                    some([
                        ("origin", options.origin.map(|o| text(o.as_str()))),
                        ("triggerName", options.trigger_name.map(text)),
                        ("workspacePolicy", options.workspace_policy.map(text)),
                        ("supervisorMode", mode),
                    ]),
                ),
            ]),
        ));
        Ok(task(&id, TaskStatus::Pending))
    }

    fn get_status(&self, id: String) -> Result<Option<Task>, AppError> {
        self.0.trace.borrow_mut().push(one("getStatus", text(&id)));
        self.guard("getStatus")?;
        Ok(self.status(&id).map(|status| task(&id, status)))
    }

    fn list_active_tasks(&self, _chat_id: String) -> Result<Vec<Task>, AppError> {
        unreachable!("the guardian lists no tasks")
    }

    fn list_all_active_tasks(&self) -> Result<Vec<Task>, AppError> {
        unreachable!("the guardian lists no tasks")
    }

    fn fail(&self, _task_id: String, _error: String) -> Result<(), AppError> {
        unreachable!("the guardian fails no task")
    }

    fn cancel(&self, id: String) -> Result<(), AppError> {
        self.0.trace.borrow_mut().push(one("cancel", text(&id)));
        if self.0.cancel_throws.get() {
            return Err(AppError::new("already settled"));
        }
        if self.status(&id).is_some() {
            self.set(&id, Some(TaskStatus::Cancelled));
        }
        Ok(())
    }

    fn has_active_foreground_tasks(&self) -> Result<bool, AppError> {
        self.guard("foreground")?;
        Ok(self.0.foreground.get())
    }
}

fn verifier(shared: &Rc<Shared>, kind: &'static str) -> RealTreeVerifier {
    let shared = shared.clone();
    Rc::new(move |root: String| {
        shared.trace.borrow_mut().push(one(kind, text(root)));
        let answer = if kind == "verify" {
            shared.verdict.borrow().clone()
        } else {
            shared.play_verdict.borrow().clone()
        };
        let out: LocalFuture<'static, Result<VerifierAnswer, AppError>> = Box::pin(async move {
            sb_rt::start(wait(num(&answer, "delay").unwrap_or(0.0))).await;
            if let Some(error) = string(&answer, "throws") {
                return Err(AppError::new(error));
            }
            Ok(VerifierAnswer {
                ok: flag(&answer, "ok").unwrap_or(false),
                detail: member(&answer, "detail")
                    .as_str()
                    .cloned()
                    .unwrap_or_default(),
                ran: flag(&answer, "ran"),
            })
        });
        out
    })
}

fn guardian(spec: &Value, shared: &Rc<Shared>, start: f64) -> RealTreeGuardian {
    let options = member(spec, "options");
    let messenger: Option<GuardianMessenger> =
        (flag(options, "messenger") == Some(true)).then(|| {
            let shared = shared.clone();
            let out: GuardianMessenger = Rc::new(move |chat: String, note: JsString| {
                shared
                    .trace
                    .borrow_mut()
                    .push(one("note", pair(text(chat), Value::String(note))));
                let fails = shared.messenger_fails.get();
                let delay = shared.messenger_delay.get();
                let sent: LocalFuture<'static, Result<(), AppError>> = Box::pin(async move {
                    sb_rt::start(wait(delay)).await;
                    if fails {
                        return Err(AppError::new("send failed"));
                    }
                    Ok(())
                });
                sent
            });
            out
        });
    RealTreeGuardian::new(RealTreeGuardianOptions {
        task_manager: Rc::new(Manager(shared.clone())),
        verify: verifier(shared, "verify"),
        play: (flag(options, "play") == Some(true)).then(|| verifier(shared, "play")),
        project_root: string(spec, "root").unwrap(),
        messenger,
        chat_id: string(options, "chatId"),
        interval_ms: num(options, "intervalMs"),
        now: Some(Rc::new(move || BASE + (sb_rt::date_now() - start))),
        first_check_delay_ms: num(options, "firstCheckDelayMs"),
        write_back_check_delay_ms: num(options, "writeBackCheckDelayMs"),
    })
}

fn snapshot(guardian: &RealTreeGuardian) -> Value {
    let s = guardian.snapshot();
    some([
        ("lastPlayVerdict", Some(text(s.last_play_verdict.as_str()))),
        ("lastPlayDetail", Some(Value::String(s.last_play_detail))),
        ("lastPlayedAt", Some(number(s.last_played_at))),
        ("playFixAttempts", Some(number(s.play_fix_attempts))),
        ("projectRoot", Some(text(s.project_root))),
        ("lastVerdict", Some(text(s.last_verdict.as_str()))),
        ("lastCheckedAt", Some(number(s.last_checked_at))),
        ("lastErrorCount", s.last_error_count.map(number)),
        ("lastDetail", Some(Value::String(s.last_detail))),
        ("fixTaskId", s.fix_task_id.map(text)),
        ("fixTaskStartedAt", Some(number(s.fix_task_started_at))),
        ("fixAttempts", Some(number(s.fix_attempts))),
        ("maxFixAttempts", Some(number(s.max_fix_attempts))),
        ("bestErrorCount", s.best_error_count.map(number)),
        (
            "attemptsWithoutProgress",
            Some(number(s.attempts_without_progress)),
        ),
        ("escalated", Some(s.escalated.into())),
        ("blindStreak", Some(number(s.blind_streak))),
        ("nextVerifyAt", Some(number(s.next_verify_at))),
    ])
}

fn status(name: &str) -> TaskStatus {
    TaskStatus::parse(name).unwrap()
}

/// How late an answer comes: below 0 that many turns of the microtask queue, above 0 that many
/// milliseconds.
async fn wait(delay: f64) {
    if delay > 0.0 {
        sb_rt::sleep(delay).await;
    }
    for _ in 0..(-delay).max(0.0) as usize {
        sb_rt::yield_now().await;
    }
}

/// Looks that nobody waits for, beside a count of the microtask turns.
async fn looks(step: &Value, guardian: &RealTreeGuardian, shared: &Rc<Shared>) {
    let counted = shared.clone();
    sb_rt::start(async move {
        for turn in 0..12 {
            sb_rt::yield_now().await;
            let entry = one("turn", number(f64::from(turn)));
            counted.trace.borrow_mut().push(entry);
        }
    });
    for (k, ignore) in array(step, "ignore").iter().enumerate() {
        let (guardian, shared) = (guardian.clone(), shared.clone());
        let ignore = *ignore == Value::Bool(true);
        let look =
            sb_rt::start(async move { guardian.tick(ignore).await.map_err(|e| e.to_string()) });
        sb_rt::start(async move {
            let error = look.await.err();
            shared.trace.borrow_mut().push(some([
                ("looked", Some(number(k as f64))),
                ("error", error.map(text)),
            ]));
        });
    }
    for _ in 0..num(step, "turns").unwrap() as usize {
        sb_rt::yield_now().await;
    }
    let seen = one("snapshot", text(guardian.snapshot().last_verdict.as_str()));
    shared.trace.borrow_mut().push(seen);
}

async fn flush() {
    for _ in 0..60 {
        sb_rt::yield_now().await;
    }
}

async fn world(spec: Value, log: Rc<(String, Cell<usize>)>) -> Value {
    let start = sb_rt::date_now();
    let shared = Rc::new(Shared::default());
    *shared.verdict.borrow_mut() = object([
        ("ok", true.into()),
        ("ran", true.into()),
        ("detail", text("compile succeeded")),
    ]);
    *shared.play_verdict.borrow_mut() = object([
        ("ok", true.into()),
        ("ran", true.into()),
        ("detail", text("PLAY-THROUGH OK")),
    ]);
    let mut current = guardian(&spec, &shared, start);
    let mut out = Vec::new();
    logged(&log.0, &log.1);
    for step in array(&spec, "steps") {
        shared.trace.borrow_mut().clear();
        let mut error = None;
        match string(step, "op").unwrap().as_str() {
            "verify" => *shared.verdict.borrow_mut() = member(step, "verdict").clone(),
            "playVerdict" => *shared.play_verdict.borrow_mut() = member(step, "verdict").clone(),
            "start" => current.start(),
            "stop" => current.stop(),
            "restart" => {
                current.stop();
                current = guardian(&spec, &shared, start);
                current.start();
            }
            "tick" => {
                let ignore = flag(step, "ignoreForeground") == Some(true);
                let ticking = current.clone();
                let tick =
                    sb_rt::start(
                        async move { ticking.tick(ignore).await.map_err(|e| e.to_string()) },
                    );
                error = tick.await.err();
            }
            "looks" => {
                looks(step, &current, &shared).await;
                let last = shared.last.borrow().clone();
                if let (Some(id), Some(name)) = (last, string(step, "status")) {
                    Manager(shared.clone()).set(&id, Some(status(&name)));
                }
            }
            "status" => {
                let last = shared.last.borrow().clone();
                if let Some(id) = last {
                    Manager(shared.clone()).set(&id, string(step, "status").map(|s| status(&s)));
                }
            }
            "advance" => advance(num(step, "ms").unwrap()).await,
            "writeBack" => current.note_write_back(&string(step, "source").unwrap()),
            "foreground" => shared.foreground.set(flag(step, "value").unwrap()),
            "messengerFails" => shared.messenger_fails.set(flag(step, "value").unwrap()),
            "messengerDelay" => shared.messenger_delay.set(num(step, "value").unwrap()),
            "managerThrows" => {
                *shared.throwing.borrow_mut() = string(step, "value").unwrap();
            }
            "cancelThrows" => shared.cancel_throws.set(flag(step, "value").unwrap()),
            other => panic!("unknown step {other}"),
        }
        flush().await;
        out.push(some([
            ("trace", Some(Value::Array(shared.trace.borrow().clone()))),
            ("logs", Some(logged(&log.0, &log.1))),
            ("snapshot", Some(snapshot(&current))),
            ("error", error.map(text)),
        ]));
    }
    current.stop();
    Value::Array(out)
}

#[test]
fn the_recorded_lives_of_the_guardian() {
    replay(&["guardian.json", "guardian-late.json"]);
}

fn replay(files: &[&str]) {
    let dir = TempDir::new().unwrap();
    let file = dir.join("daemon.log");
    sb_log::logger::create_logger_with_console("debug", &file, Box::new(std::io::sink())).unwrap();
    let log = Rc::new((file, Cell::new(0)));

    let answer = |case: &Case| {
        let detail = || match member(&case.input, "detail") {
            Value::String(s) => s.clone(),
            _ => JsString::new(),
        };
        match case.op.as_str() {
            "compact" => match compact_compile_detail(&detail()) {
                Ok(out) => Outcome::Ok(Value::String(out)),
                Err(error) => Outcome::error("TypeError", error.to_string()),
            },
            "count" => match count_compile_errors(&detail()) {
                Ok(count) => Outcome::Ok(number_or_null(count)),
                Err(error) => Outcome::error("TypeError", error.to_string()),
            },
            "world" => {
                let spec = case.input.clone();
                let log = log.clone();
                Outcome::Ok(
                    sb_rt::run(async move {
                        sb_rt::use_virtual_time();
                        world(spec, log).await
                    })
                    .unwrap(),
                )
            }
            other => panic!("unknown op {other}"),
        }
    };
    for file in files {
        sb_replay::assert_replay(&fixture(file), answer);
    }
}
