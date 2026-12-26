//! `scripts/ci/live-verify-weights.mjs`: local model weights against the real Hugging Face hub.

use std::fs;
use std::io::Write;
use std::rc::Rc;
use std::sync::mpsc;
#[cfg(unix)]
use std::{
    io::{self, Read},
    os::{fd::OwnedFd, unix::net::UnixStream},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use sb_js::json::{Object, Value, parse, stringify, stringify_pretty};
use sb_js::number::{number_to_string, round, to_fixed};
use sb_js::{DepthGuard, JsString, Regex, len16, path, slice16};
use sb_log::runtime_paths::Env;
use sb_unity::assets_local::local_model_runner::{
    LocalModelRunner, Progress, adopt_downloaded_weights, hf_weights_dir, model_weights_present,
};
use sb_unity::assets_local::model_catalog::{LOCAL_MODEL_CATALOG, LocalModelSpec, get_model_spec};
use sb_unity::assets_local::set_env;
use sb_unity::assets_local::weights_lock::{
    WEIGHTS_LOCK_FILE, WeightsPin, pin_for, read_weights_lock, record_weights_pin,
};

use crate::scripts::ci::network_guard;
#[cfg(unix)]
use crate::scripts::support::send_signal;
use crate::scripts::support::{
    exists, fs_error, make_dirs, make_temp, read_text, remove_all, thrown, uncaught,
};

const REQUIRED_DIST: [&str; 3] = [
    "assets-local/local-model-runner.js",
    "assets-local/model-catalog.js",
    "assets-local/weights-lock.js",
];

const ADOPT_RESULT_PREFIX: &str = "LIVE_VERIFY_ADOPT_RESULT ";
/// `spawnSync`'s default is 1 MiB; the script raises it.
#[cfg(unix)]
const MAX_BUFFER: usize = 32 * 1024 * 1024;

pub const WEIGHTS_CHECKS: [(&str, &str); 6] = [
    ("model", "Smallest model in the catalog"),
    ("venv", "Fetch-only venv (no inference stack)"),
    ("download", "Runner weights fetch from the hub"),
    ("pin", "Download pin in models.lock.json"),
    ("readiness", "Readiness check at the pin"),
    (
        "adoption",
        "Offline re-pin from disk (adoptDownloadedWeights)",
    ),
];

/// The catalog model that costs least to fetch: disk size first, then RAM, then catalog order.
/// Takes what of each is `(disk_gb, min_ram_gb)` and returns the index.
#[must_use]
pub fn smallest_model(sizes: &[(f64, f64)]) -> Option<usize> {
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    let size = |i: &usize| sizes.get(*i).copied().unwrap_or_default();
    order.sort_by(|a, b| {
        let (a, b) = (size(a), size(b));
        a.partial_cmp(&b).unwrap_or(std::cmp::Ordering::Equal)
    });
    order.first().copied()
}

/// What the runner's `fetch_weights.py` imports, and nothing else.
#[must_use]
pub fn fetch_packages_for(weight_files: Option<&[String]>) -> [&'static str; 1] {
    match weight_files {
        Some(files) if !files.is_empty() => ["huggingface_hub>=0.16.4,<1.0"],
        _ => ["diffusers"],
    }
}

static UNDEFINED: Value = Value::Undefined;

/// `value?.[key]`.
fn member<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .as_object()
        .and_then(|o| o.get(key))
        .unwrap_or(&UNDEFINED)
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Undefined | Value::Null | Value::Bool(false) => false,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

fn shown(value: &Value) -> Result<String, String> {
    sb_js::template_string(value, &mut DepthGuard::new(512)).map_err(|e| e.message.to_string())
}

/// `${JSON.stringify(value)}`.
fn json_of(value: &Value) -> Result<String, String> {
    match value {
        Value::Undefined => Ok("undefined".to_owned()),
        value => stringify(value).map_err(|e| e.message.to_string()),
    }
}

fn is_text(value: &Value, text: &str) -> bool {
    matches!(value, Value::String(s) if s == text)
}

/// What a verdict on a lock file found.
#[derive(Clone, Debug, PartialEq)]
pub struct Verdict {
    pub ok: bool,
    pub detail: String,
    pub revision: Option<String>,
}

impl Verdict {
    fn refused(detail: String) -> Self {
        Self {
            ok: false,
            detail,
            revision: None,
        }
    }
}

/// The pin the first download must have recorded: a full commit, from a download, for this repo.
///
/// # Errors
///
/// What a value with a `toString` of its own throws.
pub fn evaluate_download_pin(lock: &Value, id: &str, weights_ref: &str) -> Result<Verdict, String> {
    let version = member(lock, "version");
    if version.as_number() != Some(1.0) {
        return Ok(Verdict::refused(format!(
            "models.lock.json has version {}, expected 1",
            json_of(version)?
        )));
    }
    let pin = member(member(lock, "models"), id);
    if !truthy(pin) {
        return Ok(Verdict::refused(format!(
            "models.lock.json holds no pin for {id}"
        )));
    }
    let mut problems = Vec::new();
    let revision = member(pin, "revision");
    let commit = Regex::new("^[0-9a-f]{40}$", "").map_err(|e| e.message.to_string())?;
    let is_commit = match revision {
        Value::String(s) => commit
            .clone()
            .test_js(s)
            .map_err(|e| e.message.to_string())?,
        _ => false,
    };
    if !is_commit {
        problems.push(format!(
            "revision {} is not a 40-hex commit",
            json_of(revision)?
        ));
    }
    let origin = member(pin, "origin");
    if !is_text(origin, "download") {
        problems.push(format!(
            "origin is {}, expected \"download\"",
            json_of(origin)?
        ));
    }
    let named = member(pin, "weightsRef");
    if !is_text(named, weights_ref) {
        problems.push(format!(
            "weightsRef is {}, expected {}",
            json_of(named)?,
            json_of(&Value::from(weights_ref))?
        ));
    }
    if !problems.is_empty() {
        return Ok(Verdict::refused(problems.join("; ")));
    }
    let revision = shown(revision)?;
    Ok(Verdict {
        ok: true,
        detail: format!("{id} pinned to {revision}, origin \"download\""),
        revision: Some(revision),
    })
}

/// `array.join(", ")`.
fn join(items: &[Value]) -> Result<String, String> {
    Ok(items
        .iter()
        .map(|item| match item {
            Value::Undefined | Value::Null => Ok(String::new()),
            other => shown(other),
        })
        .collect::<Result<Vec<_>, _>>()?
        .join(", "))
}

/// `Object.entries(value ?? {})`.
fn entries(value: &Value) -> Vec<(String, Value)> {
    match value {
        Value::Object(o) => o
            .iter()
            .map(|(k, v)| (k.to_string_lossy(), v.clone()))
            .collect(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v.clone()))
            .collect(),
        Value::String(s) => (0..s.len())
            .map(|i| {
                let at = i64::try_from(i).unwrap_or(i64::MAX);
                (i.to_string(), Value::String(s.slice(at, Some(at + 1))))
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Did adoption re-pin the downloaded commit from disk, without the network? `child` is what
/// the adoption process reported; `lock` the file afterwards.
///
/// # Errors
///
/// What the script throws on a report of a shape it did not expect.
pub fn evaluate_adoption(
    id: &str,
    weights_ref: &str,
    downloaded: &str,
    lock: &Value,
    child: &Value,
) -> Result<Verdict, String> {
    if !truthy(child) {
        return Ok(Verdict::refused(
            "the adoption process reported no result".to_owned(),
        ));
    }
    let mut problems = Vec::new();
    let probes = entries(member(child, "guardSelfTest"));
    let unblocked: Vec<&str> = probes
        .iter()
        .filter(|(_, blocked)| *blocked != Value::Bool(true))
        .map(|(probe, _)| probe.as_str())
        .collect();
    if probes.is_empty() {
        problems.push("the network guard's self-test did not run".to_owned());
    } else if !unblocked.is_empty() {
        problems.push(format!(
            "the network guard let through: {}",
            unblocked.join(", ")
        ));
    }
    let attempts = member(child, "attempts");
    let tried = match attempts {
        Value::Array(items) if !items.is_empty() => Some(join(items)?),
        Value::String(s) if !s.is_empty() => {
            return Err("child.attempts.join is not a function".to_owned());
        }
        _ => None,
    };
    if let Some(tried) = tried {
        problems.push(format!("adoption tried network or process access: {tried}"));
    }
    if !is_text(member(child, "offline"), "1") {
        problems.push("HF_HUB_OFFLINE was not 1 in the adoption process".to_owned());
    }
    let error = member(child, "error");
    if truthy(error) {
        problems.push(format!("adoption threw: {}", shown(error)?));
    }
    let outcome = member(child, "outcome");
    let detail = member(child, "outcomeDetail");
    if !is_text(outcome, "adopted") {
        let said = match outcome {
            Value::Undefined => &Value::Null,
            other => other,
        };
        let why = if truthy(detail) {
            format!(" ({})", shown(detail)?)
        } else {
            String::new()
        };
        problems.push(format!(
            "adoption outcome {}{why}, expected \"adopted\"",
            json_of(said)?
        ));
    }
    let pin = member(member(lock, "models"), id);
    if truthy(pin) {
        let revision = member(pin, "revision");
        if !is_text(revision, downloaded) {
            problems.push(format!(
                "re-pinned {}, not the downloaded {downloaded}",
                shown(revision)?
            ));
        }
        let origin = member(pin, "origin");
        if !is_text(origin, "disk") {
            problems.push(format!("origin is {}, expected \"disk\"", json_of(origin)?));
        }
        let named = member(pin, "weightsRef");
        if !is_text(named, weights_ref) {
            problems.push(format!(
                "weightsRef is {}, expected {}",
                json_of(named)?,
                json_of(&Value::from(weights_ref))?
            ));
        }
    } else {
        problems.push("models.lock.json holds no pin after adoption".to_owned());
    }
    if *member(child, "readyAfter") != Value::Bool(true) {
        problems.push("the readiness check failed after adoption".to_owned());
    }
    if !problems.is_empty() {
        return Ok(Verdict::refused(problems.join("; ")));
    }
    let detail = match detail {
        Value::Undefined | Value::Null => "adopted".to_owned(),
        other => shown(other)?,
    };
    Ok(Verdict {
        ok: true,
        detail: format!(
            "re-pinned {downloaded} ({detail}), origin \"disk\"; 0 network/process attempts under HF_HUB_OFFLINE=1 and a guard that blocked all {} self-test probes",
            probes.len()
        ),
        revision: None,
    })
}

/// One check and what became of it.
#[derive(Clone, Debug)]
pub struct Check {
    pub id: String,
    pub title: String,
    /// `pass`, `fail` or `not-run`.
    pub state: String,
    pub detail: Option<String>,
}

pub struct Summary {
    pub passed: Vec<String>,
    pub failed: Vec<String>,
    pub not_run: Vec<String>,
    pub verdict: String,
}

/// Counts by state, and the one-line verdict the log and the job summary share.
#[must_use]
pub fn summarize_checks(checks: &[Check]) -> Summary {
    let ids = |wanted: &dyn Fn(&str) -> bool| -> Vec<String> {
        checks
            .iter()
            .filter(|c| wanted(&c.state))
            .map(|c| c.id.clone())
            .collect()
    };
    let passed = ids(&|s| s == "pass");
    let failed = ids(&|s| s == "fail");
    let not_run = ids(&|s| s != "pass" && s != "fail");
    let verdict = if !failed.is_empty() {
        let after = if not_run.is_empty() {
            String::new()
        } else {
            format!(" (not run after it: {})", not_run.join(", "))
        };
        format!("FAILED: {}{after}", failed.join(", "))
    } else if !not_run.is_empty() {
        format!("NOT RUN: {}", not_run.join(", "))
    } else {
        format!("PASS: {}/{} checks", passed.len(), checks.len())
    };
    Summary {
        passed,
        failed,
        not_run,
        verdict,
    }
}

/// 1 on a failure, 3 on a check that did not run, 0 only when every check passed.
#[must_use]
pub fn exit_code_for_checks(checks: &[Check]) -> u8 {
    if checks.iter().any(|c| c.state == "fail") {
        1
    } else if checks.iter().any(|c| c.state != "pass") {
        3
    } else {
        0
    }
}

fn state_label(state: &str) -> &str {
    match state {
        "pass" => "PASS",
        "fail" => "FAIL",
        "not-run" => "NOT RUN",
        other => other,
    }
}

#[must_use]
pub fn format_weights_report(checks: &[Check], model: Option<&str>) -> String {
    let width = checks.iter().map(|c| len16(&c.id)).max().unwrap_or(0);
    let mut lines = vec![
        String::new(),
        "Live verify: local model weights".to_owned(),
        "================================".to_owned(),
    ];
    if let Some(model) = model.filter(|m| !m.is_empty()) {
        lines.push(format!("model: {model}"));
    }
    lines.push(String::new());
    let indent = " ".repeat(width);
    for check in checks {
        lines.push(format!(
            "{:<width$}  {:<7}  {}",
            check.id,
            state_label(&check.state),
            check.title
        ));
        if let Some(detail) = check.detail.as_deref().filter(|d| !d.is_empty()) {
            let rows: Vec<&str> = sb_js::trim(detail).split('\n').collect();
            lines.push(format!("{indent}  {}", rows.join(&format!("\n{indent}  "))));
        }
    }
    lines.push(String::new());
    lines.push(format!("Verdict: {}", summarize_checks(checks).verdict));
    lines.join("\n")
}

#[must_use]
pub fn format_weights_step_summary(checks: &[Check], model: Option<&str>) -> String {
    use crate::scripts::ci::live_verify_providers::cell;
    let mut lines = vec![
        format!(
            "### Live verify: local weights — {}",
            summarize_checks(checks).verdict
        ),
        String::new(),
    ];
    if let Some(model) = model.filter(|m| !m.is_empty()) {
        lines.push(format!("Model: {}", cell(model)));
        lines.push(String::new());
    }
    lines.push("| Check | Result | Detail |".to_owned());
    lines.push("|---|---|---|".to_owned());
    for check in checks {
        lines.push(format!(
            "| {} | {} | {} |",
            cell(&check.title),
            state_label(&check.state),
            cell(check.detail.as_deref().unwrap_or(""))
        ));
    }
    format!("{}\n", lines.join("\n"))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Flags {
    pub model: Option<String>,
    pub root: Option<String>,
    pub keep: bool,
    pub phase: Option<String>,
}

/// # Errors
///
/// An unknown argument, a flag without its value or an unknown phase.
pub fn parse_weights_args(argv: &[String], cwd: &str) -> Result<Flags, String> {
    let mut flags = Flags::default();
    let mut args = argv.iter();
    while let Some(arg) = args.next() {
        if arg == "--keep" {
            flags.keep = true;
            continue;
        }
        if !["--model", "--root", "--phase"].contains(&arg.as_str()) {
            return Err(format!("Unknown argument: {arg}"));
        }
        let Some(value) = args.next().filter(|v| !v.starts_with("--")) else {
            return Err(format!("Missing value for {arg}"));
        };
        if arg == "--model" {
            flags.model = Some(value.clone());
        } else if arg == "--root" {
            flags.root = Some(path::resolve(&[value], || cwd.to_owned()));
        } else if value == "adopt" {
            flags.phase = Some(value.clone());
        } else {
            return Err(format!("Unknown phase: {value}"));
        }
    }
    Ok(flags)
}

struct CheckRun<'a> {
    checks: Vec<Check>,
    out: &'a mut dyn FnMut(&str),
}

impl CheckRun<'_> {
    fn waiting(&self) -> bool {
        !self.checks.iter().any(|c| c.state == "fail")
    }

    /// Records what check `id` came to; after a failure every later one stays NOT RUN.
    fn done(&mut self, id: &str, ran: Option<Result<String, String>>) {
        let Some(check) = self.checks.iter_mut().find(|c| c.id == id) else {
            return;
        };
        let Some(ran) = ran else {
            check.detail = Some("not run: an earlier check failed".to_owned());
            return;
        };
        let (state, detail) = match ran {
            Ok(detail) => ("pass", detail),
            Err(detail) => ("fail", detail),
        };
        state.clone_into(&mut check.state);
        let tail = if detail.is_empty() {
            String::new()
        } else {
            format!(" — {detail}")
        };
        let line = format!(
            "live-verify-weights: [{}] {}{tail}",
            state_label(state),
            check.title
        );
        check.detail = Some(detail);
        (self.out)(&line);
    }

    fn run(&mut self, id: &str, check: impl FnOnce() -> Result<String, String>) {
        let ran = self.waiting().then(check);
        self.done(id, ran);
    }
}

fn must(condition: bool, message: impl FnOnce() -> String) -> Result<(), String> {
    if condition { Ok(()) } else { Err(message()) }
}

#[derive(Default)]
struct Spawned {
    /// `None`: ended by a signal, or never started.
    status: Option<i32>,
    stdout: String,
    stderr: String,
    /// The message of `result.error`.
    error: Option<String>,
}

#[cfg(unix)]
fn launch(
    command: &str,
    args: &[&str],
    env: &Env,
) -> io::Result<(std::process::Child, [Option<UnixStream>; 2])> {
    let start = |program: &str, before: Option<&str>| {
        let (stdout, their_stdout) = UnixStream::pair()?;
        let (stderr, their_stderr) = UnixStream::pair()?;
        stdout.set_nonblocking(true)?;
        stderr.set_nonblocking(true)?;
        let mut child = Command::new(program)
            .args(before)
            .args(args)
            .env_clear()
            .envs(env)
            .stdin(Stdio::piped())
            .stdout(OwnedFd::from(their_stdout))
            .stderr(OwnedFd::from(their_stderr))
            .spawn()?;
        drop(child.stdin.take());
        Ok::<_, io::Error>((child, [Some(stdout), Some(stderr)]))
    };
    match start(command, None) {
        // `execvp`, which starts Node's children, gives a file without a `#!` line to `sh`.
        Err(e) if e.raw_os_error() == Some(libc::ENOEXEC) => start("/bin/sh", Some(command)),
        started => started,
    }
}

/// Reads what has arrived on `pipe`, which is `None` from its end on. True when all pipes
/// together brought more than [`MAX_BUFFER`].
#[cfg(unix)]
fn hear(pipe: &mut Option<UnixStream>, into: &mut Vec<u8>, total: &mut usize) -> bool {
    let mut buffer = [0; 65536];
    while let Some(open) = pipe {
        match open.read(&mut buffer) {
            Ok(n) if n > 0 => {
                into.extend(buffer.iter().take(n));
                *total += n;
                if *total > MAX_BUFFER {
                    return true;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return false,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            _ => *pipe = None,
        }
    }
    false
}

/// `spawnSync(command, args, { encoding: "utf8", timeout })`: over when the child has exited and
/// nothing holds its pipes. Past the timeout or the buffer the child gets a `SIGTERM`, the pipes
/// are closed, and what was read so far is kept.
#[cfg(unix)]
fn spawn_sync(command: &str, args: &[&str], env: &Env, timeout_ms: u64) -> Spawned {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let (mut child, mut pipes) = match launch(command, args, env) {
        Ok(launched) => launched,
        Err(e) => {
            let reason = sb_log::node_fs::reason(&e);
            let code = reason.split(':').next().unwrap_or_default();
            return Spawned {
                error: Some(format!("spawnSync {command} {code}")),
                ..Spawned::default()
            };
        }
    };
    let mut heard = [Vec::new(), Vec::new()];
    let mut total = 0;
    let (status, failure) = loop {
        let status = child.try_wait().ok().flatten();
        let over = pipes
            .iter_mut()
            .zip(&mut heard)
            .any(|(pipe, into)| hear(pipe, into, &mut total));
        let failure = if over {
            "ENOBUFS"
        } else if status.is_some() && pipes.iter().all(Option::is_none) {
            break (status, None);
        } else if Instant::now() >= deadline {
            "ETIMEDOUT"
        } else {
            std::thread::sleep(Duration::from_millis(2));
            continue;
        };
        if status.is_none() {
            send_signal(child.id(), libc::SIGTERM);
        }
        drop(pipes);
        break (child.wait().ok(), Some(failure));
    };
    let [stdout, stderr] = heard.map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    Spawned {
        status: status.and_then(|s| s.code()),
        stdout,
        stderr,
        error: failure.map(|code| format!("spawnSync {command} {code}")),
    }
}

/// Never reached: the run refuses Windows before it starts anything.
#[cfg(not(unix))]
fn spawn_sync(command: &str, _: &[&str], _: &Env, _: u64) -> Spawned {
    Spawned {
        error: Some(format!("spawnSync {command} ENOSYS")),
        ..Spawned::default()
    }
}

fn exit_of(status: Option<i32>) -> String {
    status.map_or_else(|| "null".to_owned(), |s| s.to_string())
}

fn last400(text: &str) -> String {
    slice16(text, -400, None).into_owned()
}

fn run_tool(command: &str, args: &[&str], env: &Env, timeout_ms: u64) -> Result<String, String> {
    if command.is_empty() {
        return Err("The argument 'file' cannot be empty. Received ''".to_owned());
    }
    let ran = spawn_sync(command, args, env, timeout_ms);
    let output = sb_js::trim(&format!("{}{}", ran.stdout, ran.stderr)).to_owned();
    if ran.error.is_some() || ran.status != Some(0) {
        return Err(format!(
            "{} {} failed ({}): {}",
            path::basename(command),
            args.join(" "),
            ran.error
                .unwrap_or_else(|| format!("exit {}", exit_of(ran.status))),
            last400(&output)
        ));
    }
    Ok(output)
}

fn read_json(file: &str) -> Result<Value, String> {
    parse(&read_text(file)?).map_err(|e| e.message.to_string())
}

fn format_bytes(bytes: u64) -> String {
    let fixed =
        |unit: u64, digits| to_fixed(bytes as f64 / unit as f64, digits).unwrap_or_default();
    if bytes >= 1024 * 1024 * 1024 {
        format!("{} GiB", fixed(1024 * 1024 * 1024, 2))
    } else if bytes >= 1024 * 1024 {
        format!("{} MiB", fixed(1024 * 1024, 1))
    } else {
        format!("{bytes} bytes")
    }
}

/// Bytes of every file in one snapshot, following the cache's symlinks into `blobs/`.
fn snapshot_bytes(dir: &str, depth: &mut DepthGuard) -> Result<u64, String> {
    let mut total = 0;
    let listed = fs::read_dir(dir).map_err(|e| fs_error(&e, "scandir", dir))?;
    for entry in listed {
        let entry = entry.map_err(|e| fs_error(&e, "scandir", dir))?;
        let full = path::join(&[dir, &entry.file_name().to_string_lossy()]);
        let stat = fs::metadata(&full).map_err(|e| fs_error(&e, "stat", &full))?;
        if stat.is_dir() {
            total += depth
                .enter(|depth| snapshot_bytes(&full, depth))
                .map_err(|e| e.message.to_string())??;
        } else {
            total += stat.len();
        }
    }
    Ok(total)
}

/// What the run takes from the process it is part of.
pub struct World<'a> {
    pub env: &'a Env,
    /// The checkout.
    pub root: &'a str,
    pub cwd: &'a str,
    /// This program and the command, before the flags of the adoption process.
    pub adopt_command: &'a [String],
}

/// The adoption process: guard first, then adoption and readiness.
fn adopt_phase(model: Option<&str>, env: &Env, out: &mut dyn FnMut(&str)) -> Result<u8, String> {
    network_guard::install();
    let mut report = Object::new();
    if let Some(offline) = env.get("HF_HUB_OFFLINE") {
        report.insert("offline", Value::from(offline.as_str()));
    }
    let mut probes = Object::new();
    for (probe, blocked) in network_guard::self_test() {
        probes.insert(probe, Value::Bool(blocked));
    }
    report.insert("guardSelfTest", Value::Object(probes));
    match model.and_then(get_model_spec) {
        Some(spec) => {
            let outcomes = adopt_downloaded_weights(&LOCAL_MODEL_CATALOG);
            if let Some(found) = outcomes.iter().find(|o| Some(o.model_id.as_str()) == model) {
                report.insert("outcome", Value::from(found.outcome.as_str()));
                if let Some(detail) = &found.detail {
                    report.insert("outcomeDetail", Value::from(detail.as_str()));
                }
                if let Some(revision) = &found.revision {
                    report.insert("revision", Value::from(revision.as_str()));
                }
            }
            report.insert("readyAfter", Value::Bool(model_weights_present(spec)));
        }
        None => {
            let error = format!("no catalog model {}", model.unwrap_or("null"));
            report.insert("error", Value::from(error.as_str()));
        }
    }
    report.insert(
        "attempts",
        Value::Array(
            network_guard::attempts()
                .iter()
                .map(|a| Value::from(a.as_str()))
                .collect(),
        ),
    );
    let text = stringify(&Value::Object(report)).map_err(|e| thrown(&e))?;
    out(&format!("{ADOPT_RESULT_PREFIX}{text}"));
    Ok(0)
}

/// The command line.
pub fn main(
    argv: &[String],
    world: &World<'_>,
    out: &mut dyn FnMut(&str),
    err: &mut dyn FnMut(&str),
) -> u8 {
    match run(argv, world, out, err) {
        Ok(code) => code,
        Err(message) => {
            err(&uncaught(&message));
            1
        }
    }
}

fn run(
    argv: &[String],
    world: &World<'_>,
    out: &mut dyn FnMut(&str),
    err: &mut dyn FnMut(&str),
) -> Result<u8, String> {
    let flags = match parse_weights_args(argv, world.cwd) {
        Ok(flags) => flags,
        Err(message) => {
            err(&format!("live-verify-weights: {message}"));
            return Ok(2);
        }
    };
    for rel in REQUIRED_DIST {
        if !exists(&path::join(&[world.root, "dist", rel])) {
            err(&format!(
                "live-verify-weights: dist/{rel} is missing; run `npm run build` first"
            ));
            return Ok(2);
        }
    }
    // Adoption reads the cache and nothing else, so it runs anywhere.
    if flags.phase.is_some() {
        return adopt_phase(flags.model.as_deref(), world.env, out);
    }
    if cfg!(windows) {
        err(
            "live-verify-weights: the runner's venv layout (venv/bin/python3) is POSIX; run this on Linux or macOS",
        );
        return Ok(2);
    }

    if let Some(root) = flags.root.as_deref().filter(|r| exists(r)) {
        let mut listed = fs::read_dir(root).map_err(|e| fs_error(&e, "scandir", root))?;
        if listed.next().is_some() {
            err(&format!(
                "live-verify-weights: --root {root} is not empty; the run needs a fresh install root"
            ));
            return Ok(2);
        }
    }
    let root = match &flags.root {
        Some(root) => root.clone(),
        None => make_temp(world.env, "strada-live-weights-")?,
    };
    make_dirs(&root)?;
    // What the runner, and every child from here, finds in the environment.
    let mut env = world.env.clone();
    for (name, value) in [
        ("STRADA_ASSETS_LOCAL_ROOT", root.as_str()),
        ("HF_HUB_DISABLE_PROGRESS_BARS", "1"),
    ] {
        env.insert(name.to_owned(), value.to_owned());
    }

    set_env(Some(env.clone().into_iter().collect()));
    let performed = perform(&flags, world, &env, &root, out);
    set_env(None);
    let (checks, model) = performed?;
    out(&format_weights_report(&checks, model.as_deref()));
    if let Some(file) = env.get("GITHUB_STEP_SUMMARY").filter(|f| !f.is_empty()) {
        let summary = format_weights_step_summary(&checks, model.as_deref());
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(file)
            .and_then(|mut f| f.write_all(summary.as_bytes()))
            .map_err(|e| fs_error(&e, "open", file))?;
    }
    if flags.keep {
        out(&format!("live-verify-weights: install root kept at {root}"));
    } else {
        remove_all(&root);
    }
    Ok(exit_code_for_checks(&checks))
}

/// The six checks; the model line of the report comes back with them.
fn perform(
    flags: &Flags,
    world: &World<'_>,
    env: &Env,
    root: &str,
    out: &mut dyn FnMut(&str),
) -> Result<(Vec<Check>, Option<String>), String> {
    let lock_path = path::join(&[root, WEIGHTS_LOCK_FILE]);
    let venv_python = path::join(&[root, "venv", "bin", "python3"]);
    let mut run = CheckRun {
        checks: WEIGHTS_CHECKS
            .iter()
            .map(|(id, title)| Check {
                id: (*id).to_owned(),
                title: (*title).to_owned(),
                state: "not-run".to_owned(),
                detail: None,
            })
            .collect(),
        out,
    };
    let mut context: Option<String> = None;
    let mut spec: Option<&'static LocalModelSpec> = None;
    let mut downloaded = String::new();
    // A later check is reached only after `model` passed, so it has its spec.
    let chosen = |spec: Option<&'static LocalModelSpec>| {
        spec.ok_or_else(|| "the catalog is empty".to_owned())
    };

    run.run("model", || {
        let wanted = flags.model.as_deref().filter(|m| !m.is_empty());
        spec = match wanted {
            Some(id) => get_model_spec(id),
            None => {
                let sizes: Vec<(f64, f64)> = LOCAL_MODEL_CATALOG
                    .iter()
                    .map(|s| (s.disk_gb, s.min_ram_gb))
                    .collect();
                smallest_model(&sizes).and_then(|i| LOCAL_MODEL_CATALOG.get(i))
            }
        };
        let found = spec.ok_or_else(|| {
            wanted.map_or_else(
                || "the catalog is empty".to_owned(),
                |id| format!("no catalog model \"{id}\""),
            )
        })?;
        let files = match found.weight_files.as_ref().filter(|f| !f.is_empty()) {
            Some(files) => format!("files {}", files.join(", ")),
            None => "pipeline folder".to_owned(),
        };
        let line = format!(
            "{} ({}, {files}, ~{} GB)",
            found.id,
            found.weights_ref,
            number_to_string(found.disk_gb)
        );
        let how = if wanted.is_some() {
            ", chosen with --model"
        } else {
            ", smallest by disk size"
        };
        let said = format!("{line}{how}");
        context = Some(line);
        Ok(said)
    });

    run.run("venv", || {
        let found = chosen(spec)?;
        let python = env
            .get("LIVE_VERIFY_PYTHON")
            .map_or("python3", String::as_str);
        let version = run_tool(python, &["--version"], env, 30_000)?;
        run_tool(
            python,
            &["-m", "venv", &path::join(&[root, "venv"])],
            env,
            180_000,
        )?;
        let packages = fetch_packages_for(found.weight_files.as_deref());
        let mut install = vec![
            "-m",
            "pip",
            "install",
            "--disable-pip-version-check",
            "--quiet",
        ];
        install.extend(packages);
        run_tool(&venv_python, &install, env, 900_000)?;
        let hub = run_tool(
            &venv_python,
            &[
                "-c",
                "import huggingface_hub; print(huggingface_hub.__version__)",
            ],
            env,
            60_000,
        )?;
        Ok(format!(
            "{version}; installed {} (huggingface_hub {})",
            packages.join(" "),
            hub.split('\n').next_back().unwrap_or_default()
        ))
    });

    let fetched = run
        .waiting()
        .then(|| download(chosen(spec)?, env, root, run.out));
    run.done("download", fetched);

    run.run("pin", || {
        let found = chosen(spec)?;
        must(exists(&lock_path), || {
            format!("{WEIGHTS_LOCK_FILE} was not written")
        })?;
        let verdict =
            evaluate_download_pin(&read_json(&lock_path)?, &found.id, &found.weights_ref)?;
        must(verdict.ok, || verdict.detail.clone())?;
        downloaded = verdict.revision.unwrap_or_default();
        // The project's own reader must agree with the raw file.
        let pins = read_weights_lock(&lock_path)
            .map_err(|detail| format!("readWeightsLock refused the file: {detail}"))?;
        must(
            pin_for(&pins, &found.id, &found.weights_ref).map(|p| &p.revision) == Some(&downloaded),
            || "readWeightsLock/pinFor do not return the recorded revision".to_owned(),
        )?;
        // What the hub served is what landed in the cache.
        let hub_dir = hf_weights_dir(&found.weights_ref);
        let snapshot = path::join(&[&hub_dir, "snapshots", &downloaded]);
        must(exists(&snapshot), || {
            format!("no cache snapshot {downloaded}")
        })?;
        let refs = read_text(&path::join(&[&hub_dir, "refs", "main"]))?;
        let refs = sb_js::trim(&refs);
        must(refs == downloaded, || {
            format!("refs/main names {refs}, not the pinned {downloaded}")
        })?;
        context = context
            .take()
            .map(|line| format!("{line}, commit {downloaded}"));
        Ok(format!(
            "{}; refs/main and snapshots/{}… agree ({})",
            verdict.detail,
            downloaded.get(..12).unwrap_or_default(),
            format_bytes(snapshot_bytes(&snapshot, &mut DepthGuard::new(512))?)
        ))
    });

    run.run("readiness", || {
        let found = chosen(spec)?;
        must(model_weights_present(found), || {
            "modelWeightsPresent is false for the pinned download".to_owned()
        })?;
        // Control: a pin whose snapshot is not on disk must NOT read as ready.
        let pin = read_pin(&lock_path, &found.id)?;
        let zeros = "0".repeat(40);
        let absent = if downloaded == zeros {
            "f".repeat(40)
        } else {
            zeros
        };
        let moved = WeightsPin {
            revision: absent,
            ..pin.clone()
        };
        let at_absent = record_weights_pin(&lock_path, &found.id, &moved, false)
            .map(|_| model_weights_present(found))
            .map_err(|e| e.to_string());
        record_weights_pin(&lock_path, &found.id, &pin, false).map_err(|e| e.to_string())?;
        let at_absent = at_absent?;
        must(!at_absent, || {
            "modelWeightsPresent was true with a pin whose snapshot is not on disk".to_owned()
        })?;
        must(model_weights_present(found), || {
            "modelWeightsPresent is false after the pin was restored".to_owned()
        })?;
        Ok(format!(
            "modelWeightsPresent is true at {}…, and false with the pin moved to a commit not on disk",
            downloaded.get(..12).unwrap_or_default()
        ))
    });

    run.run("adoption", || {
        adoption(chosen(spec)?, &downloaded, &lock_path, world, env, root)
    });

    Ok((run.checks, context))
}

fn read_pin(lock_path: &str, id: &str) -> Result<WeightsPin, String> {
    let missing = || format!("Cannot read properties of undefined (reading '{id}')");
    let pins = read_weights_lock(lock_path).map_err(|_| missing())?;
    let wanted = JsString::from(id);
    pins.iter()
        .find(|(own, _)| *own == wanted)
        .map(|(_, pin)| pin.clone())
        .ok_or_else(missing)
}

/// The runner's own fetch, on a thread of its own: each progress line is printed as it comes.
fn download(
    spec: &'static LocalModelSpec,
    env: &Env,
    root: &str,
    out: &mut dyn FnMut(&str),
) -> Result<String, String> {
    make_dirs(&path::join(&[root, "weights"]))?;
    let started = sb_rt::date_now();
    let vars = env.clone().into_iter().collect();
    let (say, heard) = mpsc::channel::<String>();
    let fetch = std::thread::spawn(move || {
        set_env(Some(vars));
        let fetched = sb_rt::run(async move {
            let progress: Progress = Some(Rc::new(move |line: &str| {
                // The other end listens until this one is dropped.
                let _ = say.send(line.to_owned());
            }));
            LocalModelRunner::default()
                .fetch_weights_only(spec, &progress)
                .await
        });
        let fetched = fetched.map_err(|e| e.to_string())?.map_err(|e| e.0)?;
        Ok::<_, String>((fetched.ok, fetched.detail.to_string_lossy()))
    });
    for line in heard {
        out(&format!("live-verify-weights:   runner: {line}"));
    }
    let (ok, detail) = fetch
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))?;
    must(ok, || format!("the runner's fetch failed: {detail}"))?;
    let seconds = round((sb_rt::date_now() - started) / 1000.0);
    let hub = env
        .get("HF_ENDPOINT")
        .map_or("https://huggingface.co", String::as_str);
    Ok(format!(
        "{}, from {hub} in {} s",
        detail.strip_suffix('.').unwrap_or(&detail),
        number_to_string(seconds)
    ))
}

/// An install cached before the lock existed: the weights on disk, no pin.
fn adoption(
    spec: &LocalModelSpec,
    downloaded: &str,
    lock_path: &str,
    world: &World<'_>,
    env: &Env,
    root: &str,
) -> Result<String, String> {
    let mut lock = read_json(lock_path)?;
    match &mut lock {
        Value::Object(o) => match o.get_mut("models") {
            Some(Value::Object(models)) => {
                models.remove(spec.id.as_str());
            }
            Some(Value::Null | Value::Undefined) | None => {
                return Err("Cannot convert undefined or null to object".to_owned());
            }
            Some(_) => {}
        },
        _ => return Err("Cannot convert undefined or null to object".to_owned()),
    }
    let text = stringify_pretty(&lock, "  ").map_err(|e| e.message.to_string())? + "\n";
    fs::write(lock_path, text).map_err(|e| fs_error(&e, "open", lock_path))?;

    let mut child_env = env.clone();
    child_env.insert("STRADA_ASSETS_LOCAL_ROOT".to_owned(), root.to_owned());
    child_env.insert("HF_HUB_OFFLINE".to_owned(), "1".to_owned());
    let (program, command) = world
        .adopt_command
        .split_first()
        .ok_or_else(|| "no adoption command".to_owned())?;
    let mut args: Vec<&str> = command.iter().map(String::as_str).collect();
    args.extend(["--phase", "adopt", "--model", &spec.id]);
    let child = spawn_sync(program, &args, &child_env, 120_000);
    let line = child
        .stdout
        .split('\n')
        .find_map(|line| line.strip_prefix(ADOPT_RESULT_PREFIX));
    let Some(line) = line else {
        return Err(format!(
            "the adoption process printed no result (exit {}): {}",
            exit_of(child.status),
            last400(sb_js::trim(&child.stderr))
        ));
    };
    let lock = if exists(lock_path) {
        read_json(lock_path)?
    } else {
        Value::Undefined
    };
    let report = parse(line).map_err(|e| e.message.to_string())?;
    let verdict = evaluate_adoption(&spec.id, &spec.weights_ref, downloaded, &lock, &report)?;
    must(verdict.ok, || verdict.detail.clone())?;
    Ok(verdict.detail)
}

#[cfg(all(test, unix))]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn sh(script: &str, timeout_ms: u64) -> Spawned {
        let env = Env::from_iter([("PATH".to_owned(), "/usr/bin:/bin".to_owned())]);
        spawn_sync("sh", &["-c", script], &env, timeout_ms)
    }

    #[test]
    fn a_tool_past_its_time_is_asked_to_end_and_what_it_printed_is_kept() {
        let dir = make_temp(&Env::default(), "strada-late-").unwrap();
        let told = path::join(&[&dir, "told"]);
        let ran = sh(
            &format!(
                "trap 'echo told > \"{told}\"; exit 0' TERM; echo partial; echo loud >&2; while :; do sleep 0.05; done"
            ),
            1_500,
        );
        let was_told = exists(&told);
        remove_all(&dir);
        assert_eq!(ran.error.as_deref(), Some("spawnSync sh ETIMEDOUT"));
        assert_eq!(
            (ran.stdout.as_str(), ran.stderr.as_str()),
            ("partial\n", "loud\n")
        );
        assert!(was_told);
    }

    #[test]
    fn a_pipe_held_by_what_the_tool_left_behind_runs_into_the_timeout() {
        let started = Instant::now();
        let ran = sh("sleep 20 & echo v", 1_500);
        assert_eq!(ran.error.as_deref(), Some("spawnSync sh ETIMEDOUT"));
        assert_eq!((ran.status, ran.stdout.as_str()), (Some(0), "v\n"));
        assert!(started.elapsed() < Duration::from_secs(15));
    }

    #[test]
    fn the_buffer_is_one_for_both_streams() {
        let print = |bytes: usize| format!("head -c {bytes} /dev/zero");
        let half = MAX_BUFFER / 2;
        let full = sh(&format!("{0}; {0} >&2", print(half)), 60_000);
        assert_eq!((full.error, full.status), (None, Some(0)));
        let over = sh(&format!("{0}; {0} >&2", print(half + 1)), 60_000);
        assert_eq!(over.error.as_deref(), Some("spawnSync sh ENOBUFS"));
    }
}
