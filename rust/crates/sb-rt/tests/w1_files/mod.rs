//! The cases about files, paths and values.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sb_js::json::{self, Object, Value};
use sb_js::{Regex, date};
use sb_log::node_process::host_name;
use sb_replay::{Outcome, TempDir};
use sb_rt::common::atomic_file::{self, AtomicWriteOptions};
use sb_rt::common::lru_cache::LruCache;
use sb_rt::common::path_containment::{
    PathRules, Posix, Win32, is_at_or_inside, is_strictly_inside,
};
use sb_rt::common::project_write_lock::{
    LockOptions, ProjectWriteLockHandle, acquire_project_write_lock, holder_is_alive,
};
use sb_rt::common::rename::{self, FsError};
use sb_rt::common::strada_home_entry::resolve_strada_home_entry_in;
use sb_rt::core::process_start_time::read_process_boot_start_on;
use sb_rt::learning::run_provenance::{
    ProvenanceTask, RunProvenance, provenance_tags, provenance_tags_of, run_provenance,
    task_provenance, with_run_provenance,
};
use sb_rt::{set_immediate, sleep, start};

use crate::w1::{Trace, arg, get, items, number, say, text, whole};

#[cfg(unix)]
fn other_pid() -> u32 {
    std::os::unix::process::parent_id()
}

/// The standard library names no parent here: a child that waits on a pipe of this process,
/// and so ends with it, is the other process that is running.
#[cfg(not(unix))]
fn other_pid() -> u32 {
    static OTHER: std::sync::OnceLock<std::process::Child> = std::sync::OnceLock::new();
    OTHER
        .get_or_init(|| {
            std::process::Command::new("cmd")
                .args(["/d", "/c", "pause"])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap()
        })
        .id()
}

pub fn start_logger() {
    let file = TempDir::new().unwrap();
    sb_log::create_logger("debug", &file.join("w1.log")).unwrap();
    std::mem::forget(file);
}

fn json_of(value: impl Into<Value>) -> String {
    json::stringify(&value.into()).unwrap()
}

/// What was logged since the last call.
fn new_logs() -> Vec<sb_log::LogEntry> {
    thread_local!(static MARK: Cell<u32> = const { Cell::new(0) });
    let previous = format!("mark {}", MARK.get());
    MARK.set(MARK.get() + 1);
    let logger = sb_log::get_logger().unwrap();
    logger.debug(format!("mark {}", MARK.get()), None).unwrap();
    let ring = logger.ring_buffer();
    let from = ring
        .iter()
        .rposition(|entry| entry.message == *previous)
        .map_or(0, |at| at + 1);
    let mut fresh = ring[from..].to_vec();
    fresh.pop();
    fresh
}

fn entry_line(entry: &sb_log::LogEntry) -> String {
    json_of(vec![
        Value::from(entry.level.name()),
        Value::from(entry.message.clone()),
        entry.meta.clone().map_or(Value::Null, Value::Object),
    ])
}

fn temp() -> (TempDir, String) {
    let dir = TempDir::new().unwrap();
    let path = dir.path();
    (dir, path)
}

fn replaced(source: &str, input: &str, with: &str) -> String {
    Regex::new(source, "g")
        .unwrap()
        .replace(input, with)
        .unwrap()
}

// The LRU cache.

pub fn lru(spec: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let mut cache: LruCache<String, f64> = LruCache::new(number(get(spec, "max")));
    for step in items(get(spec, "steps")) {
        let key = text(arg(step, 1));
        match text(arg(step, 0)).as_str() {
            "set" => cache.set(key, number(arg(step, 2))),
            "get" => {
                let value = cache.get(&key).map_or_else(
                    || "undefined".to_owned(),
                    |v| sb_js::number::number_to_string(*v),
                );
                out.push(format!("get {key} {value}"));
            }
            "delete" => {
                let removed = cache.delete(&key);
                out.push(format!("delete {key} {removed}"));
            }
            _ => cache.clear(),
        }
        let values: Vec<String> = cache
            .values()
            .map(|v| sb_js::number::number_to_string(*v))
            .collect();
        let entries: Vec<Value> = cache
            .entries()
            .map(|(k, v)| Value::from(vec![Value::from(k.as_str()), Value::from(*v)]))
            .collect();
        out.push(format!(
            "{} [{}] {}",
            cache.size(),
            values.join(","),
            json_of(entries)
        ));
    }
    out
}

// Path containment.

/// `path.win32` of the process the recording was made by, which stood in a folder of no drive:
/// on Windows the port's own stands on one.
struct Driveless;

impl PathRules for Driveless {
    fn is_absolute(&self, p: &str) -> bool {
        Win32.is_absolute(p)
    }

    fn relative(&self, from: &str, to: &str) -> String {
        sb_js::path::win32::relative(from, to, || "\\".to_owned())
    }
}

pub fn contain(spec: &Value) -> Outcome {
    let rules: &dyn PathRules = if text(get(spec, "style")) == "posix" {
        &Posix
    } else if cfg!(windows) {
        &Driveless
    } else {
        &Win32
    };
    let (root, candidate) = (text(get(spec, "root")), text(get(spec, "candidate")));
    Outcome::Ok(Value::from(vec![
        Value::from(rules.relative(&root, &candidate)),
        Value::from(rules.is_absolute(&candidate)),
        Value::from(is_at_or_inside(&root, &candidate, rules)),
        Value::from(is_strictly_inside(&root, &candidate, rules)),
    ]))
}

// Run provenance.

fn provenance_of(value: &Value) -> Option<RunProvenance> {
    let field = |name| value.get(name).map(text);
    value.as_object().map(|_| RunProvenance {
        run_id: field("runId"),
        campaign_id: field("campaignId"),
        unattended: value.get("unattended").and_then(Value::as_bool),
    })
}

fn shown(provenance: Option<&RunProvenance>) -> String {
    json_of(provenance.map_or(Value::Null, |provenance| {
        let mut out = Object::new();
        if let Some(run_id) = &provenance.run_id {
            out.insert("runId", run_id.as_str());
        }
        if let Some(campaign_id) = &provenance.campaign_id {
            out.insert("campaignId", campaign_id.as_str());
        }
        if let Some(unattended) = provenance.unattended {
            out.insert("unattended", unattended);
        }
        Value::Object(out)
    }))
}

fn provenance_steps(out: &mut Vec<String>, steps: &Value) {
    for step in items(steps) {
        let a = arg(step, 1);
        let tags: Vec<String> = items(a).iter().map(text).collect();
        match text(arg(step, 0)).as_str() {
            "with" => with_run_provenance(provenance_of(a), || provenance_steps(out, arg(step, 2))),
            "current" => out.push(shown(run_provenance().as_ref())),
            "tags" => out.push(json_of(provenance_tags(&tags))),
            "tagsOf" => out.push(json_of(match provenance_of(arg(step, 2)) {
                Some(given) => provenance_tags_of(&tags, Some(&given)),
                None => provenance_tags(&tags),
            })),
            "tagsNone" => out.push(json_of(provenance_tags_of(&tags, None))),
            "task" => {
                let field = |name| a.get(name).map(text);
                let (id, campaign) = (text(get(a, "id")), field("campaignId"));
                let (agent, origin) = (field("agentId"), field("origin"));
                out.push(shown(Some(&task_provenance(ProvenanceTask {
                    id: &id,
                    campaign_id: campaign.as_deref(),
                    agent_id: agent.as_deref(),
                    origin: origin.as_deref(),
                }))));
            }
            other => panic!("no such step: {other}"),
        }
    }
}

pub fn provenance(spec: &Value) -> Vec<String> {
    let mut out = Vec::new();
    provenance_steps(&mut out, get(spec, "steps"));
    out
}

// Atomic files.

/// Whether the case's answer is the system's, so that the recording, made on Linux, does not
/// hold on Windows: a write or a move that meets a folder or goes below a file (Windows says
/// EPERM and ENOENT where Linux says EISDIR and ENOTDIR), and an app home nothing names (it is
/// under `AppData` there).
pub fn answers_by_the_system(case: &sb_replay::Case) -> bool {
    match case.op.as_str() {
        "home" => case.input.get("env").is_none_or(|env| {
            env.as_str()
                .is_none_or(|env| env.to_string_lossy().trim().is_empty())
        }),
        "atomic" => {
            let steps: Vec<(String, String)> = items(get(&case.input, "steps"))
                .iter()
                .filter(|step| text(arg(step, 0)) != "list")
                .map(|step| (text(arg(step, 0)), text(arg(step, 1))))
                .collect();
            let made = |kind: &str, name: &str| steps.iter().any(|(k, n)| k == kind && n == name);
            steps.iter().any(|(op, name)| {
                let target = op.starts_with("write") || op.starts_with("move");
                target
                    && (made("dir", name)
                        || name
                            .rsplit_once('/')
                            .is_some_and(|(parent, _)| made("file", parent)))
            })
        }
        _ => false,
    }
}

/// Windows keeps no mode bits, and Node answers 666 there for every file that can be written
/// to: the modes of a listing are compared on the systems that have them.
pub fn without_modes(outcome: Outcome) -> Outcome {
    let Outcome::Ok(value) = outcome else {
        return outcome;
    };
    let lines: Vec<Value> = items(&value)
        .iter()
        .map(|line| Value::from(replaced(r#" [0-7]{3} ""#, &text(line), r#" - ""#)))
        .collect();
    Outcome::Ok(Value::from(lines))
}

pub fn corrupt_path(spec: &Value) -> Outcome {
    match atomic_file::corrupt_file_path(&text(get(spec, "path")), number(get(spec, "ms"))) {
        Ok(path) => Outcome::Ok(path.into()),
        Err(error) => Outcome::error("RangeError", error.to_string()),
    }
}

const STAMP: &str = r"\d{4}-\d\d-\d\dT\d\d-\d\d-\d\d-\d{3}Z";

fn untemp(line: &str) -> String {
    replaced(r"\.\d+\.\d+\.[0-9a-f]{8}\.tmp", line, ".$$TMP")
}

fn listing(root: &str) -> String {
    fn walk(out: &mut Vec<String>, root: &str, dir: &Path) {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        names.sort();
        for full in names {
            let stat = fs::symlink_metadata(&full).unwrap();
            let name = full.to_str().unwrap().strip_prefix(root).unwrap();
            let name = untemp(name.trim_start_matches(['/', '\\']));
            // The recording's names are of a system that separates them with `/`.
            let name = name.replace('\\', "/");
            let name = replaced(&format!("corrupt-{STAMP}"), &name, "corrupt-$$ISO");
            if stat.is_dir() {
                out.push(format!("{name}/"));
                walk(out, root, &full);
            } else {
                let mode = sb_log::node_fs::mode_of(&stat) & 0o777;
                let bytes: String = fs::read(&full)
                    .unwrap()
                    .into_iter()
                    .map(char::from)
                    .collect();
                out.push(format!("{name} {mode:o} {}", json_of(bytes)));
            }
        }
    }
    let mut out = Vec::new();
    walk(&mut out, root, Path::new(root));
    out.join("; ")
}

/// The faults to come and the calls made, for a stand-in of `rename`.
#[derive(Default)]
struct Renames {
    faults: Vec<String>,
    calls: Vec<String>,
    times: Vec<f64>,
}

fn stand_in(renames: &Rc<RefCell<Renames>>, root: &str) {
    let (renames, root) = (renames.clone(), root.to_owned());
    rename::set_stand_in(Some(Box::new(move |from, to| {
        let code = {
            let mut renames = renames.borrow_mut();
            let line = format!("rename {from} -> {to}");
            renames.calls.push(untemp(&line.replace(&root, "$T")));
            renames.times.push(sb_rt::date_now());
            if renames.faults.is_empty() {
                String::new()
            } else {
                renames.faults.remove(0)
            }
        };
        if code.is_empty() {
            return rename::system_rename(from, to);
        }
        Err(FsError {
            message: format!("{code}: simulated"),
            code,
        })
    })));
}

pub fn atomic(spec: &Value) -> Vec<String> {
    let spec = spec.clone();
    let out = Trace::default();
    let trace = out.clone();
    let (_dir, root) = temp();
    let renames = Rc::new(RefCell::new(Renames::default()));
    stand_in(&renames, &root);
    let pauses = trace.clone();
    rename::set_pause_stand_in(Some(Box::new(move |ms| {
        say(&pauses, format!("sleepSync {ms}"));
    })));
    let calls = renames.clone();
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        let options = AtomicWriteOptions {
            mode: spec
                .get("mode")
                .and_then(Value::as_number)
                .map(|m| m as u32),
        };
        for step in items(get(&spec, "steps")) {
            {
                let mut renames = calls.borrow_mut();
                *renames = Renames::default();
            }
            let op = text(arg(step, 0));
            let name = text(arg(step, 1));
            let target = format!("{root}/{name}");
            let data = text(arg(step, 2));
            match op.as_str() {
                "file" => {
                    fs::write(&target, &data).unwrap();
                    sb_log::node_fs::set_mode(&target, 0o644).unwrap();
                }
                "dir" => fs::create_dir_all(&target).unwrap(),
                "list" => say(&trace, listing(&root)),
                _ => {
                    let moving = op.starts_with("move");
                    let faults = arg(step, if moving { 2 } else { 3 });
                    calls.borrow_mut().faults = items(faults).iter().map(text).collect();
                    let done = match op.as_str() {
                        "write" => {
                            atomic_file::write_file_atomic(&target, data.as_bytes(), options)
                                .await
                                .map(|()| "written".to_owned())
                        }
                        "writeSync" => {
                            atomic_file::write_file_atomic_sync(&target, data.as_bytes(), options)
                                .map(|()| "written".to_owned())
                        }
                        _ => {
                            let moved = if op == "move" {
                                atomic_file::move_aside_corrupt_file(&target).await
                            } else {
                                atomic_file::move_aside_corrupt_file_sync(&target)
                            };
                            Ok(format!(
                                "moved {}",
                                moved.unwrap().map_or_else(
                                    || "null".to_owned(),
                                    |path| replaced(STAMP, &path.replace(&root, "$T"), "$$ISO"),
                                )
                            ))
                        }
                    };
                    let (lines, times, left) = {
                        let renames = calls.borrow();
                        let lines = renames.calls.clone();
                        (lines, renames.times.clone(), renames.faults.len())
                    };
                    for wait in times.windows(2).map(|w| w[1] - w[0]) {
                        if wait > 0.0 {
                            say(&trace, format!("sleep {wait}"));
                        }
                    }
                    say(
                        &trace,
                        match done {
                            Ok(line) => line,
                            Err(error) => {
                                let code = error.code().unwrap_or("undefined");
                                // Node writes a path it refuses as `util.inspect` does, `\\` twice.
                                let message = error
                                    .to_string()
                                    .replace(&root.replace('\\', "\\\\"), "$T")
                                    .replace(&root, "$T");
                                // There Node names a file by what it asked the system for. A path
                                // with a null byte is asked of nobody, and shown as it was given.
                                let asked = !message.contains("without null bytes");
                                let message = match cfg!(windows) && asked {
                                    true => message.replace('\\', "/"),
                                    false => message,
                                };
                                format!("error {code} {}", untemp(&message))
                            }
                        },
                    );
                    for line in lines {
                        say(&trace, replaced(STAMP, &line, "$$ISO"));
                    }
                    say(&trace, format!("{left} faults left"));
                }
            }
        }
    })
    .unwrap();
    rename::set_stand_in(None);
    rename::set_pause_stand_in(None);
    out.borrow().clone()
}

// The app home.

pub fn home(spec: &Value) -> Vec<String> {
    let (_dir, root) = temp();
    let home = format!("{root}/home");
    fs::create_dir(&home).unwrap();
    // The recording is of a system that joins with `/`, and Windows joins with `\`: what is
    // compared there is where an entry is, `path.join` being `sb_js`'s own recordings' matter.
    let clean = |s: &str| {
        if cfg!(windows) {
            // A log line is JSON, where each `\` is written twice.
            let plain = s.replace("\\\\", "\\");
            plain.replace(&root, "$T").replace('\\', "/")
        } else {
            s.replace(&root, "$T")
        }
    };
    let real = |s: &str| s.replace("$T", &root);
    let mut env = HashMap::from([
        ("HOME".to_owned(), home.clone()),
        ("STRADA_LAUNCH_CWD".to_owned(), root.clone()),
    ]);
    if let Some(given) = spec.get("env") {
        env.insert("STRADA_HOME".to_owned(), real(&text(given)));
    }
    new_logs();
    let mut out = Vec::new();
    for step in items(get(spec, "steps")) {
        let a = arg(step, 1);
        match text(arg(step, 0)).as_str() {
            "dir" => fs::create_dir_all(format!("{root}/{}", text(a))).unwrap(),
            "file" => fs::write(format!("{root}/{}", text(a)), "{}").unwrap(),
            _ => {
                let segments: Vec<String> = items(a).iter().map(text).collect();
                let segments: Vec<&str> = segments.iter().map(String::as_str).collect();
                out.push(clean(&resolve_strada_home_entry_in(&env, &home, &segments)));
                for entry in new_logs() {
                    out.push(clean(&entry_line(&entry)));
                }
            }
        }
    }
    out
}

// The project write lock.

struct Lock {
    out: Trace,
    root: String,
    from: f64,
    ids: RefCell<Vec<String>>,
}

impl Lock {
    fn id(&self, text: &str) -> String {
        let mut ids = self.ids.borrow_mut();
        let at = ids.iter().position(|id| id == text).unwrap_or_else(|| {
            ids.push(text.to_owned());
            ids.len() - 1
        });
        format!("$ID{at}")
    }

    fn clean(&self, line: &str) -> String {
        let mut line = line.replace(&self.root, "$T");
        // Before the ids: a host may be named after one.
        line = line.replace(&json_of(host_name()), "\"$HOST\"");
        let uuid = "[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}";
        let found = Regex::new(uuid, "g").unwrap().match_all(&line).unwrap();
        for captures in found {
            let id = captures.groups[0].clone().unwrap();
            let short = self.id(&id);
            line = line.replace(&id, &short);
        }
        line = line.replace(
            &format!("\"pid\":{}", std::process::id()),
            "\"pid\":\"$SELF\"",
        );
        line = line.replace(&format!("\"pid\":{}", other_pid()), "\"pid\":\"$PARENT\"");
        if let Some(at) = line.find("\"at\":\"2")
            && !line.contains("\"at\":\"2026-01-01")
        {
            let rest = line.split_at(at + 6).1;
            let stamp = rest.split('"').next().unwrap().to_owned();
            let since = sb_js::number::number_to_string(date::parse(&stamp) - self.from);
            line = line.replace(
                &format!("\"at\":\"{stamp}\""),
                &format!("\"at\":\"+{since}\""),
            );
        }
        let started = r#""started":"[0-9a-f-]{36}:\d+""#;
        line = replaced(started, &line, r#""started":"$$STARTED""#);
        replaced(
            r#""started":"\$ID\d+:\d+""#,
            &line,
            r#""started":"$$STARTED""#,
        )
    }

    fn logs(&self) {
        for entry in new_logs() {
            say(
                &self.out,
                format!("log {}", self.clean(&entry_line(&entry))),
            );
        }
    }

    fn walk(&self, at: &str) -> Vec<String> {
        let Ok(entries) = fs::read_dir(at) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        let mut out = Vec::new();
        for name in names {
            let full = format!("{at}/{name}");
            if fs::metadata(&full).unwrap().is_dir() {
                out.push(format!("{name}/"));
                out.extend(self.walk(&full).into_iter().map(|n| format!("{name}/{n}")));
            } else {
                let content = String::from_utf8_lossy(&fs::read(&full).unwrap()).into_owned();
                out.push(format!("{name} {}", self.clean(&content)));
            }
        }
        out
    }
}

/// Sets the modification time to `ms` before now.
fn age(path: &str, ms: f64) {
    let when = UNIX_EPOCH + Duration::from_millis((sb_rt::date_now() - ms) as u64);
    let file = fs::File::open(path).unwrap();
    file.set_times(
        fs::FileTimes::new()
            .set_modified(when)
            .set_accessed(SystemTime::now()),
    )
    .unwrap();
}

pub fn project_lock(spec: &Value) -> Vec<String> {
    let spec = spec.clone();
    let out = Trace::default();
    let trace = out.clone();
    let (_dir, root) = temp();
    let renames = Rc::new(RefCell::new(Renames::default()));
    stand_in(&renames, &root);
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        let locks = format!("{root}/.strada/locks");
        let dir = format!("{locks}/project-write.lock");
        let marker = format!("{dir}.reclaiming");
        let world = Rc::new(Lock {
            out: trace.clone(),
            root: root.clone(),
            from: sb_rt::date_now(),
            ids: RefCell::default(),
        });
        let real = |s: &str| {
            s.replace("\"$HOST\"", &json_of(host_name()))
                .replace("\"$SELF\"", &std::process::id().to_string())
                .replace("\"$PARENT\"", &other_pid().to_string())
        };
        let held: Rc<RefCell<HashMap<String, Rc<ProjectWriteLockHandle>>>> = Rc::default();
        let snapshot = || {
            say(&trace, format!("files {}", world.walk(&locks).join(" | ")));
        };
        new_logs();
        // `tickAsync`: all that is due by then, and what it queued.
        let advance = async |ms: f64| {
            if ms > 0.0 {
                sleep(ms).await;
            }
            set_immediate().await;
        };
        for step in items(get(&spec, "steps")) {
            renames.borrow_mut().calls.clear();
            let (a, b) = (arg(step, 1), arg(step, 2));
            match text(arg(step, 0)).as_str() {
                "lockdir" => {
                    fs::create_dir_all(&dir).unwrap();
                    let owner = format!("{dir}/owner");
                    if *a != Value::Null {
                        fs::write(&owner, real(&text(a))).unwrap();
                    }
                    // Always an age: a file just written is as old as the clock's grain.
                    let old = if *b == Value::Undefined {
                        10.0
                    } else {
                        number(b)
                    };
                    if *a != Value::Null {
                        age(&owner, old);
                    }
                    age(&dir, old);
                }
                "marker" => {
                    fs::create_dir_all(&marker).unwrap();
                    // Always an age, by the virtual clock: one left to the file system is the
                    // time of a real clock that has run on since the case began, and the
                    // marker is then the younger the longer the run has taken.
                    let old = if *a == Value::Undefined {
                        sb_rt::date_now() - world.from
                    } else {
                        number(a)
                    };
                    age(&marker, old);
                }
                "unmarker" => {
                    let _ = fs::remove_dir_all(&marker);
                }
                "grave" => {
                    fs::create_dir_all(format!("{dir}.reclaimed")).unwrap();
                    fs::write(format!("{dir}.reclaimed/owner"), "old").unwrap();
                }
                "file" => {
                    fs::create_dir_all(format!("{root}/.strada")).unwrap();
                    fs::write(format!("{root}/{}", text(a)), "").unwrap();
                }
                "fault" => renames
                    .borrow_mut()
                    .faults
                    .extend(items(a).iter().map(text)),
                "acquire" => {
                    let (name, root) = (text(a), root.clone());
                    let options = LockOptions {
                        timeout_ms: b.get("timeoutMs").and_then(Value::as_number),
                        stale_ms: b.get("staleMs").and_then(Value::as_number),
                    };
                    let task = start(async move {
                        Rc::new(acquire_project_write_lock(&root, options).await)
                    });
                    let (held, world) = (held.clone(), world.clone());
                    start(async move {
                        let handle = task.await;
                        let acquired = handle.acquired;
                        held.borrow_mut().insert(name.clone(), handle);
                        let at = sb_js::number::number_to_string(sb_rt::date_now() - world.from);
                        say(&world.out, format!("{name} acquired {acquired} at {at}"));
                    });
                    advance(0.0).await;
                }
                "release" => {
                    let handle = held.borrow().get(&text(a)).cloned();
                    if let Some(handle) = handle {
                        handle.release();
                    }
                }
                "advance" => advance(f64::from(whole(a))).await,
                "snapshot" => snapshot(),
                other => panic!("no such step: {other}"),
            }
            for line in renames.borrow().calls.clone() {
                say(&trace, line);
            }
            world.logs();
        }
        snapshot();
        // Whatever is still held is let go.
        renames.borrow_mut().faults.clear();
        let _ = fs::remove_dir_all(&marker);
        advance(200_000.0).await;
        let handles: Vec<_> = held.borrow().values().cloned().collect();
        for handle in handles {
            handle.release();
        }
        advance(1000.0).await;
        new_logs();
    })
    .unwrap();
    rename::set_stand_in(None);
    out.borrow().clone()
}

pub fn holder(spec: &Value) -> Outcome {
    let owner = get(spec, "owner").as_object().map(|given| {
        let mut owner = given.clone();
        let real = |value: Option<&Value>| match value.map(text).as_deref() {
            Some("$SELF") => Some(Value::from(f64::from(std::process::id()))),
            Some("$PARENT") => Some(Value::from(f64::from(other_pid()))),
            Some("$HOST") => Some(Value::from(host_name())),
            _ => None,
        };
        for key in ["pid", "host"] {
            if let Some(value) = real(owner.get(key)) {
                owner.insert(key, value);
            }
        }
        Value::Object(owner)
    });
    Outcome::Ok(match holder_is_alive(owner.as_ref()) {
        Some(alive) => alive.into(),
        None => "unknown".into(),
    })
}

pub fn boot_start(spec: &Value) -> Outcome {
    let (_dir, root) = temp();
    fs::create_dir_all(format!("{root}/sys/kernel/random")).unwrap();
    fs::create_dir(format!("{root}/42")).unwrap();
    for (key, file) in [("boot", "sys/kernel/random/boot_id"), ("stat", "42/stat")] {
        if *get(spec, key) != Value::Null {
            fs::write(format!("{root}/{file}"), text(get(spec, key))).unwrap();
        }
    }
    Outcome::Ok(read_process_boot_start_on(true, 42.0, &root).map_or(Value::Null, Value::from))
}
