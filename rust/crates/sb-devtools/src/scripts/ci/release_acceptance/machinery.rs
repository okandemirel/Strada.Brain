//! `ScenarioRun`, `run` and the helpers on the file system and on release file sets.

use std::fs;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use sb_js::json::Value;
use sb_log::runtime_paths::Env;

use super::report::{Scenario, ScenarioResult, State, Step, StepState};
use crate::scripts::support;

/// The steps of one scenario as they are measured.
pub(super) struct ScenarioRun {
    scenario: Scenario,
    steps: Vec<Step>,
    started_at: f64,
    failure: Option<String>,
}

pub(super) fn date_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_millis() as f64)
}

impl ScenarioRun {
    pub(super) fn new(scenario: Scenario) -> Self {
        Self {
            scenario,
            steps: Vec::new(),
            started_at: date_now(),
            failure: None,
        }
    }

    /// Records a measured step; a text it answers is the detail.
    pub(super) fn step(
        &mut self,
        name: &str,
        work: impl FnOnce() -> Result<Option<String>, String>,
    ) -> bool {
        match work() {
            Ok(detail) => {
                self.steps.push(Step {
                    name: name.to_owned(),
                    state: StepState::Ok,
                    detail: detail.filter(|d| !d.is_empty()),
                });
                true
            }
            Err(message) => {
                self.failure = Some(format!("{name}: {message}"));
                self.steps.push(Step {
                    name: name.to_owned(),
                    state: StepState::Failed,
                    detail: Some(message),
                });
                false
            }
        }
    }

    /// A step nothing could look at.
    pub(super) fn unmeasured(&mut self, name: &str, detail: String) {
        self.steps.push(Step {
            name: name.to_owned(),
            state: StepState::NotMeasured,
            detail: Some(detail),
        });
    }

    pub(super) fn proven(self) -> ScenarioResult {
        self.result(State::Proven, None)
    }

    pub(super) fn failed(mut self) -> ScenarioResult {
        let reason = self.failure.take();
        self.result(State::Failed, reason)
    }

    pub(super) fn not_run(self, reason: String) -> ScenarioResult {
        self.result(State::NotRun, Some(reason))
    }

    fn result(self, state: State, reason: Option<String>) -> ScenarioResult {
        let mut result =
            ScenarioResult::of(&self.scenario, state, reason.filter(|r| !r.is_empty()));
        result.steps = self.steps;
        result.duration_ms = Some(date_now() - self.started_at);
        result
    }
}

pub(super) fn assert(condition: bool, message: impl FnOnce() -> String) -> Result<(), String> {
    if condition { Ok(()) } else { Err(message()) }
}

/// What `run` answers.
pub(super) struct Ran {
    /// `null` for a child that a signal ended or that never started.
    pub code: Option<i32>,
    pub output: String,
}

impl Ran {
    pub(super) fn code_text(&self) -> String {
        support::or_null(self.code.as_ref())
    }

    /// `result.output.trim().slice(-n)`.
    pub(super) fn tail(&self, n: usize) -> String {
        support::last_units(sb_js::trim(&self.output), n)
    }

    pub(super) fn last_line(&self) -> Option<String> {
        support::last_line(&self.output).map(str::to_owned)
    }
}

pub(super) struct RunOptions<'a> {
    pub cwd: &'a str,
    pub env: &'a Env,
    pub timeout_ms: f64,
}

const MAX_BUFFER: usize = 32 * 1024 * 1024;

/// The message of the range check `spawnSync` makes of its timeout.
fn check_timeout(ms: f64) -> Result<(), String> {
    let shown = sb_js::number::number_to_string(ms);
    if !ms.is_finite() || ms.fract() != 0.0 {
        return Err(format!(
            "The value of \"timeout\" is out of range. It must be an integer. Received {shown}"
        ));
    }
    if !(0.0..=9_007_199_254_740_991.0).contains(&ms) {
        return Err(format!(
            "The value of \"timeout\" is out of range. It must be >= 0 && <= 9007199254740991. Received {shown}"
        ));
    }
    Ok(())
}

/// `spawnSync` with both streams captured. A child past its time gets `SIGTERM`.
pub(super) fn run(command: &str, args: &[&str], options: &RunOptions) -> Result<Ran, String> {
    check_timeout(options.timeout_ms)?;
    let spawned = Command::new(command)
        .args(args)
        .current_dir(options.cwd)
        .env_clear()
        .envs(options.env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    // A command that cannot be started has no status and no output.
    let Ok(mut child) = spawned else {
        return Ok(Ran {
            code: None,
            output: String::new(),
        });
    };
    let collect = |from: Option<Box<dyn Read + Send>>| {
        let into = Arc::new(Mutex::new(Vec::new()));
        let shared = Arc::clone(&into);
        let reader = from.map(|mut from| {
            std::thread::spawn(move || {
                let mut chunk = [0_u8; 65536];
                loop {
                    let n = match from.read(&mut chunk) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => n,
                    };
                    let mut bytes = shared.lock().unwrap_or_else(PoisonError::into_inner);
                    if bytes.len() < MAX_BUFFER {
                        bytes.extend_from_slice(chunk.get(..n).unwrap_or_default());
                    }
                }
            })
        });
        (into, reader)
    };
    let out = collect(
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    );
    let err = collect(
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    );
    let started = Instant::now();
    let limit =
        (options.timeout_ms > 0.0).then(|| Duration::from_millis(options.timeout_ms as u64));
    let mut killed = false;
    let mut exited = None;
    loop {
        if exited.is_none() {
            exited = child.try_wait().map_err(|e| e.to_string())?;
        }
        let drained = [&out, &err]
            .iter()
            .all(|(_, r)| r.as_ref().is_none_or(std::thread::JoinHandle::is_finished));
        // Past its time the pipes are closed with the child, whoever else still holds them.
        if exited.is_some() && (drained || killed) {
            break;
        }
        if !killed && limit.is_some_and(|limit| started.elapsed() >= limit) {
            killed = true;
            #[cfg(unix)]
            if exited.is_none() {
                support::send_signal(child.id(), libc::SIGTERM);
            }
            #[cfg(not(unix))]
            let _ = child.kill();
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let take = |bytes: &Arc<Mutex<Vec<u8>>>| {
        let bytes = bytes.lock().unwrap_or_else(PoisonError::into_inner);
        String::from_utf8_lossy(&bytes).into_owned()
    };
    let code = exited.and_then(|status| status.code());
    Ok(Ran {
        code: code.filter(|_| !killed || exited.is_some()),
        output: format!("{}{}", take(&out.0), take(&err.0)),
    })
}

/// `execFileSync` of `tar`, which throws with what was printed to the error stream.
pub(super) fn tar(env: &Env, cwd: &str, args: &[&str]) -> Result<Vec<u8>, String> {
    let output = Command::new("tar")
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(env)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("spawnSync tar {}", sb_log::node_fs::reason(&e)))?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    let mut message = format!("Command failed: tar {}", args.join(" "));
    if !output.stderr.is_empty() {
        message.push('\n');
        message.push_str(&String::from_utf8_lossy(&output.stderr));
    }
    Err(message)
}

pub(super) fn read_text(path: &str) -> Result<String, String> {
    fs::read(path)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .map_err(|e| support::fs_error(&e, "open", path))
}

pub(super) fn read_json(path: &str) -> Result<Value, String> {
    sb_js::json::parse(&read_text(path)?).map_err(|e| e.message)
}

/// `${value}`; a property that is not there reads `undefined`.
pub(super) fn shown(value: &Value) -> String {
    sb_js::template_string(value, &mut sb_js::DepthGuard::new(512)).unwrap_or_else(|e| e.message)
}

/// `value.<key>`.
pub(super) fn property(value: &Value, key: &str) -> Result<Value, String> {
    match value {
        Value::Null | Value::Undefined => Err(format!(
            "Cannot read properties of {} (reading '{key}')",
            shown(value)
        )),
        _ => Ok(value.get(key).cloned().unwrap_or(Value::Undefined)),
    }
}

/// `!!value`.
pub(super) fn truthy(value: &Value) -> bool {
    match value {
        Value::Undefined | Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// `readdirSync(dir)`.
pub(super) fn read_dir(dir: &str) -> Result<Vec<String>, String> {
    let failed = |e: std::io::Error| support::fs_error(&e, "scandir", dir);
    let mut names = Vec::new();
    for entry in fs::read_dir(dir).map_err(failed)? {
        names.push(
            entry
                .map_err(failed)?
                .file_name()
                .to_string_lossy()
                .into_owned(),
        );
    }
    names.sort();
    Ok(names)
}

pub(super) fn make_dirs(dir: &str) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| support::fs_error(&e, "mkdir", dir))
}

/// `symlinkSync(target, link, "dir")`.
pub(super) fn symlink(target: &str, link: &str) -> Result<(), String> {
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(target, link);
    #[cfg(not(unix))]
    let made = std::os::windows::fs::symlink_dir(target, link);
    made.map_err(|e| {
        format!(
            "{}, symlink '{target}' -> '{link}'",
            sb_log::node_fs::reason(&e)
        )
    })
}

/// `cpSync(from, to, { recursive: true, force: true })`.
pub(super) fn copy_tree(from: &str, to: &str, depth: usize) -> Result<(), String> {
    let kind = fs::symlink_metadata(from).map_err(|e| support::fs_error(&e, "lstat", from))?;
    if depth > 256 {
        return Err("Maximum call stack size exceeded".to_owned());
    }
    if kind.is_dir() {
        if fs::symlink_metadata(to).is_ok_and(|m| !m.is_dir()) {
            return Err(format!(
                "Cannot overwrite non-directory with directory: {to}"
            ));
        }
        make_dirs(to)?;
        for name in read_dir(from)? {
            copy_tree(
                &sb_js::path::join(&[from, &name]),
                &sb_js::path::join(&[to, &name]),
                depth + 1,
            )?;
        }
        return Ok(());
    }
    if fs::symlink_metadata(to).is_ok_and(|m| m.is_dir()) {
        return Err(format!(
            "Cannot overwrite directory with non-directory: {to}"
        ));
    }
    let _ = fs::remove_file(to);
    if kind.file_type().is_symlink() {
        let target = fs::read_link(from).map_err(|e| support::fs_error(&e, "readlink", from))?;
        let target = target.to_string_lossy();
        let target = sb_js::path::resolve(&[&sb_js::path::dirname(from), &target], || {
            sb_js::path::dirname(from)
        });
        return symlink(&target, to);
    }
    fs::copy(from, to)
        .map(|_| ())
        .map_err(|e| support::fs_error(&e, "copyfile", from))
}
