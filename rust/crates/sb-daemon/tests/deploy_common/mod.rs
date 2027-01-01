//! What the deployment test files share: a project on disk, scripted children in place of
//! `child_process`, a logger that keeps what it is told and a `daemon.db`.

// Each test file uses what it needs.
#![allow(dead_code, clippy::unwrap_used)]

pub mod masks;
#[cfg(windows)]
pub mod win_sh;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::future::Future;
use std::rc::Rc;

use sb_contracts::config::subsystem_config_types::{DeploymentConfig, DeploymentUrgency};
use sb_daemon::daemon::deployment::deployment_types::DeployError;
use sb_daemon::daemon::deployment::logger::{DeployLogger, Logged};
use sb_js::JsString;
use sb_js::json::Value;
use sb_log::{Meta, MetaValue};
use sb_proc::host::{Child, ChildEvent, ExitStatus, Host, Listener, ProcError, SpawnSpec};
use sb_replay::TempDir;

pub fn config() -> DeploymentConfig {
    DeploymentConfig {
        enabled: true,
        script_path: Some("scripts/deploy.sh".to_owned()),
        test_command: "npm test".to_owned(),
        target_branch: "main".to_owned(),
        require_clean_git: true,
        test_timeout_ms: 300_000.0,
        execution_timeout_ms: 600_000.0,
        cooldown_minutes: 30.0,
        notification_urgency: DeploymentUrgency::High,
        post_script_path: None,
        rollback_script_path: None,
    }
}

/// Runs one case on the runtime with a clock that passes only when nothing can run.
pub fn world(case: impl Future<Output = ()> + 'static) {
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        case.await;
    })
    .unwrap();
}

/// Runs one case in real time, for real processes.
pub fn real(case: impl Future<Output = ()> + 'static) {
    sb_rt::run(case).unwrap();
}

/// A project folder with `scripts/<name>` shell scripts.
pub struct Project(pub TempDir);

impl Project {
    pub fn new() -> Project {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir(dir.join("scripts")).unwrap();
        Project(dir)
    }

    pub fn root(&self) -> String {
        self.0.path()
    }

    pub fn script(&self, name: &str, body: &str, executable: bool) -> String {
        let file = sb_js::path::join(&[&self.root(), "scripts", name]);
        script_at(&file, body, executable)
    }

    pub fn has(&self, name: &str) -> bool {
        std::path::Path::new(&self.0.join(name)).exists()
    }
}

/// On Windows a mode without the execute bit changes nothing.
pub fn script_at(file: &str, body: &str, executable: bool) -> String {
    std::fs::write(file, format!("#!/bin/sh\n{body}\n")).unwrap();
    let mode = if executable { 0o755 } else { 0o644 };
    sb_log::node_fs::set_mode(file, mode).unwrap();
    file.to_owned()
}

/// What one scripted child does.
pub enum Script {
    /// Output, then `close`, 5 ms after the spawn.
    Close {
        stdout: String,
        stderr: String,
        code: Option<i64>,
        signal: Option<String>,
    },
    /// An `error` event 5 ms after the spawn, and nothing else.
    Fail(String),
    /// Nothing until the case says so.
    Hold,
}

pub fn exits(code: i64) -> Script {
    says("", "", code)
}

pub fn says(stdout: &str, stderr: &str, code: i64) -> Script {
    Script::Close {
        stdout: stdout.to_owned(),
        stderr: stderr.to_owned(),
        code: Some(code),
        signal: None,
    }
}

#[derive(Default)]
pub struct FakeHost {
    pub scripts: RefCell<VecDeque<Script>>,
    pub spawned: RefCell<Vec<SpawnSpec>>,
    pub listeners: RefCell<Vec<Listener>>,
    /// Signals sent through `child.kill`, and to process groups.
    pub killed: Rc<RefCell<Vec<String>>>,
}

impl FakeHost {
    pub fn with(scripts: impl IntoIterator<Item = Script>) -> Rc<FakeHost> {
        let host = FakeHost::default();
        host.scripts.borrow_mut().extend(scripts);
        Rc::new(host)
    }

    pub fn close(&self, child: usize, code: Option<i64>, signal: Option<&str>) {
        let listener = self.listeners.borrow()[child].clone();
        listener(ChildEvent::Close(ExitStatus {
            code,
            signal: signal.map(str::to_owned),
        }));
    }
}

struct FakeChild(Rc<RefCell<Vec<String>>>);

impl Child for FakeChild {
    fn pid(&self) -> Option<i32> {
        Some(12345)
    }
    fn kill(&self, signal: &str) -> bool {
        self.0.borrow_mut().push(signal.to_owned());
        true
    }
}

impl Host for FakeHost {
    fn platform(&self) -> String {
        "linux".to_owned()
    }
    fn env(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    fn exec_path(&self) -> String {
        "/usr/bin/node".to_owned()
    }
    fn exists(&self, _path: &str) -> bool {
        false
    }
    fn now(&self) -> f64 {
        sb_rt::date_now()
    }
    fn spawn(&self, spec: SpawnSpec, listener: Listener) -> Result<Rc<dyn Child>, ProcError> {
        self.spawned.borrow_mut().push(spec);
        self.listeners.borrow_mut().push(listener.clone());
        let script = self.scripts.borrow_mut().pop_front();
        match script.expect("no script for this spawn") {
            Script::Close {
                stdout,
                stderr,
                code,
                signal,
            } => {
                sb_rt::set_timeout(5.0, move || {
                    if !stdout.is_empty() {
                        listener(ChildEvent::Stdout(stdout.into_bytes()));
                    }
                    if !stderr.is_empty() {
                        listener(ChildEvent::Stderr(stderr.into_bytes()));
                    }
                    listener(ChildEvent::Close(ExitStatus { code, signal }));
                });
            }
            Script::Fail(message) => {
                sb_rt::set_timeout(5.0, move || {
                    listener(ChildEvent::Error(ProcError::System {
                        message,
                        code: "ENOENT".to_owned(),
                    }));
                });
            }
            Script::Hold => {}
        }
        Ok(Rc::new(FakeChild(Rc::clone(&self.killed))))
    }
    fn kill(&self, _pid: f64, signal: &str) -> bool {
        self.killed.borrow_mut().push(signal.to_owned());
        true
    }
}

/// Microtask turns since the last [`Turns::restart`], and `None` once they are over.
#[derive(Default)]
pub struct Turns {
    counting: Cell<u64>,
    turn: Cell<Option<u32>>,
}

impl Turns {
    pub fn restart(self: &Rc<Self>) {
        self.turn.set(Some(0));
        let mine = self.counting.get() + 1;
        self.counting.set(mine);
        let this = Rc::clone(self);
        sb_rt::detach("turns", async move {
            for turn in 1..=60 {
                sb_rt::yield_now().await;
                if this.counting.get() != mine {
                    return Ok(());
                }
                this.turn.set(Some(turn));
            }
            this.turn.set(None);
            Ok(())
        });
    }

    pub fn stop(&self) {
        self.counting.set(self.counting.get() + 1);
        self.turn.set(None);
    }

    pub fn value(&self) -> Value {
        self.turn
            .get()
            .map_or_else(|| text("later"), |turn| Value::Number(f64::from(turn)))
    }
}

#[derive(Default)]
pub struct Logs {
    pub lines: RefCell<Vec<(&'static str, JsString, Option<Meta>)>>,
    /// The turn each line came in.
    pub heard: RefCell<Vec<Value>>,
    pub turns: Rc<Turns>,
    /// Parts of messages the logger throws at, once it has the line.
    pub refuses: RefCell<Vec<String>>,
}

impl Logs {
    fn keep(&self, level: &'static str, message: JsString, meta: Option<Meta>) -> Logged {
        let said = message.to_string_lossy();
        self.heard.borrow_mut().push(self.turns.value());
        self.lines.borrow_mut().push((level, message, meta));
        if self.refuses.borrow().iter().any(|part| said.contains(part)) {
            return Err(DeployError::new("the log is full"));
        }
        Ok(())
    }

    /// The meta of the first `level` line saying `message`.
    pub fn meta(&self, level: &str, message: &str) -> Option<Vec<(String, Value)>> {
        let lines = self.lines.borrow();
        let line = lines
            .iter()
            .find(|line| line.0 == level && line.1.to_string_lossy() == message)?;
        Some(line.2.as_ref().map_or_else(Vec::new, |meta| {
            meta.iter()
                .map(|(key, value)| match value {
                    MetaValue::Data(value) => (key.to_string_lossy(), value.clone()),
                    _ => (key.to_string_lossy(), Value::Undefined),
                })
                .collect()
        }))
    }
}

impl DeployLogger for Logs {
    fn debug(&self, message: &str, meta: Option<Meta>) -> Logged {
        self.keep("debug", message.into(), meta)
    }
    fn info(&self, message: &str, meta: Option<Meta>) -> Logged {
        self.keep("info", message.into(), meta)
    }
    fn warn(&self, message: &str, meta: Option<Meta>) -> Logged {
        self.keep("warn", message.into(), meta)
    }
    fn error(&self, message: &str, meta: Option<Meta>) -> Logged {
        self.keep("error", message.into(), meta)
    }
    fn warn_units(&self, message: JsString) -> Logged {
        self.keep("warn", message, None)
    }
}

pub fn logs() -> Rc<Logs> {
    Rc::default()
}

pub fn text(value: &str) -> Value {
    Value::String(value.into())
}
