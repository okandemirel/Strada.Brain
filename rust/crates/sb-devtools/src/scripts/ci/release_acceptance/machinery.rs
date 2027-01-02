//! `ScenarioRun`, `run` and the helpers on the file system and on release file sets.

pub(super) use sb_js::json::truthy;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use sb_js::JsString;
use sb_js::json::Value;
use sb_log::runtime_paths::Env;

use super::report::{Scenario, ScenarioResult, State, Step, StepState};
use crate::scripts::support;
pub(super) use crate::scripts::support::{copy_tree, date_now, make_dirs, names_in, symlink};

/// The steps of one scenario as they are measured.
pub(super) struct ScenarioRun {
    scenario: Scenario,
    steps: Vec<Step>,
    started_at: f64,
    failure: Option<JsString>,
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
        work: impl FnOnce() -> Result<Option<String>, JsString>,
    ) -> bool {
        match work() {
            Ok(detail) => {
                self.steps.push(Step {
                    name: name.to_owned(),
                    state: StepState::Ok,
                    detail: detail.filter(|d| !d.is_empty()).map(JsString::from),
                });
                true
            }
            Err(message) => {
                self.failure = Some(told(name.to_owned(), &message));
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
            detail: Some(detail.into()),
        });
    }

    pub(super) fn proven(self) -> ScenarioResult {
        self.result(State::Proven, None)
    }

    pub(super) fn failed(mut self) -> ScenarioResult {
        let reason = self.failure.take();
        self.result(State::Failed, reason)
    }

    pub(super) fn not_run(self, reason: JsString) -> ScenarioResult {
        self.result(State::NotRun, Some(reason))
    }

    fn result(self, state: State, reason: Option<JsString>) -> ScenarioResult {
        let mut result =
            ScenarioResult::of(&self.scenario, state, reason.filter(|r| !r.is_empty()));
        result.steps = self.steps;
        result.duration_ms = Some(date_now() - self.started_at);
        result
    }
}

/// `${what}: ${text}`, where the text may begin with half a pair.
pub(super) fn told(what: String, text: &JsString) -> JsString {
    let mut message = JsString::from(format!("{what}: "));
    message.push(text);
    message
}

pub(super) fn assert<E>(condition: bool, message: impl FnOnce() -> E) -> Result<(), E> {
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
    pub(super) fn tail(&self, n: usize) -> JsString {
        support::last_units(sb_js::trim(&self.output), n)
    }

    /// `${what} exited ${result.code}: ${tail}`.
    pub(super) fn exited(&self, what: &str, n: usize) -> JsString {
        told(format!("{what} exited {}", self.code_text()), &self.tail(n))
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

/// A number as Node's range errors show it: a large whole one in groups of three.
fn received(n: f64) -> String {
    let mut text = sb_js::number::number_to_string(n);
    if n.fract() == 0.0 && n.abs() > 4_294_967_296.0 {
        let start = usize::from(n < 0.0);
        let mut at = sb_js::len16(&text);
        while at >= start + 4 {
            at -= 3;
            text.insert(at, '_');
        }
    }
    text
}

/// The message of the range check `spawnSync` makes of its timeout.
fn check_timeout(ms: f64) -> Result<(), String> {
    let shown = received(ms);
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

/// What a child prints to one stream, until the stream ends or is closed here.
struct Pipe<R> {
    from: Option<R>,
    bytes: Vec<u8>,
}

impl<R: Read> Pipe<R> {
    fn new(from: Option<R>) -> Self {
        Self {
            from,
            bytes: Vec::new(),
        }
    }

    /// Reads once.
    fn read(&mut self) {
        let mut chunk = [0_u8; 65536];
        match self.from.as_mut().map(|from| from.read(&mut chunk)) {
            Some(Ok(n)) if n > 0 => self
                .bytes
                .extend_from_slice(chunk.get(..n).unwrap_or_default()),
            Some(Err(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            _ => self.from = None,
        }
    }
}

/// Which of two pipes can be read now; waits a few milliseconds for one.
#[cfg(unix)]
fn readable<A, B>(out: &Pipe<A>, err: &Pipe<B>) -> [bool; 2]
where
    A: std::os::fd::AsRawFd,
    B: std::os::fd::AsRawFd,
{
    // `poll` passes over a negative descriptor.
    let wanted = |fd: Option<std::os::fd::RawFd>| libc::pollfd {
        fd: fd.unwrap_or(-1),
        events: libc::POLLIN,
        revents: 0,
    };
    let mut both = [
        wanted(out.from.as_ref().map(A::as_raw_fd)),
        wanted(err.from.as_ref().map(B::as_raw_fd)),
    ];
    // SAFETY: `both` is two `pollfd` that live through the call.
    #[allow(unsafe_code)]
    let ready = unsafe { libc::poll(both.as_mut_ptr(), 2, 5) };
    both.map(|pipe| ready > 0 && pipe.revents != 0)
}

/// Without `poll` a thread of its own waits for the text of each pipe.
#[cfg(not(unix))]
struct Threaded(std::sync::mpsc::Receiver<Vec<u8>>);

#[cfg(not(unix))]
impl Threaded {
    fn new(mut from: impl Read + Send + 'static) -> Self {
        let (tell, told) = std::sync::mpsc::sync_channel(0);
        std::thread::spawn(move || {
            let mut chunk = [0_u8; 65536];
            while let Ok(n @ 1..) = from.read(&mut chunk) {
                if tell.send(chunk.iter().take(n).copied().collect()).is_err() {
                    return;
                }
            }
        });
        Self(told)
    }
}

#[cfg(not(unix))]
impl Read for Threaded {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        use std::sync::mpsc::TryRecvError;
        match self.0.try_recv() {
            Ok(bytes) => bytes.as_slice().read(into),
            Err(TryRecvError::Empty) => Err(std::io::ErrorKind::WouldBlock.into()),
            Err(TryRecvError::Disconnected) => Ok(0),
        }
    }
}

#[cfg(not(unix))]
fn readable(out: &Pipe<Threaded>, err: &Pipe<Threaded>) -> [bool; 2] {
    std::thread::sleep(Duration::from_millis(1));
    [out.from.is_some(), err.from.is_some()]
}

fn pairs_of(env: &Env) -> impl Iterator<Item = (String, String)> {
    env.iter().map(|(k, v)| (k.clone(), v.clone()))
}

/// `spawnSync` with both streams captured. A child past its time, or that printed more than
/// `maxBuffer`, gets `SIGTERM`, and its pipes are closed at once.
pub(super) fn run(command: &str, args: &[&str], options: &RunOptions) -> Result<Ran, String> {
    check_timeout(options.timeout_ms)?;
    let spawned = Command::new(command)
        .args(args)
        .current_dir(options.cwd)
        .env_clear()
        .envs(support::node_child_env(pairs_of(options.env)))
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
    let (out, err) = (child.stdout.take(), child.stderr.take());
    #[cfg(not(unix))]
    let (out, err) = (out.map(Threaded::new), err.map(Threaded::new));
    let (mut out, mut err) = (Pipe::new(out), Pipe::new(err));
    let started = Instant::now();
    let limit =
        (options.timeout_ms > 0.0).then(|| Duration::from_millis(options.timeout_ms as u64));
    let mut killed = false;
    // Windows reports a number for a child this ended, where Node reports the signal it sent.
    #[cfg(not(unix))]
    let mut signalled = false;
    let mut exited = None;
    while exited.is_none() || out.from.is_some() || err.from.is_some() {
        let [from_out, from_err] = readable(&out, &err);
        if from_out {
            out.read();
        }
        if from_err {
            err.read();
        }
        if exited.is_none() {
            exited = child.try_wait().map_err(|e| e.to_string())?;
        }
        let flooded = out.bytes.len() + err.bytes.len() > MAX_BUFFER;
        let late = limit.is_some_and(|limit| started.elapsed() >= limit);
        if !killed && (flooded || late) {
            killed = true;
            #[cfg(unix)]
            if exited.is_none() {
                support::send_signal(child.id(), libc::SIGTERM);
            }
            #[cfg(not(unix))]
            if exited.is_none() {
                signalled = child.kill().is_ok();
            }
            // Whoever else still holds them.
            out.from = None;
            err.from = None;
        }
    }
    let code = exited.and_then(|status| status.code());
    #[cfg(not(unix))]
    let code = code.filter(|_| !signalled);
    Ok(Ran {
        code,
        output: format!(
            "{}{}",
            String::from_utf8_lossy(&out.bytes),
            String::from_utf8_lossy(&err.bytes)
        ),
    })
}

/// `execFileSync` of `tar`, which throws with what was printed to the error stream.
pub(super) fn tar(env: &Env, cwd: &str, args: &[&str]) -> Result<Vec<u8>, String> {
    let failed = |e: &std::io::Error| {
        let reason = sb_log::node_fs::reason(e);
        format!(
            "spawnSync tar {}",
            reason.split(':').next().unwrap_or_default()
        )
    };
    // Windows: found where libuv looks, on `PATH` alone; `std` also asks the system folder.
    #[cfg(windows)]
    let mut command =
        sb_log::win_program::std_command("tar", Some(cwd), env.get("PATH").map(String::as_str))
            .map_err(|e| failed(&e))?;
    #[cfg(not(windows))]
    let mut command = Command::new("tar");
    let output = command
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(support::node_child_env(pairs_of(env)))
        .stdin(Stdio::null())
        .output()
        .map_err(|e| failed(&e))?;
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

pub(super) fn read_json(path: &str) -> Result<Value, String> {
    sb_js::json::parse(&support::read_text(path)?).map_err(|e| e.message)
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
