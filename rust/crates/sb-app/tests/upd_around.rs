//! The daemon over a scripted `fork`, the launcher, boot reports and the sentences of updates, as
//! `rust/fixtures/sb-app/W10-UPD1/record-around.ts` recorded them.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod boot_drive;

use std::cell::{Cell, RefCell};
use std::fs;
use std::path::Path;
use std::rc::Rc;

use boot_drive::{flag, get, list, object, report_value, snapshot_options, string, text};
use sb_app::core::auto_updater::{AutoUpdater, UpdateError};
use sb_app::core::boot_report::{
    HealthStatus, Surroundings, build_boot_report, summarize_boot_report,
    summarize_capability_health,
};
use sb_app::core::launcher::{
    LauncherAction, LauncherMenuContext, Prompt, PromptError, RootLaunchOptions,
    build_launcher_menu, get_configured_default_channel, prompt_launcher_action,
    resolve_quick_launch_action,
};
use sb_app::core::update_history::{
    describe_ago, describe_rollback, describe_span, describe_update_event, describe_update_hold,
    describe_when,
};
use sb_app::gateway::daemon::{
    Daemon, DaemonChild, DaemonChildEvent, DaemonListener, DaemonOptions, DaemonProcess,
    DaemonSurroundings, SHUTDOWN_IPC_MESSAGE,
};
use sb_config::config::config::{load_config, reset_config_cache};
use sb_config::config::strada_deps::{
    StradaDepInstallSource, StradaDepsStatus, StradaFrameworkCheckout,
};
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_log::logger::{create_logger, get_log_ring_buffer, get_logger};
use sb_log::runtime_paths::Env;
use sb_net::net::{Fetch, RequestInit, Response, Thrown};
use sb_replay::{Case, Outcome, TempDir, assert_replay};
use sb_rt::{Task, date_now, set_immediate, sleep, use_virtual_time};

const NOW: f64 = 1_790_000_000_000.0;

type SentCallback = Box<dyn FnOnce(bool)>;

struct Child {
    nth: usize,
    connected: Cell<bool>,
    sent: RefCell<Option<SentCallback>>,
    said: Rc<Said>,
}

struct Said {
    t0: f64,
    lines: RefCell<Vec<String>>,
}

impl Said {
    fn say(&self, line: &str) {
        let line = format!("{} {line}", date_now() - self.t0);
        self.lines.borrow_mut().push(line);
    }
}

impl DaemonChild for Child {
    fn pid(&self) -> Option<i32> {
        Some(100 + i32::try_from(self.nth).unwrap())
    }
    fn kill(&self, signal: &str) {
        self.said.say(&format!("kill {} {signal}", self.nth));
    }
    fn connected(&self) -> bool {
        self.connected.get()
    }
    fn send_shutdown(&self, done: SentCallback) {
        self.said
            .say(&format!("send {} {SHUTDOWN_IPC_MESSAGE}", self.nth));
        *self.sent.borrow_mut() = Some(done);
    }
}

type Handler = (&'static str, Rc<dyn Fn()>);

struct Process {
    said: Rc<Said>,
    children: RefCell<Vec<(Rc<Child>, DaemonListener)>>,
    handlers: RefCell<Vec<Handler>>,
    exit_code: Cell<i32>,
}

impl DaemonProcess for Process {
    fn env(&self) -> Env {
        [("LOG_FILE".to_owned(), "the-log".to_owned())].into()
    }
    /// `process.platform`, as the recording's machine had it.
    fn platform(&self) -> String {
        if cfg!(windows) { "win32" } else { "linux" }.to_owned()
    }
    fn fork(
        &self,
        entry_point: &str,
        args: &[String],
        env: Env,
        listener: DaemonListener,
    ) -> Rc<dyn DaemonChild> {
        let nth = self.children.borrow().len();
        let args = Value::Array(args.iter().map(|a| string(a)).collect());
        self.said.say(&format!(
            "fork {nth} {entry_point} {} {}",
            json::stringify(&args).unwrap(),
            env["STRADA_DAEMON"]
        ));
        let child = Rc::new(Child {
            nth,
            connected: Cell::new(true),
            sent: RefCell::default(),
            said: self.said.clone(),
        });
        self.children.borrow_mut().push((child.clone(), listener));
        child
    }
    fn on_signal(&self, signal: &'static str, handler: Rc<dyn Fn()>) {
        self.handlers.borrow_mut().push((signal, handler));
    }
    fn set_exit_code(&self, code: i32) {
        self.exit_code.set(code);
    }
    fn exit(&self, code: i32) {
        self.said.say(&format!("leave {code}"));
    }
}

struct NoFetch;

impl Fetch for NoFetch {
    fn fetch(&self, _url: &str, _init: RequestInit) -> Task<Result<Response, Thrown>> {
        Task::pending()
    }
}

/// The moment the supervisor gave up, wherever it is named.
fn dated(text: &str) -> String {
    let mut out = text.to_owned();
    for before in ["stopped at ", "\"at\": \""] {
        if let Some(at) = out.find(before).map(|at| at + before.len()) {
            out.replace_range(at..at + "2026-01-01T00:00:00.000Z".len(), "AT");
        }
    }
    out
}

async fn flush() {
    for _ in 0..4 {
        set_immediate().await;
    }
}

async fn timeline(input: Value, marker: String) -> Value {
    use_virtual_time();
    let t0 = date_now();
    let said = Rc::new(Said {
        t0,
        lines: RefCell::default(),
    });
    let process = Rc::new(Process {
        said: said.clone(),
        children: RefCell::default(),
        handlers: RefCell::default(),
        exit_code: Cell::new(0),
    });
    let options = get(&input, "options");
    // Two entries alike in one millisecond are equal: this one is like no other.
    let first = format!("from here {marker}");
    get_logger().unwrap().info(first.as_str(), None).unwrap();
    let marker_path = marker.clone();
    let daemon = Daemon::new(
        DaemonOptions {
            entry_point: Some("/i/index.js".to_owned()),
            args: get(options, "args")
                .as_array()
                .map(|a| a.iter().map(text).collect()),
            max_restarts: get(options, "maxRestarts").as_number(),
            base_delay: get(options, "baseDelay").as_number(),
            max_delay: get(options, "maxDelay").as_number(),
            platform: get(options, "platform")
                .as_str()
                .map(|p| p.to_string_lossy()),
        },
        DaemonSurroundings {
            process: process.clone(),
            module_dir: "/i/dist/gateway".to_owned(),
            marker_path: Rc::new(move || marker_path.clone()),
            fetch: Rc::new(NoFetch),
        },
    );
    for op in get(&input, "ops").as_array().unwrap() {
        let op = op.as_array().unwrap();
        let child = || {
            let nth = op[1].as_number().unwrap() as usize;
            process.children.borrow().get(nth).cloned()
        };
        match text(&op[0]).as_str() {
            "start" => daemon.start().await.unwrap(),
            "stop" => {
                let said = said.clone();
                daemon.stop().react(move |stopped| {
                    stopped.clone().unwrap();
                    said.say("stopped");
                });
            }
            "advance" => {
                flush().await;
                sleep(op[1].as_number().unwrap()).await;
            }
            "signal" => {
                let handlers = process.handlers.borrow().clone();
                for (_, handler) in handlers.iter().filter(|(name, _)| *name == text(&op[1])) {
                    handler();
                }
            }
            "exit" => {
                if let Some((_, listener)) = child() {
                    listener(DaemonChildEvent::Exit {
                        code: op[2].as_number().map(|c| c as i64),
                        signal: op[3].as_str().map(|s| s.to_string_lossy()),
                    });
                }
            }
            "error" => {
                if let Some((_, listener)) = child() {
                    listener(DaemonChildEvent::Error(text(&op[2])));
                }
            }
            "connected" => {
                if let Some((child, _)) = child() {
                    child.connected.set(op[2] == Value::Bool(true));
                }
            }
            _ => {
                let done = child().and_then(|(child, _)| child.sent.take());
                if let Some(done) = done {
                    done(op[2] != Value::Bool(true));
                }
            }
        }
        flush().await;
        let shown: Vec<String> = op
            .iter()
            .map(|part| match part {
                Value::Null => String::new(),
                Value::String(s) => s.to_string_lossy(),
                other => json::stringify(other).unwrap(),
            })
            .collect();
        said.say(&format!(
            "{}: {}",
            shown.join(" "),
            if daemon.is_running() {
                "running"
            } else {
                "not running"
            }
        ));
    }
    let buffer = get_log_ring_buffer();
    let logs = buffer
        .iter()
        .skip_while(|e| e.message != first.as_str())
        .skip(1)
        .map(|e| {
            let meta = e
                .meta
                .as_ref()
                .map_or(Value::Null, |m| Value::Object(m.clone()));
            let meta = json::stringify(&meta).unwrap();
            string(&dated(&format!(
                "{} {} {meta}",
                e.level.name(),
                e.message.to_string_lossy()
            )))
        })
        .collect();
    let heard = |name: &str| {
        let handlers = process.handlers.borrow();
        Value::Number(handlers.iter().filter(|(n, _)| *n == name).count() as f64)
    };
    let events = said.lines.borrow().iter().map(|l| string(l)).collect();
    object(vec![
        ("events", list(events)),
        ("logs", list(logs)),
        (
            "marker",
            fs::read_to_string(&marker).map_or(Value::Null, |m| string(&dated(&m))),
        ),
        (
            "exitCode",
            Value::Number(f64::from(process.exit_code.get())),
        ),
        ("listening", list(vec![heard("SIGINT"), heard("SIGTERM")])),
    ])
}

fn action_value(action: &LauncherAction) -> Value {
    let kind = |k: &str| object(vec![("kind", string(k))]);
    match action {
        LauncherAction::Start {
            channel_type,
            daemon_mode,
        } => object(vec![
            ("kind", string("start")),
            ("channelType", string(channel_type)),
            ("daemonMode", Value::Bool(*daemon_mode)),
        ]),
        LauncherAction::Setup => kind("setup"),
        LauncherAction::Doctor => kind("doctor"),
        LauncherAction::Exit => kind("exit"),
    }
}

fn context_of(value: &Value) -> LauncherMenuContext {
    LauncherMenuContext {
        default_channel: text(get(value, "defaultChannel")),
        web_port: get(value, "webPort").as_number().unwrap(),
        dashboard_port: get(value, "dashboardPort").as_number().unwrap(),
    }
}

struct Terminal {
    said: RefCell<Vec<String>>,
    answers: RefCell<Vec<Value>>,
}

impl Prompt for Terminal {
    fn print(&self, line: &str) {
        self.said.borrow_mut().push(line.to_owned());
    }
    fn question(&self, prompt: &str) -> Task<Result<String, PromptError>> {
        self.said.borrow_mut().push(format!("? {prompt}"));
        let mut answers = self.answers.borrow_mut();
        // A talk that runs out takes the default.
        let answer = if answers.is_empty() {
            string("")
        } else {
            answers.remove(0)
        };
        let done = Task::pending();
        done.settle(match answer.as_str() {
            Some(line) => Ok(line.to_string_lossy()),
            None if text(get(&answer, "code")) == "ABORT_ERR" => Err(PromptError::Aborted),
            None => Err(PromptError::Other(text(get(&answer, "message")))),
        });
        done
    }
    fn close(&self) {
        self.said.borrow_mut().push("closed".to_owned());
    }
}

fn prompt(input: &Value) -> Value {
    let context = context_of(get(input, "context"));
    let terminal = Rc::new(Terminal {
        said: RefCell::default(),
        answers: RefCell::new(get(input, "talk").as_array().unwrap().to_vec()),
    });
    let shown = terminal.clone();
    let action = sb_rt::run(async move { prompt_launcher_action(&context, shown).await }).unwrap();
    let said = terminal.said.borrow().iter().map(|l| string(l)).collect();
    object(vec![
        ("said", list(said)),
        (
            "action",
            match action {
                Ok(action) => action_value(&action),
                Err(error) => object(vec![("threw", string(&error.to_string()))]),
            },
        ),
    ])
}

fn deps_of(value: &Value) -> Option<StradaDepsStatus> {
    let opt = |k: &str| get(value, k).as_str().cloned();
    let checkout = get(value, "modulesCheckout");
    Some(StradaDepsStatus {
        modules_installed: flag(value.get("modulesInstalled")?) == Some(true),
        modules_path: opt("modulesPath"),
        modules_version: get(value, "modulesVersion").clone(),
        modules_incomplete: opt("modulesIncomplete"),
        modules_unreferenced: opt("modulesUnreferenced").map(|s| s.to_string_lossy()),
        modules_checkout: checkout.get("path").map(|path| StradaFrameworkCheckout {
            path: text(path),
            source: if text(get(checkout, "source")) == "configured-path" {
                StradaDepInstallSource::ConfiguredPath
            } else {
                StradaDepInstallSource::SiblingCheckout
            },
            version: get(checkout, "version").clone(),
            commit: get(checkout, "commit")
                .as_str()
                .map(|c| c.to_string_lossy()),
        }),
        ..StradaDepsStatus::default()
    })
}

fn report(input: &Value) -> Value {
    let temp = TempDir::new().unwrap();
    let root = sb_log::node_fs::canonicalize(temp.path()).unwrap();
    let root = root.to_str().unwrap();
    for dir in ["unity/Assets", "home", "install/pentest/scripts"] {
        fs::create_dir_all(format!("{root}/{dir}")).unwrap();
    }
    if let Some(package) = get(input, "install").as_str() {
        let file = format!("{root}/install/package.json");
        fs::write(file, package.to_string_lossy()).unwrap();
    }
    let scripts = [
        "run-all-tests",
        "test-sast",
        "test-path-traversal",
        "test-command-injection",
        "test-ssrf",
    ];
    let held = get(input, "pentest").as_number().unwrap() as usize;
    for name in scripts.iter().take(held) {
        fs::write(format!("{root}/install/pentest/scripts/{name}.sh"), "").unwrap();
    }
    let mut env: Env = [
        ("STRADA_HOME".to_owned(), sb_js::path::join(&[root, "home"])),
        (
            "ANTHROPIC_API_KEY".to_owned(),
            format!("sk-{}", "ant-api03-invented"),
        ),
        (
            "UNITY_PROJECT_PATH".to_owned(),
            sb_js::path::join(&[root, "unity"]),
        ),
    ]
    .into();
    if let Value::Object(envs) = get(input, "envs") {
        for (k, v) in envs.iter() {
            env.insert(k.to_string_lossy(), text(v));
        }
    }
    let surroundings = Surroundings {
        env: env.clone(),
        module_dir: format!("{root}/install/dist/core"),
    };
    let marker = surroundings.supervisor_death_marker_path();
    if let Some(body) = get(input, "marker").as_str() {
        fs::create_dir_all(Path::new(&marker).parent().unwrap()).unwrap();
        fs::write(&marker, body.to_string_lossy()).unwrap();
    }
    reset_config_cache();
    let config = load_config(Some(&env)).unwrap();
    let options = get(input, "options");
    let deps = deps_of(get(options, "stradaDeps"));
    let install = sb_js::path::join(&[root, "install"]);
    let snapshot = snapshot_options(&config, surroundings, install, options, deps.as_ref());
    let notices = get(options, "startupNotices")
        .as_array()
        .map(|a| a.iter().map(text).collect());
    let report = build_boot_report(&snapshot, notices);
    let health = summarize_capability_health(&report.capabilities);
    let mut shown = vec![
        (
            "status",
            string(match health.status {
                HealthStatus::Pass => "pass",
                HealthStatus::Warn => "warn",
                HealthStatus::Fail => "fail",
            }),
        ),
        ("detail", string(&health.detail)),
    ];
    if let Some(fix) = &health.fix {
        shown.push(("fix", string(fix)));
    }
    let written = json::stringify(&report_value(&report)).unwrap();
    object(vec![
        // The report is JSON, which holds a folder as JSON writes it.
        (
            "report",
            string(&written.replace(&root.replace('\\', r"\\"), "$S")),
        ),
        ("markerLeft", Value::Bool(Path::new(&marker).exists())),
        ("summary", string(&summarize_boot_report(&report))),
        ("health", object(shown)),
    ])
}

fn said(sentence: Result<JsString, UpdateError>) -> Outcome {
    match sentence {
        Ok(sentence) => Outcome::ok(Value::String(sentence)),
        Err(error) => Outcome::error("TypeError", error.message().to_string_lossy()),
    }
}

fn answer(case: &Case) -> Outcome {
    let input = &case.input;
    let on = |k: &str| flag(get(input, k)) == Some(true);
    Outcome::ok(match case.op.as_str() {
        "timeline" => {
            let temp = TempDir::new().unwrap();
            let marker = temp.join("a/marker.json");
            sb_rt::run(timeline(input.clone(), marker)).unwrap()
        }
        "default" => {
            let mut env = Env::new();
            if let Some(spec) = input.as_str() {
                env.insert("DEFAULT_CHANNEL".to_owned(), spec.to_string_lossy());
            }
            string(&get_configured_default_channel(&env))
        }
        "quick" => resolve_quick_launch_action(RootLaunchOptions {
            daemon: flag(get(input, "daemon")),
            web: on("web"),
            terminal: on("terminal"),
            cli: on("cli"),
            telegram: on("telegram"),
            discord: on("discord"),
            slack: on("slack"),
            teams: on("teams"),
        })
        .map_or(Value::Null, |a| action_value(&a)),
        "menu" => list(
            build_launcher_menu(&context_of(input))
                .iter()
                .map(|e| {
                    let mut pairs = vec![("key", string(&e.key)), ("label", string(&e.label))];
                    if let Some(detail) = &e.detail {
                        pairs.push(("detail", string(detail)));
                    }
                    pairs.push(("action", action_value(&e.action)));
                    object(pairs)
                })
                .collect(),
        ),
        "prompt" => prompt(input),
        "report" => report(input),
        "newer" => {
            let pair = input.as_array().unwrap();
            Value::Bool(AutoUpdater::is_newer_version(
                &text(&pair[0]),
                &text(&pair[1]),
            ))
        }
        "version" => {
            AutoUpdater::parse_version_from_output(&text(input)).map_or(Value::Null, |v| string(&v))
        }
        "span" => {
            let ms = input.as_number().unwrap();
            list(vec![
                string(&describe_span(ms)),
                string(&describe_ago(ms)),
                string(&describe_when(NOW + ms, NOW)),
            ])
        }
        "rollback" => string(&describe_rollback(Some(input))),
        "hold" => return said(describe_update_hold(input, NOW)),
        _ => return said(describe_update_event(Some(input), NOW)),
    })
}

#[test]
fn the_recorded_surroundings_replay_equal() {
    let logs = TempDir::new().unwrap();
    create_logger("info", &format!("{}/log.txt", logs.path())).unwrap();
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-app/W10-UPD1/around.json");
    let report = assert_replay(&fixture, answer);
    assert!(report.total >= 600, "{report}");
}
