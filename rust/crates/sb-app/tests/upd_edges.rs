//! The updater at its edges, as `rust/fixtures/sb-app/W10-UPD1/record-edges.ts` recorded it from
//! `AutoUpdater` and `spawnWithTimeout`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods, clippy::string_slice)]
#![cfg(target_os = "linux")]

mod upd_drive;

use std::cell::{Cell, RefCell};
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use sb_app::core::auto_updater::{
    AutoUpdateConfig, AutoUpdater, AutoUpdaterOptions, BackgroundExecutorLike, Machine,
    SpawnWithTimeoutOptions, UpdateError, spawn_with_timeout,
};
use sb_app::core::channel_activity_registry::ChannelActivityRegistry;
use sb_config::config::config_types::UpdateChannel;
use sb_contracts::core::auto_updater::{RuntimeProcessInfo, UpdateCheckResult};
use sb_instance::core::runtime_lock::install_lock_path;
use sb_js::json::{self, Value};
use sb_log::logger::{create_logger, get_log_ring_buffer};
use sb_log::runtime_paths::Env;
use sb_proc::host::SystemHost;
use sb_replay::{Case, Outcome, TempDir, assert_replay};
use sb_rt::core::process_start_time::read_process_boot_start;
use sb_rt::{Task, date_now, set_immediate, sleep, use_virtual_time};
use upd_drive::{get, object, text};

struct Executor(Rc<Cell<bool>>);

impl BackgroundExecutorLike for Executor {
    fn has_running_tasks(&self) -> bool {
        self.0.get()
    }
}

/// The run's folder, clock and what its times are rounded to.
#[derive(Clone)]
struct Ground {
    root: PathBuf,
    t0: f64,
    /// A real run takes a moment, so its times are rounded to minutes.
    scripted: bool,
}

impl Ground {
    fn at(&self, rel: &str) -> PathBuf {
        match rel {
            "" => self.root.clone(),
            rel => self.root.join(rel),
        }
    }

    fn text(&self, rel: &str) -> String {
        self.at(rel).to_str().unwrap().to_owned()
    }

    /// `@NOW-5@`, `@PID@`, `@BOOT@` and `@ROOT@` in what a step writes.
    fn fill(&self, content: &str) -> String {
        let pid = std::process::id();
        let boot = read_process_boot_start(f64::from(pid)).unwrap_or_else(|| "none".to_owned());
        let mut out = content
            .replace("@ROOT@", self.root.to_str().unwrap())
            .replace("@PID@", &pid.to_string())
            .replace("@BOOT@", &boot);
        while let Some(at) = out.find("@NOW") {
            let end = at + 4 + out[at + 4..].find('@').unwrap();
            let by: f64 = match &out[at + 4..end] {
                "" => 0.0,
                by => by.parse().unwrap(),
            };
            out.replace_range(at..=end, &format!("{}", (self.t0 + by) as i64));
        }
        out
    }

    fn mask(&self, content: &str) -> String {
        let pid = std::process::id();
        let mut content = content.replace(&format!("PID {pid}"), "PID P");
        for open in ["\"pid\":[", "\"pid\":\"", "\"pid\":\" "] {
            content = content.replace(&format!("{open}{pid}"), &format!("{open}P"));
        }
        let here = std::env::current_dir().unwrap();
        let unit = if self.scripted { 1000.0 } else { 60_000.0 };
        let content = upd_drive::mask_in(&content, self.root.to_str().unwrap(), self.t0, unit);
        let mut parts = content.split("locks/");
        let mut out = parts.next().unwrap().to_owned();
        for part in parts {
            let key = part.bytes().take_while(u8::is_ascii_hexdigit).count();
            out.push_str(if key >= 16 { "locks/H" } else { "locks/" });
            out.push_str(if key >= 16 { &part[16..] } else { part });
        }
        out.replace(here.to_str().unwrap(), "$C")
    }

    fn apply(&self, steps: &Value) {
        for step in steps.as_array().unwrap_or_default() {
            let (kind, rel) = (text(get(step, "t")), text(get(step, "p")));
            let full = if kind == "lock" {
                PathBuf::from(install_lock_path(
                    &self.text("state"),
                    &self.text(&rel),
                    "update",
                ))
            } else {
                self.at(&rel)
            };
            if kind != "rm" {
                fs::create_dir_all(full.parent().unwrap()).unwrap();
            }
            match kind.as_str() {
                "file" | "lock" => {
                    fs::write(&full, self.fill(&text(get(step, "c")))).unwrap();
                }
                "dir" => fs::create_dir_all(&full).unwrap(),
                "link" => symlink(self.fill(&text(get(step, "to"))), &full).unwrap(),
                _ if full.is_dir() && !full.is_symlink() => fs::remove_dir_all(&full).unwrap(),
                _ => drop(fs::remove_file(&full)),
            }
            if let Some(mode) = get(step, "m").as_number() {
                fs::set_permissions(&full, fs::Permissions::from_mode(mode as u32)).unwrap();
            }
        }
    }

    fn tree(&self, dir: &Path, rel: &str, out: &mut Vec<String>) {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        for name in names {
            let full = dir.join(&name);
            let at = if rel.is_empty() {
                name
            } else {
                format!("{rel}/{name}")
            };
            let found = fs::symlink_metadata(&full).unwrap();
            let mode = found.permissions().mode() & 0o7777;
            let shown = upd_drive::keyed(&at);
            if found.is_symlink() {
                let to = fs::read_link(&full).unwrap();
                out.push(format!("{shown} -> {}", self.mask(to.to_str().unwrap())));
            } else if found.is_dir() {
                out.push(format!("{shown}/ {mode:o}"));
                self.tree(&full, &at, out);
            } else {
                let held = String::from_utf8_lossy(&fs::read(&full).unwrap()).into_owned();
                out.push(format!("{shown} {mode:o} {}", self.mask(&held)));
            }
        }
    }
}

fn config_of(value: &Value) -> AutoUpdateConfig {
    let number = |k: &str| get(value, k).as_number();
    let flag = |k: &str, usual: bool| match get(value, k) {
        Value::Bool(b) => *b,
        _ => usual,
    };
    AutoUpdateConfig {
        enabled: flag("enabled", true),
        interval_hours: number("intervalHours").unwrap_or(4.0),
        idle_timeout_min: 5.0,
        channel: if text(get(value, "channel")) == "latest" {
            UpdateChannel::Latest
        } else {
            UpdateChannel::Stable
        },
        notify: flag("notify", true),
        auto_restart: flag("autoRestart", false),
        auto_restart_delay_ms: number("autoRestartDelayMs"),
        build_timeout_min: None,
    }
}

/// The scripted runner: an answer may take its time and change files before it comes.
fn runner(
    ground: &Ground,
    answers: &Value,
    calls: &Rc<RefCell<Vec<String>>>,
) -> Rc<sb_app::core::auto_updater::CommandRunner> {
    let answers = Rc::new(RefCell::new(answers.as_array().unwrap().to_vec()));
    let (ground, calls) = (ground.clone(), calls.clone());
    Rc::new(move |cmd, args, timeout, cwd| {
        let line = format!("{cmd} {}", args.join(" "));
        calls.borrow_mut().push(ground.mask(&format!(
            "{} {line} | {timeout} | {}",
            date_now() - ground.t0,
            cwd.unwrap_or("-")
        )));
        let mut answers = answers.borrow_mut();
        let found = answers
            .iter()
            .position(|a| line.contains(&text(get(a, "match"))));
        let answer = found.map(|at| {
            let answer = answers[at].clone();
            let kind = get(&answer, "match");
            if answers[at + 1..].iter().any(|a| get(a, "match") == kind) {
                answers.remove(at);
            }
            answer
        });
        let ground = ground.clone();
        sb_rt::start(async move {
            let Some(answer) = answer else {
                return Ok(String::new());
            };
            if let Some(delay) = get(&answer, "delay").as_number() {
                sleep(delay).await;
            }
            ground.apply(get(&answer, "steps"));
            match get(&answer, "err").as_str() {
                Some(message) => Err(UpdateError::new(message.to_string_lossy())),
                None => Ok(ground.fill(&text(get(&answer, "ok")))),
            }
        })
    })
}

fn check_value(r: UpdateCheckResult) -> Value {
    let opt = |v: Option<String>| v.map_or(Value::Null, |v| Value::from(v.as_str()));
    let mut pairs = vec![
        ("available".to_owned(), Value::Bool(r.available)),
        (
            "currentVersion".to_owned(),
            Value::from(r.current_version.as_str()),
        ),
        (
            "latestVersion".to_owned(),
            r.latest_version.unwrap_or(Value::Null),
        ),
    ];
    if let Some(revision) = r.latest_revision {
        pairs.push(("latestRevision".to_owned(), opt(revision)));
    }
    pairs.push(("error".to_owned(), opt(r.error)));
    if let Some(held) = r.held_back {
        pairs.push(("heldBack".to_owned(), Value::from(held.as_str())));
    }
    object(pairs)
}

fn runtime_value(r: &RuntimeProcessInfo) -> Value {
    object(vec![
        ("pid".to_owned(), Value::Number(r.pid)),
        ("command".to_owned(), Value::from(r.command.as_str())),
        (
            "cwd".to_owned(),
            r.cwd.as_deref().map_or(Value::Null, Value::from),
        ),
    ])
}

async fn act(updater: AutoUpdater, name: String) -> Result<Value, UpdateError> {
    Ok(match name.as_str() {
        "check" => check_value(updater.check_for_update().await),
        "update" => Value::Bool(updater.perform_update().await?),
        "tick" => check_value(updater.request_immediate_check().await?),
        "notice" => updater
            .get_post_update_notice()
            .await?
            .map_or(Value::Null, |n| Value::from(n.to_string_lossy().as_str())),
        "inspect" => {
            let found = updater.inspect_local_runtimes().await?;
            object(vec![
                (
                    "installRoot".to_owned(),
                    Value::from(found.install_root.as_str()),
                ),
                (
                    "runtimes".to_owned(),
                    Value::Array(found.runtimes.iter().map(runtime_value).collect()),
                ),
                (
                    "matchingRuntime".to_owned(),
                    found
                        .matching_runtime
                        .as_ref()
                        .map_or(Value::Null, runtime_value),
                ),
            ])
        }
        "init" => {
            updater.init().await?;
            Value::Null
        }
        "schedule" => {
            updater.schedule_checks();
            Value::Null
        }
        "shutdown" => {
            updater.shutdown();
            Value::Null
        }
        "acquire" => Value::Bool(updater.acquire_lock()?),
        "release" => {
            updater.release_lock();
            Value::Null
        }
        "lockedOut" => Value::Bool(updater.was_locked_out()),
        "records" => Value::from(updater.get_update_records_root().as_str()),
        "method" => Value::from(updater.detect_install_method().as_str()),
        other => panic!("no act named {other}"),
    })
}

fn strings(list: &[String]) -> Value {
    Value::Array(list.iter().map(|s| Value::from(s.as_str())).collect())
}

async fn updater_case(input: Value, root: PathBuf) -> Value {
    let scripted = get(&input, "answers").as_array().is_some();
    if scripted {
        use_virtual_time();
    }
    let ground = Ground {
        root,
        t0: date_now(),
        scripted,
    };
    ground.apply(get(&input, "setup"));

    let mut env = Env::new();
    let path = std::env::var("PATH").unwrap();
    env.insert(
        "PATH".to_owned(),
        if scripted {
            path
        } else {
            format!("{}/bin:/usr/bin:/bin", ground.text(""))
        },
    );
    if let Value::Object(more) = get(&input, "env") {
        for (name, value) in more.iter() {
            env.insert(name.to_string_lossy(), ground.fill(&text(value)));
        }
    }

    let calls: Rc<RefCell<Vec<String>>> = Rc::default();
    let kills: Rc<RefCell<Vec<String>>> = Rc::default();
    let notices: Rc<RefCell<Vec<String>>> = Rc::default();
    let running: Rc<Cell<bool>> = Rc::default();
    let registry = Rc::new(ChannelActivityRegistry::new(Some(0.0), None, None));
    let install = ground.text(&text(get(&input, "install")));
    let health = get(&input, "health").as_str().map(|h| h.to_string_lossy());
    let daemon = matches!(get(&input, "daemon"), Value::Bool(true));
    let global = get(&input, "global")
        .as_str()
        .map(|g| ground.text(&g.to_string_lossy()));
    let runtimes: Option<Vec<RuntimeProcessInfo>> =
        get(&input, "runtimes").as_array().map(|list| {
            list.iter()
                .map(|r| RuntimeProcessInfo {
                    pid: get(r, "pid").as_number().unwrap(),
                    command: text(get(r, "command")),
                    cwd: get(r, "cwd").as_str().map(|c| c.to_string_lossy()),
                })
                .collect()
        });
    let mut options = AutoUpdaterOptions {
        install_root: Some(install.clone()),
        state_root: get(&input, "state")
            .as_str()
            .map(|s| ground.text(&s.to_string_lossy())),
        is_daemon_process: Some(Rc::new(move || daemon)),
        ..AutoUpdaterOptions::default()
    };
    if scripted {
        options.global_npm_root_resolver = Some(Rc::new(move || global.clone()));
        options.command_runner = Some(runner(&ground, get(&input, "answers"), &calls));
    }
    if !matches!(get(&input, "realHealth"), Value::Bool(true)) {
        options.health_checker = Some(Rc::new(move || {
            let health = health.clone();
            sb_rt::start(async move { health.map_or(Ok(()), |m| Err(UpdateError::new(m))) })
        }));
    }
    if let Some(runtimes) = runtimes {
        options.runtime_inspector = Some(Rc::new(move || {
            let runtimes = runtimes.clone();
            sb_rt::start(async move { Ok(runtimes) })
        }));
    }
    let killed = (kills.clone(), ground.t0);
    let updater = AutoUpdater::new(
        config_of(get(&input, "config")),
        registry.clone(),
        Rc::new(Executor(running.clone())),
        Machine {
            env,
            host: Rc::new(SystemHost::with_exec_path(ground.text("bin/node"))),
            pid: f64::from(std::process::id()),
            module_dir: format!("{install}/dist/core"),
            terminate_self: Rc::new(move || {
                let line = format!("SIGTERM at {}", date_now() - killed.1);
                killed.0.borrow_mut().push(line);
            }),
        },
        options,
    );
    updater.set_notify_fn({
        let (notices, ground) = (notices.clone(), ground.clone());
        move |message| {
            let at = if ground.scripted {
                (date_now() - ground.t0).to_string()
            } else {
                "-".to_owned()
            };
            let line = format!("{at} {}", ground.mask(&message.to_string_lossy()));
            notices.borrow_mut().push(line);
        }
    });

    let last = get_log_ring_buffer().last().cloned();
    let results: Rc<RefCell<Vec<Value>>> = Rc::default();
    let shown = {
        let ground = ground.clone();
        move |outcome: Result<Value, UpdateError>| match outcome {
            Ok(value) => Value::from(ground.mask(&json::stringify(&value).unwrap()).as_str()),
            Err(error) => object(vec![(
                "threw".to_owned(),
                Value::from(ground.mask(&error.message().to_string_lossy()).as_str()),
            )]),
        }
    };
    for op in get(&input, "ops").as_array().unwrap() {
        let (name, argument) = match op.as_array() {
            Some([name, argument]) => (text(name), argument.clone()),
            _ => (text(op), Value::Null),
        };
        match name.as_str() {
            "advance" => {
                let ms = argument.as_number().unwrap();
                if ms > 0.0 {
                    sleep(ms).await;
                }
                for _ in 0..4 {
                    set_immediate().await;
                }
            }
            "busy" => running.set(argument == Value::Bool(true)),
            "do" => ground.apply(&argument),
            "chat" => {
                registry.record_activity("web", "chat");
                results.borrow_mut().push(Value::from("null"));
            }
            "quiet" => {
                if let Err(error) = act(updater.clone(), text(&argument)).await {
                    results.borrow_mut().push(shown(Err(error)));
                }
            }
            "start" => {
                let slot = results.borrow().len();
                results.borrow_mut().push(Value::from("unsettled"));
                let task: Task<Result<Value, UpdateError>> =
                    sb_rt::start(act(updater.clone(), text(&argument)));
                let (results, shown) = (results.clone(), shown.clone());
                task.react(move |outcome| {
                    if let Some(slot) = results.borrow_mut().get_mut(slot) {
                        *slot = shown(outcome.clone());
                    }
                });
            }
            _ => {
                let outcome = act(updater.clone(), name).await;
                results.borrow_mut().push(shown(outcome));
            }
        }
    }
    updater.shutdown();
    if scripted {
        for _ in 0..4 {
            set_immediate().await;
        }
    }
    let buffer = get_log_ring_buffer();
    let from = last.map_or(0, |last| {
        buffer
            .iter()
            .rposition(|e| *e == last)
            .map_or(0, |at| at + 1)
    });
    let logs: Vec<String> = buffer[from..]
        .iter()
        .map(|e| {
            let meta = e
                .meta
                .as_ref()
                .map_or(Ok("null".to_owned()), |m| {
                    json::stringify(&Value::Object(m.clone()))
                })
                .unwrap();
            ground.mask(&format!(
                "{} {} {meta}",
                e.level.name(),
                e.message.to_string_lossy()
            ))
        })
        .collect();
    let mut left = Vec::new();
    ground.tree(&ground.root, "", &mut left);
    let results = results.borrow().clone();
    object(vec![
        ("calls".to_owned(), strings(&calls.borrow())),
        ("results".to_owned(), Value::Array(results)),
        ("notices".to_owned(), strings(&notices.borrow())),
        ("kills".to_owned(), strings(&kills.borrow())),
        ("logs".to_owned(), strings(&logs)),
        ("left".to_owned(), strings(&left)),
    ])
}

async fn spawn_case(input: Value) -> Value {
    let args: Vec<String> = get(&input, "args")
        .as_array()
        .unwrap()
        .iter()
        .map(text)
        .collect();
    let cwd = get(&input, "cwd").as_str().map(|c| c.to_string_lossy());
    let env: Env = std::env::vars().collect();
    let outcome = spawn_with_timeout(
        Rc::new(SystemHost::default()),
        &env,
        &text(get(&input, "cmd")),
        &args,
        get(&input, "timeout").as_number().unwrap(),
        cwd.as_deref(),
        SpawnWithTimeoutOptions {
            kill_grace_ms: get(&input, "grace").as_number(),
            platform: None,
        },
    )
    .await;
    let (key, said) = match outcome {
        Ok(out) if sb_js::len16(&out) > 5000 => ("ok", format!("{} units", sb_js::len16(&out))),
        Ok(out) => ("ok", out),
        // Not as text: the cut may leave half a character.
        Err(error) => return object(vec![("err".to_owned(), Value::String(error.message()))]),
    };
    object(vec![(key.to_owned(), Value::from(said.as_str()))])
}

#[test]
fn the_recorded_edges_replay_equal() {
    let logs = TempDir::new().unwrap();
    create_logger("info", &format!("{}/log.txt", logs.path())).unwrap();
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-app/W10-UPD1/edges.json");
    let report = assert_replay(&fixture, |case: &Case| {
        let input = case.input.clone();
        if case.op == "spawn" {
            return Outcome::ok(sb_rt::run(spawn_case(input)).unwrap());
        }
        let temp = TempDir::new().unwrap();
        let root = sb_log::node_fs::canonicalize(temp.path()).unwrap();
        Outcome::ok(sb_rt::run(updater_case(input, root)).unwrap())
    });
    assert!(report.total >= 350, "{report}");
}
