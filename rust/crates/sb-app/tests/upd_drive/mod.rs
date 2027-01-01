//! The updater on a scripted install: the Rust side of
//! `rust/fixtures/sb-app/W10-UPD1/drive.ts`.

// Helpers of a test file are test code, which may unwrap. Not every test uses every helper.
#![allow(
    clippy::unwrap_used,
    clippy::disallowed_methods,
    clippy::string_slice,
    dead_code
)]

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use sb_app::core::auto_updater::{
    AutoUpdateConfig, AutoUpdater, AutoUpdaterOptions, BackgroundExecutorLike, Machine, UpdateError,
};
use sb_app::core::channel_activity_registry::ChannelActivityRegistry;
use sb_config::config::config_types::UpdateChannel;
use sb_contracts::core::auto_updater::{RuntimeProcessInfo, UpdateCheckResult};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_log::runtime_paths::Env;

const RECORDED_NOW: &str = "1790000000000";

struct Idle;
impl BackgroundExecutorLike for Idle {
    fn has_running_tasks(&self) -> bool {
        false
    }
}

pub fn text(value: &Value) -> String {
    value
        .as_str()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default()
}

pub fn get<'a>(value: &'a Value, key: &str) -> &'a Value {
    static NULL: Value = Value::Null;
    value.get(key).unwrap_or(&NULL)
}

fn entries(value: &Value) -> Vec<(String, Value)> {
    match value {
        Value::Object(o) => o
            .iter()
            .map(|(k, v)| (k.to_string_lossy(), v.clone()))
            .collect(),
        _ => Vec::new(),
    }
}

/// Days since 1970-01-01 of a calendar date.
fn days(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn relative(at_ms: i64, t0: f64, unit: f64) -> String {
    format!("T{}", ((at_ms as f64 - t0) / unit).round() as i64)
}

/// The length of `shape` at the front of `rest`, where `0` stands for any digit.
fn matches(rest: &[u8], shape: &[u8]) -> bool {
    rest.len() >= shape.len()
        && shape.iter().zip(rest).all(|(s, c)| match s {
            b'0' => c.is_ascii_digit(),
            _ => s == c,
        })
}

fn mask_times(text: &str, t0: f64, unit: f64) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let rest = &bytes[at..];
        if matches(rest, b"0000-00-00T00:00:00.000Z") {
            let n = |a: usize, b: usize| text[at + a..at + b].parse::<i64>().unwrap();
            let ms = (days(n(0, 4), n(5, 7), n(8, 10)) * 86_400
                + n(11, 13) * 3600
                + n(14, 16) * 60
                + n(17, 19))
                * 1000
                + n(20, 23);
            out.extend(relative(ms, t0, unit).bytes());
            at += 24;
            continue;
        }
        if bytes[at].is_ascii_digit() {
            let len = rest.iter().take_while(|c| c.is_ascii_digit()).count();
            let run = &text[at..at + len];
            if len == 13 && run.starts_with('1') {
                out.extend(relative(run.parse().unwrap(), t0, unit).bytes());
            } else {
                out.extend(run.bytes());
            }
            at += len;
            continue;
        }
        out.push(bytes[at]);
        at += 1;
    }
    String::from_utf8(out).unwrap()
}

/// `"key": <value>` replaced by `"key":"mark"`; `quoted` says what the value is.
fn mask_field(text: &str, key: &str, mark: &str, quoted: bool) -> String {
    let needle = format!("\"{key}\":");
    let mut out = String::new();
    let mut rest = text;
    while let Some(found) = rest.find(&needle) {
        out.push_str(&rest[..found]);
        let after = rest[found + needle.len()..].trim_start();
        let len = if quoted {
            after
                .strip_prefix('"')
                .and_then(|a| a.find('"'))
                .map(|n| n + 2)
        } else {
            Some(
                after
                    .find(|c: char| !(c.is_ascii_digit() || c == '.'))
                    .unwrap_or(after.len()),
            )
            .filter(|n| *n > 0)
        };
        match len {
            Some(n) => {
                out.push_str(&format!("{needle}\"{mark}\""));
                rest = &after[n..];
            }
            None => {
                out.push_str(&needle);
                rest = &rest[found + needle.len()..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn without_boot_start(text: &str) -> String {
    let mut out = text.to_owned();
    while let Some(at) = out.find("\"bootStart\":") {
        let value = at + "\"bootStart\":\"".len();
        let end = value + out[value..].find('"').unwrap() + 2;
        out.replace_range(at..end, "");
    }
    out
}

fn mask(text: &str, root: &str, t0: f64) -> String {
    // The boot start is Linux only, so `updater.json` leaves the key out.
    without_boot_start(&mask_in(text, root, t0, 1000.0))
}

/// The paths below `$S` with the recording's separator, where `path.join` gave them `\`, written
/// as it is or as JSON text escapes it.
fn below_with_slashes(text: &str) -> String {
    let mut parts = text.split("$S");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let end = part
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '|' | ')' | ','))
            .unwrap_or(part.len());
        let (path, rest) = part.split_at(end);
        out.push_str("$S");
        out.push_str(&path.replace(r"\\", "/").replace('\\', "/"));
        out.push_str(rest);
    }
    out
}

/// `mask`, its times rounded to `unit` milliseconds.
pub fn mask_in(text: &str, root: &str, t0: f64, unit: f64) -> String {
    let text = match cfg!(windows) {
        true => below_with_slashes(
            &text
                .replace(&root.replace('\\', r"\\"), "$S")
                .replace(root, "$S"),
        ),
        false => text.replace(root, "$S"),
    };
    let text = mask_field(&text, "startTime", "S", false);
    let text = mask_times(&text, t0, unit);
    let text = mask_field(&text, "pid", "P", false);
    let text = mask_field(&text, "bootStart", "B", true);
    mask_field(&text, "token", "K", true)
}

fn walk(dir: &Path, base: &str, out: &mut Vec<(String, String)>) {
    let mut names: Vec<String> = fs::read_dir(dir)
        .map(|d| {
            d.map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    for name in names {
        let full = dir.join(&name);
        let rel = if base.is_empty() {
            name
        } else {
            format!("{base}/{name}")
        };
        if full.is_dir() {
            walk(&full, &rel, out);
        } else {
            out.push((rel, fs::read_to_string(&full).unwrap_or_default()));
        }
    }
}

/// The state folders are keyed by a hash of the (temporary) install root.
pub fn keyed(rel: &str) -> String {
    rel.split('/')
        .map(|part| {
            let hex = part.bytes().take_while(u8::is_ascii_hexdigit).count();
            let part = if hex >= 16 {
                format!("H{}", &part[hex..])
            } else {
                part.to_owned()
            };
            // `<file>.<pid>.tmp`, which only a killed run leaves.
            match part
                .strip_suffix(".tmp")
                .and_then(|stem| stem.rsplit_once('.'))
            {
                Some((stem, pid)) if pid.bytes().all(|b| b.is_ascii_digit()) => {
                    format!("{stem}.P.tmp")
                }
                _ => part,
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn put(root: &Path, files: &Value, now: &str) {
    for (rel, content) in entries(files) {
        let full = root.join(rel);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, text(&content).replace(RECORDED_NOW, now)).unwrap();
    }
}

fn config_of(value: &Value) -> AutoUpdateConfig {
    let number = |k: &str| get(value, k).as_number();
    let flag = |k: &str| matches!(get(value, k), Value::Bool(true));
    AutoUpdateConfig {
        enabled: flag("enabled"),
        interval_hours: number("intervalHours").unwrap(),
        idle_timeout_min: number("idleTimeoutMin").unwrap(),
        channel: if text(get(value, "channel")) == "latest" {
            UpdateChannel::Latest
        } else {
            UpdateChannel::Stable
        },
        notify: flag("notify"),
        auto_restart: flag("autoRestart"),
        auto_restart_delay_ms: number("autoRestartDelayMs"),
        build_timeout_min: number("buildTimeoutMin"),
    }
}

fn strings(list: &[String]) -> Value {
    Value::from(
        list.iter()
            .map(|s| Value::from(s.as_str()))
            .collect::<Vec<_>>(),
    )
}

pub fn object(pairs: Vec<(String, Value)>) -> Value {
    let mut out = Object::new();
    for (key, value) in pairs {
        out.insert(JsString::from(key.as_str()), value);
    }
    Value::from(out)
}

/// Runs the scenario in `root`, which is laid out first unless an earlier run `left` it.
pub async fn run(scenario: Value, root: PathBuf, left_by_an_earlier_run: bool) -> Value {
    let root_text = root.to_str().unwrap().to_owned();
    let t0 = sb_rt::date_now();
    let now = format!("{}", t0 as i64);
    if !left_by_an_earlier_run {
        put(&root, get(&scenario, "files"), &now);
    }
    let layout = text(get(&scenario, "layout"));
    let install = root.join(match layout.as_str() {
        "git" => "inst",
        "global" => "g/lib/node_modules/strada-brain",
        _ => "owner/node_modules/strada-brain",
    });
    fs::create_dir_all(root.join("state")).unwrap();
    if layout == "git" {
        fs::create_dir_all(install.join(".git")).unwrap();
    }

    let calls: Rc<RefCell<Vec<String>>> = Rc::default();
    let locks: Rc<RefCell<Vec<(String, String)>>> = Rc::default();
    let answers = Rc::new(RefCell::new(
        get(&scenario, "answers").as_array().unwrap().to_vec(),
    ));
    let fail_at = get(&scenario, "failAt").as_number();
    let health = get(&scenario, "health")
        .as_str()
        .map(|s| s.to_string_lossy());

    let runner = {
        let (calls, locks, answers) = (calls.clone(), locks.clone(), answers.clone());
        let (root, root_text, now) = (root.clone(), root_text.clone(), now.clone());
        move |cmd: &str, args: &[String], timeout: f64, cwd: Option<&str>| {
            let line = format!("{cmd} {}", args.join(" "));
            calls.borrow_mut().push(mask(
                &format!("{line} | {timeout} | {}", cwd.unwrap_or("-")),
                &root_text,
                t0,
            ));
            let mut held = Vec::new();
            walk(&root, "", &mut held);
            for (rel, content) in held {
                let rel = keyed(&rel);
                if rel.contains("update.lock") && !locks.borrow().iter().any(|(r, _)| *r == rel) {
                    locks
                        .borrow_mut()
                        .push((rel, mask(&content, &root_text, t0)));
                }
            }
            let count = calls.borrow().len();
            let answered: Result<String, UpdateError> = if fail_at == Some(count as f64) {
                Err(UpdateError::new(format!(
                    "{line} failed: exit 1\nboom at call {count}"
                )))
            } else {
                let mut answers = answers.borrow_mut();
                let found = answers
                    .iter()
                    .position(|a| line.contains(&text(get(a, "match"))));
                match found {
                    None => Ok(String::new()),
                    Some(at) => {
                        let answer = answers[at].clone();
                        let kind = get(&answer, "match").clone();
                        if answers[at + 1..].iter().any(|a| get(a, "match") == &kind) {
                            answers.remove(at);
                        }
                        put(&root, get(&answer, "write"), &now);
                        match get(&answer, "err").as_str() {
                            Some(message) => Err(UpdateError::new(message.to_string_lossy())),
                            None => Ok(text(get(&answer, "ok"))),
                        }
                    }
                }
            };
            sb_rt::start(async move { answered })
        }
    };

    let mut env = Env::new();
    if let Some(stash) = get(&scenario, "env").get("STRADA_AUTO_UPDATE_STASH") {
        env.insert("STRADA_AUTO_UPDATE_STASH".to_owned(), text(stash));
    }
    let registry = Rc::new(ChannelActivityRegistry::new(None, None, None));
    if matches!(get(&scenario, "busy"), Value::Bool(true)) {
        registry.record_activity("cli", "chat");
    }
    let daemon = matches!(get(&scenario, "daemon"), Value::Bool(true));
    let runtimes: Vec<RuntimeProcessInfo> = get(&scenario, "runtimes")
        .as_array()
        .map(<[Value]>::to_vec)
        .unwrap_or_default()
        .iter()
        .map(|r| RuntimeProcessInfo {
            pid: get(r, "pid").as_number().unwrap(),
            command: text(get(r, "command")),
            cwd: get(r, "cwd").as_str().map(|c| c.to_string_lossy()),
        })
        .collect();
    let global_root =
        (layout == "global").then(|| root.join("g/lib/node_modules").to_str().unwrap().to_owned());
    let updater = AutoUpdater::new(
        config_of(get(&scenario, "config")),
        registry,
        Rc::new(Idle),
        Machine {
            env,
            host: Rc::new(sb_proc::host::SystemHost::with_exec_path("node".to_owned())),
            pid: f64::from(std::process::id()),
            module_dir: install.join("dist/core").to_str().unwrap().to_owned(),
            terminate_self: Rc::new(|| {}),
        },
        AutoUpdaterOptions {
            install_root: Some(install.to_str().unwrap().to_owned()),
            state_root: Some(root.join("state").to_str().unwrap().to_owned()),
            global_npm_root_resolver: Some(Rc::new(move || global_root.clone())),
            command_runner: Some(Rc::new(runner)),
            source_launcher_refresher: Some(Rc::new({
                let calls = calls.clone();
                move || {
                    calls.borrow_mut().push("<refresh launchers>".to_owned());
                    sb_rt::start(async { Ok(()) })
                }
            })),
            is_daemon_process: Some(Rc::new(move || daemon)),
            health_checker: Some(Rc::new({
                let calls = calls.clone();
                move || {
                    calls.borrow_mut().push("<health check>".to_owned());
                    let health = health.clone();
                    sb_rt::start(async move { health.map_or(Ok(()), |m| Err(UpdateError::new(m))) })
                }
            })),
            runtime_inspector: Some(Rc::new(move || {
                let runtimes = runtimes.clone();
                sb_rt::start(async move { Ok(runtimes) })
            })),
        },
    );
    let notices: Rc<RefCell<Vec<String>>> = Rc::default();
    updater.set_notify_fn({
        let (notices, root_text) = (notices.clone(), root_text.clone());
        move |message| {
            notices
                .borrow_mut()
                .push(mask(&message.to_string_lossy(), &root_text, t0));
        }
    });

    let check_value = |r: UpdateCheckResult| {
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
    };

    let mut results = Vec::new();
    for op in get(&scenario, "ops").as_array().unwrap() {
        let outcome: Result<Value, UpdateError> = match text(op).as_str() {
            "check" => Ok(check_value(updater.check_for_update().await)),
            "update" => updater.perform_update().await.map(Value::Bool),
            "tick" => updater.request_immediate_check().await.map(check_value),
            _ => updater
                .get_post_update_notice()
                .await
                .map(|n| n.map_or(Value::Null, |n| Value::from(n.to_string_lossy().as_str()))),
        };
        results.push(match outcome {
            Ok(value) => {
                let written = json::stringify(&value).unwrap();
                Value::from(mask(&written.to_string(), &root_text, t0).as_str())
            }
            Err(error) => object(vec![(
                "threw".to_owned(),
                Value::from(mask(&error.message().to_string_lossy(), &root_text, t0).as_str()),
            )]),
        });
    }
    updater.shutdown();

    let mut left = Vec::new();
    walk(&root, "", &mut left);
    let files = left
        .into_iter()
        .map(|(rel, content)| {
            (
                keyed(&rel),
                Value::from(mask(&content, &root_text, t0).as_str()),
            )
        })
        .collect();
    let locks = locks
        .borrow()
        .iter()
        .map(|(rel, content)| (rel.clone(), Value::from(content.as_str())))
        .collect();
    object(vec![
        ("calls".to_owned(), strings(&calls.borrow())),
        ("results".to_owned(), Value::from(results)),
        ("notices".to_owned(), strings(&notices.borrow())),
        ("locks".to_owned(), object(locks)),
        ("files".to_owned(), object(files)),
    ])
}
