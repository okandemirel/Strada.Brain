//! The process-list readers, the death notice, a crash loop under the real supervisor and boot
//! reports, as `rust/fixtures/sb-app/W10-UPD1/record-system.ts` recorded them.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods, clippy::string_slice)]

mod boot_drive;

use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::rc::Rc;

use boot_drive::{flag, get, list, object, report_value, snapshot_options, string, text};
use sb_app::core::auto_updater::{
    parse_lsof_cwd, parse_ps_runtime_processes, parse_windows_runtime_processes,
};
use sb_app::core::boot_report::{Surroundings, build_boot_report};
use sb_app::gateway::daemon::{Daemon, DaemonOptions, DaemonSurroundings, SystemProcess};
use sb_app::gateway::supervisor_death::{
    LastExit, SupervisorDeathOptions, SupervisorDeathReport, TelegramTarget,
    announce_supervisor_death, describe_supervisor_death, telegram_chat_ids_from_env,
};
use sb_config::config::config::{load_config, reset_config_cache};
use sb_js::json::{self, Value};
use sb_log::logger::create_logger;
use sb_log::runtime_paths::Env;
use sb_net::net::{Fetch, Headers, RequestInit, Response, Thrown};
use sb_replay::{Case, Outcome, TempDir, assert_replay};
use sb_rt::Task;
use sb_security::security::browser_security::FetchBody;

fn processes(lines: Vec<sb_app::core::auto_updater::ProcessLine>) -> Value {
    list(
        lines
            .into_iter()
            .map(|p| {
                object(vec![
                    ("pid", Value::Number(p.pid)),
                    ("command", string(&p.command)),
                ])
            })
            .collect(),
    )
}

struct Chats {
    statuses: Vec<f64>,
    requests: RefCell<Vec<String>>,
}

impl Fetch for Chats {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let body = match init.body {
            Some(FetchBody::Text(text)) => text,
            _ => String::new(),
        };
        let mut requests = self.requests.borrow_mut();
        let status = self.statuses[requests.len() % self.statuses.len()];
        requests.push(format!("{url} {body}"));
        let done = Task::pending();
        done.settle(if status == 0.0 {
            Err(Thrown::type_error("offline"))
        } else {
            Ok(Response::new(status, Headers::new(), None))
        });
        done
    }
}

fn report_of(value: &Value) -> SupervisorDeathReport {
    let last = get(value, "lastExit");
    SupervisorDeathReport {
        at: text(get(value, "at")),
        restarts: get(value, "restarts").as_number().unwrap(),
        max_restarts: get(value, "maxRestarts").as_number().unwrap(),
        last_exit: LastExit {
            code: get(last, "code").as_number(),
            signal: get(last, "signal").as_str().map(|s| s.to_string_lossy()),
        },
        entry_point: text(get(value, "entryPoint")),
        log_hint: text(get(value, "logHint")),
    }
}

fn announce(input: &Value) -> Value {
    let temp = TempDir::new().unwrap();
    let marker = Path::new(&temp.path()).join("a/b/marker.json");
    let strings =
        |k: &str| -> Vec<String> { get(input, k).as_array().unwrap().iter().map(text).collect() };
    let chats = Rc::new(Chats {
        statuses: get(input, "statuses")
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s.as_number().unwrap())
            .collect(),
        requests: RefCell::default(),
    });
    let report = report_of(get(input, "report"));
    let described = describe_supervisor_death(&report);
    let chat_ids = strings("chats");
    let options = SupervisorDeathOptions {
        marker_path: marker.to_str().unwrap().to_owned(),
        telegram: (!chat_ids.is_empty()).then(|| TelegramTarget {
            token: "tok".to_owned(),
            chat_ids,
        }),
        fetch: chats.clone(),
        timeout_ms: None,
    };
    let outcome =
        sb_rt::run(async move { announce_supervisor_death(report, options).await }).unwrap();
    let folder: Vec<Value> = fs::read_dir(marker.parent().unwrap())
        .unwrap()
        .map(|e| string(e.unwrap().file_name().to_str().unwrap()))
        .collect();
    object(vec![
        (
            "outcome",
            list(vec![
                Value::Bool(outcome.marker_written),
                Value::Number(outcome.telegram_attempted),
                Value::Number(outcome.telegram_delivered),
            ]),
        ),
        (
            "requests",
            list(chats.requests.borrow().iter().map(|r| string(r)).collect()),
        ),
        ("marker", string(&fs::read_to_string(&marker).unwrap())),
        ("folder", list(folder)),
        ("text", string(&described)),
    ])
}

/// The recorded runs need the `node` that runs the recordings.
fn crash_loop(input: &Value) -> Value {
    let temp = TempDir::new().unwrap();
    let root = sb_log::node_fs::canonicalize(temp.path()).unwrap();
    let root_text = root.to_str().unwrap().to_owned();
    let entry = root.join("child.cjs");
    fs::write(&entry, text(get(input, "script"))).unwrap();
    let runs = root.join("runs");
    let marker = root.join("marker.json");
    let mut env: Env = std::env::vars().collect();
    env.remove("TELEGRAM_BOT_TOKEN");
    env.insert("LOG_FILE".to_owned(), "the-log".to_owned());
    let process = Rc::new(SystemProcess::new(env, "node".to_owned(), Vec::new()));
    let marker_text = marker.to_str().unwrap().to_owned();
    let options = DaemonOptions {
        entry_point: Some(entry.to_str().unwrap().to_owned()),
        args: Some(vec![runs.to_str().unwrap().to_owned(), "start".to_owned()]),
        max_restarts: get(input, "maxRestarts").as_number(),
        base_delay: Some(5.0),
        max_delay: Some(8.0),
        platform: None,
    };
    let around = DaemonSurroundings {
        process: process.clone(),
        module_dir: root_text.clone(),
        marker_path: Rc::new(move || marker_text.clone()),
        fetch: Rc::new(Chats {
            statuses: vec![200.0],
            requests: RefCell::default(),
        }),
    };
    let watched = marker.clone();
    let running = sb_rt::run(async move {
        let daemon = Daemon::new(options, around);
        daemon.start().await.unwrap();
        while !watched.exists() {
            let tick: Task<()> = Task::pending();
            let done = tick.clone();
            sb_rt::set_timeout(10.0, move || done.settle(()));
            tick.await;
        }
        daemon.is_running()
    })
    .unwrap();
    let mut written = fs::read_to_string(&marker)
        .unwrap()
        .replace(&root_text.replace('\\', r"\\"), "$S");
    let at = written.find("\"at\": \"").unwrap() + 7;
    let end = at + written[at..].find('"').unwrap();
    written.replace_range(at..end, "AT");
    object(vec![
        ("runs", string(&fs::read_to_string(&runs).unwrap())),
        ("running", Value::Bool(running)),
        ("exitCode", Value::Number(f64::from(process.exit_code()))),
        ("marker", string(&written)),
    ])
}

fn boot(input: &Value) -> Value {
    let temp = TempDir::new().unwrap();
    let root = sb_log::node_fs::canonicalize(temp.path()).unwrap();
    let root_text = root.to_str().unwrap().to_owned();
    for dir in ["unity/Assets", "home", "install"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    let mut package = vec![];
    if flag(get(input, "deps")) == Some(true) {
        package.push(("dependencies", object(vec![("nodemailer", string("1"))])));
    }
    if flag(get(input, "scripts")) == Some(true) {
        package.push((
            "scripts",
            object(vec![
                ("test:pentest", string("x")),
                ("test:security", string("y")),
            ]),
        ));
    }
    fs::write(
        root.join("install/package.json"),
        json::stringify(&object(package)).unwrap(),
    )
    .unwrap();
    let mut env = Env::new();
    env.insert(
        "STRADA_HOME".to_owned(),
        sb_js::path::join(&[&root_text, "home"]),
    );
    env.insert(
        "ANTHROPIC_API_KEY".to_owned(),
        format!("sk-{}", "ant-api03-invented"),
    );
    env.insert(
        "UNITY_PROJECT_PATH".to_owned(),
        sb_js::path::join(&[&root_text, "unity"]),
    );
    if let Value::Object(envs) = get(input, "envs") {
        for (k, v) in envs.iter() {
            env.insert(k.to_string_lossy(), text(v));
        }
    }
    let surroundings = Surroundings {
        env: env.clone(),
        module_dir: format!("{root_text}/install/dist/core"),
    };
    let marker = surroundings.supervisor_death_marker_path();
    if let Some(body) = get(input, "marker").as_str() {
        fs::create_dir_all(Path::new(&marker).parent().unwrap()).unwrap();
        fs::write(&marker, body.to_string_lossy()).unwrap();
    }
    reset_config_cache();
    let config = load_config(Some(&env)).unwrap();
    let options = get(input, "options");
    let install = sb_js::path::join(&[&root_text, "install"]);
    let snapshot = snapshot_options(&config, surroundings, install, options, None);
    let notices = get(options, "startupNotices")
        .as_array()
        .map(|a| a.iter().map(text).collect());
    let report = build_boot_report(&snapshot, notices);
    let written = json::stringify(&report_value(&report))
        .unwrap()
        .to_string()
        .replace(&root_text.replace('\\', r"\\"), "$S");
    object(vec![
        ("report", string(&written)),
        ("markerLeft", Value::Bool(Path::new(&marker).exists())),
    ])
}

fn answer(case: &Case) -> Value {
    let input = &case.input;
    let listing = || text(input);
    match case.op.as_str() {
        "parsePsRuntimeProcesses" => processes(parse_ps_runtime_processes(&listing())),
        "parseWindowsRuntimeProcesses" => processes(parse_windows_runtime_processes(&listing())),
        "parseLsofCwd" => parse_lsof_cwd(&listing()).map_or(Value::Null, |c| string(&c)),
        "ids" => {
            let env: Env = match input {
                Value::Object(o) => o
                    .iter()
                    .map(|(k, v)| (k.to_string_lossy(), text(v)))
                    .collect(),
                _ => Env::new(),
            };
            telegram_chat_ids_from_env(&env).map_or(Value::Null, |t| {
                object(vec![
                    ("token", string(&t.token)),
                    (
                        "chatIds",
                        list(t.chat_ids.iter().map(|c| string(c)).collect()),
                    ),
                ])
            })
        }
        "announce" => announce(input),
        "daemon" => crash_loop(input),
        _ => boot(input),
    }
}

#[test]
fn the_recorded_system_cases_replay_equal() {
    let logs = TempDir::new().unwrap();
    create_logger("error", &format!("{}/log.txt", logs.path())).unwrap();
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-app/W10-UPD1/system.json");
    let report = assert_replay(&fixture, |case: &Case| Outcome::ok(answer(case)));
    assert!(report.total >= 150, "{report}");
}

/// Which signals there are is the system's own.
#[cfg(target_os = "linux")]
#[test]
fn the_recorded_signals_of_linux_replay_equal() {
    let logs = TempDir::new().unwrap();
    create_logger("error", &format!("{}/log.txt", logs.path())).unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-app/W10-UPD1/signals-linux.json");
    let report = assert_replay(&fixture, |case: &Case| Outcome::ok(answer(case)));
    assert!(report.total >= 19, "{report}");
}
