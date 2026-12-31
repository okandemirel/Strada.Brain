//! `src/utils/process-runner.ts`: a command with captured output, a timeout and a cancel that
//! reach everything it started.

use std::cell::RefCell;
use std::rc::Rc;

use sb_js::number::number_to_string;
use sb_rt::{AbortSignal, Task, Thrown, TimerHandle};

use crate::host::{
    Child, ChildEnv, ChildEvent, ErrorCode, ExecFileOptions, Host, ProcError, SpawnOptions, Stdio,
    SystemHost, Utf8Decoder, exec_file, win32_join,
};

const DEFAULT_MAX_OUTPUT: f64 = 16_384.0;

pub struct RunOptions {
    pub command: String,
    pub args: Vec<String>,
    pub cwd: String,
    pub timeout_ms: f64,
    pub env: Option<Vec<(String, Option<String>)>>,
    pub max_output: Option<f64>,
    /// The run's cancel signal: an abort kills the command and everything it started.
    pub signal: Option<AbortSignal>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RunResult {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i64,
    pub timed_out: bool,
    pub duration_ms: f64,
    /// UTF-16 units of stdout and stderr discarded by the capture cap.
    pub stdout_dropped: usize,
    pub stderr_dropped: usize,
    /// True when the run's signal stopped the command (exit code 130).
    pub cancelled: bool,
}

/// A spawn that throws rejects.
pub type Outcome = Result<RunResult, ProcError>;

const CANCELLED_NOTE: &str =
    "[cancelled: the run was stopped; the command and everything it started were killed]";

/// How a timeout reaches the command and everything it started: the process group on POSIX,
/// `taskkill /T /F` on Windows.
#[derive(Clone, Debug, PartialEq)]
pub enum TreeKillPlan {
    Group { pid: f64, signal: String },
    Taskkill { command: String, args: Vec<String> },
}

pub fn plan_tree_kill(
    platform: &str,
    pid: f64,
    signal: &str,
    env: &[(String, String)],
) -> TreeKillPlan {
    if platform == "win32" {
        let get = |name: &str| {
            env.iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value)
        };
        let system_root = get("SystemRoot")
            .or_else(|| get("SYSTEMROOT"))
            .or_else(|| get("windir"));
        let command = match system_root {
            Some(root) if !root.is_empty() => win32_join(&[root, "System32", "taskkill.exe"]),
            _ => "taskkill.exe".to_owned(),
        };
        return TreeKillPlan::Taskkill {
            command,
            args: vec![
                "/pid".to_owned(),
                number_to_string(pid),
                "/T".to_owned(),
                "/F".to_owned(),
            ],
        };
    }
    TreeKillPlan::Group {
        pid: -pid,
        signal: signal.to_owned(),
    }
}

/// Bounded capture of one stream that keeps both ends: the first half of the budget fills with
/// the opening output and stays, the rest is a rolling tail. Lengths are UTF-16 units; the
/// budget is a JavaScript number, with what that does to `slice`.
struct StreamCapture {
    max_output: f64,
    head_cap: f64,
    tail_cap: f64,
    head: Vec<u16>,
    tail: Vec<u16>,
    dropped: usize,
}

impl StreamCapture {
    fn new(max_output: f64) -> Self {
        let head_cap = (max_output / 2.0).ceil();
        StreamCapture {
            max_output,
            head_cap,
            tail_cap: max_output - head_cap,
            head: Vec::new(),
            tail: Vec::new(),
            dropped: 0,
        }
    }

    /// The last `tail_cap` units, not starting inside a surrogate pair.
    fn last_units(&self, text: &[u16]) -> Vec<u16> {
        let kept = if self.tail_cap > 0.0 {
            // `slice(-tailCap)`: the index is cut towards zero, and -0 is the whole text.
            let take = self.tail_cap.trunc();
            let start = if take == 0.0 {
                0
            } else {
                text.len().saturating_sub(take as usize)
            };
            text.get(start..).unwrap_or_default()
        } else {
            &[]
        };
        match kept.first() {
            Some(0xDC00..=0xDFFF) => kept.get(1..).unwrap_or_default().to_vec(),
            _ => kept.to_vec(),
        }
    }

    fn push(&mut self, chunk: &str) {
        let chunk: Vec<u16> = chunk.encode_utf16().collect();
        let mut chunk = &chunk[..];
        if (self.head.len() as f64) < self.head_cap {
            let mut room = self.head_cap - self.head.len() as f64;
            if room < chunk.len() as f64
                && room >= 1.0
                && matches!(chunk.get(room as usize - 1), Some(0xD800..=0xDBFF))
            {
                room -= 1.0;
            }
            let cut = (room as usize).min(chunk.len());
            let (first, rest) = chunk.split_at(cut);
            self.head.extend_from_slice(first);
            chunk = rest;
        }
        if chunk.is_empty() {
            return;
        }
        self.tail.extend_from_slice(chunk);
        // Trimmed in batches, not per chunk.
        if self.tail.len() as f64 > self.tail_cap * 2.0 {
            let kept = self.last_units(&self.tail);
            self.dropped += self.tail.len() - kept.len();
            self.tail = kept;
        }
    }

    fn finish(&self, stream: &str) -> (String, usize) {
        let mut kept = self.tail.clone();
        let mut total = self.dropped;
        if kept.len() as f64 > self.tail_cap {
            let last = self.last_units(&kept);
            total += kept.len() - last.len();
            kept = last;
        }
        // Both ends are cut between characters, so neither holds half of one.
        let head = String::from_utf16_lossy(&self.head);
        let tail = String::from_utf16_lossy(&kept);
        if total == 0 {
            return (head + &tail, 0);
        }
        let marker = format!(
            "\n[… {total} characters of {stream} omitted from the MIDDLE by the {}-character capture limit; \
             the first {} and the last {} are kept …]\n",
            number_to_string(self.max_output),
            self.head.len(),
            kept.len()
        );
        (head + &marker + &tail, total)
    }
}

struct Stream {
    capture: StreamCapture,
    decoder: Utf8Decoder,
}

impl Stream {
    fn data(&mut self, chunk: Option<&[u8]>) {
        let text = match chunk {
            Some(chunk) => self.decoder.write(chunk),
            None => self.decoder.end(),
        };
        if !text.is_empty() {
            self.capture.push(&text);
        }
    }
}

struct Run {
    host: Rc<dyn Host>,
    platform: String,
    cwd: String,
    start: f64,
    signal: Option<AbortSignal>,
    stdout: Stream,
    stderr: Stream,
    child: Option<Rc<dyn Child>>,
    timer: Option<TimerHandle>,
    kill_timer: Option<TimerHandle>,
    abandon_timer: Option<TimerHandle>,
    abort_listener: Option<u64>,
    timed_out: bool,
    cancelled: bool,
    settled: bool,
    /// Nothing listens to the child: its `error` is an uncaught exception.
    unheard: bool,
    task: Task<Outcome>,
}

type Shared = Rc<RefCell<Run>>;

/// `process.env`, which finds a name in any case on Windows, for [`plan_tree_kill`].
fn own_env(host: &dyn Host) -> Vec<(String, String)> {
    let mut env = host.env();
    if cfg!(windows) {
        for asked in ["SystemRoot", "windir"] {
            for (name, _) in &mut env {
                if name.eq_ignore_ascii_case(asked) {
                    asked.clone_into(name);
                }
            }
        }
    }
    env
}

/// Signals the command and everything it spawned, not just the shell.
fn kill_tree(run: &Shared, signal: &'static str) {
    let (host, child, platform) = {
        let run = run.borrow();
        (run.host.clone(), run.child.clone(), run.platform.clone())
    };
    let Some(child) = child else { return };
    let Some(pid) = child.pid() else {
        child.kill(signal);
        return;
    };
    match plan_tree_kill(&platform, f64::from(pid), signal, &own_env(&*host)) {
        TreeKillPlan::Group { pid, signal } => {
            // Failing means it is gone already.
            host.kill(pid, &signal);
        }
        TreeKillPlan::Taskkill { command, args } => {
            let direct = child.clone();
            // A throw here is swallowed too.
            let _ = exec_file(
                &*host,
                &command,
                &args,
                ExecFileOptions {
                    timeout: 10_000.0,
                    windows_hide: true,
                    ..ExecFileOptions::default()
                },
                move |error, _, _| {
                    // taskkill failing to start is not "already gone": at least the shell dies.
                    if error.is_some_and(|e| matches!(e.code, ErrorCode::Name(_))) {
                        direct.kill(signal);
                    }
                },
            );
        }
    }
}

fn capped(run: &Run) -> ((String, usize), (String, usize)) {
    (
        run.stdout.capture.finish("stdout"),
        run.stderr.capture.finish("stderr"),
    )
}

fn finish(run: &Shared, mut result: RunResult) {
    let task = {
        let mut run = run.borrow_mut();
        if run.settled {
            return;
        }
        run.settled = true;
        for timer in [&run.timer, &run.kill_timer, &run.abandon_timer]
            .into_iter()
            .flatten()
        {
            timer.clear();
        }
        if let (Some(signal), Some(listener)) = (&run.signal, run.abort_listener) {
            signal.remove_listener(listener);
        }
        if run.cancelled {
            result.exit_code = 130;
            result.cancelled = true;
            let noted = format!("{}\n{CANCELLED_NOTE}", result.stderr);
            sb_js::trim(&noted).clone_into(&mut result.stderr);
        }
        run.task.clone()
    };
    task.settle(Ok(result));
}

/// A timeout and a cancel end the command the same way.
fn stop(run: &Shared) {
    if run.borrow().kill_timer.is_some() {
        return;
    }
    kill_tree(run, "SIGTERM");
    let again = run.clone();
    let kill_timer = sb_rt::set_timeout(5000.0, move || kill_tree(&again, "SIGKILL"));
    run.borrow_mut().kill_timer = Some(kill_timer);
    // `close` waits for the pipes, and a process that was not killed holds them open: answer
    // regardless.
    let abandoned = run.clone();
    let abandon_timer = sb_rt::set_timeout(8000.0, move || {
        let result = {
            let run = abandoned.borrow();
            let ((stdout, stdout_dropped), (stderr, stderr_dropped)) = capped(&run);
            RunResult {
                stdout,
                stderr,
                stdout_dropped,
                stderr_dropped,
                exit_code: 124,
                timed_out: run.timed_out,
                duration_ms: run.host.now() - run.start,
                cancelled: false,
            }
        };
        finish(&abandoned, result);
    });
    run.borrow_mut().abandon_timer = Some(abandon_timer);
}

fn on_event(run: &Shared, event: ChildEvent) {
    if run.borrow().unheard {
        if let ChildEvent::Error(error) = event {
            sb_rt::uncaught(Thrown(error.to_string()));
        }
        return;
    }
    match event {
        ChildEvent::Stdout(chunk) => run.borrow_mut().stdout.data(Some(&chunk)),
        ChildEvent::Stderr(chunk) => run.borrow_mut().stderr.data(Some(&chunk)),
        ChildEvent::StdoutEnd => run.borrow_mut().stdout.data(None),
        ChildEvent::StderrEnd => run.borrow_mut().stderr.data(None),
        ChildEvent::Exit(_) => {}
        ChildEvent::Close(status) => {
            let result = {
                let run = run.borrow();
                let ((stdout, stdout_dropped), (stderr, stderr_dropped)) = capped(&run);
                RunResult {
                    stdout,
                    stderr,
                    stdout_dropped,
                    stderr_dropped,
                    // 124 for every timeout, whatever the command exited with.
                    exit_code: if run.timed_out {
                        124
                    } else {
                        status.code.unwrap_or(1)
                    },
                    timed_out: run.timed_out,
                    duration_ms: run.host.now() - run.start,
                    cancelled: false,
                }
            };
            finish(run, result);
        }
        ChildEvent::Error(error) => {
            let result = {
                let run = run.borrow();
                // A missing working directory reads as a missing binary: name the culprit.
                let mut message = error.to_string();
                if error.code() == Some("ENOENT") && !run.host.exists(&run.cwd) {
                    message = format!(
                        "working directory does not exist: {} (the workspace may have been released) — original: {message}",
                        run.cwd
                    );
                }
                RunResult {
                    stdout: String::new(),
                    stderr: message,
                    stdout_dropped: 0,
                    stderr_dropped: 0,
                    exit_code: 127,
                    timed_out: false,
                    duration_ms: run.host.now() - run.start,
                    cancelled: false,
                }
            };
            finish(run, result);
        }
    }
}

/// Spawns a child process, captures stdout and stderr, enforces timeout and cancel.
pub fn run_process(options: RunOptions) -> Task<Outcome> {
    run_process_with(Rc::new(SystemHost::default()), options)
}

pub fn run_process_with(host: Rc<dyn Host>, options: RunOptions) -> Task<Outcome> {
    let max_output = options.max_output.unwrap_or(DEFAULT_MAX_OUTPUT);
    let task = Task::pending();

    if options.signal.as_ref().is_some_and(AbortSignal::aborted) {
        task.settle(Ok(RunResult {
            stdout: String::new(),
            stderr: "[cancelled: the run was stopped before the command started]".to_owned(),
            stdout_dropped: 0,
            stderr_dropped: 0,
            exit_code: 130,
            timed_out: false,
            cancelled: true,
            duration_ms: 0.0,
        }));
        return task;
    }

    let start = host.now();
    let stream = || Stream {
        capture: StreamCapture::new(max_output),
        decoder: Utf8Decoder::default(),
    };
    let platform = host.platform();
    let run = Rc::new(RefCell::new(Run {
        host: host.clone(),
        platform: platform.clone(),
        cwd: options.cwd.clone(),
        start,
        signal: options.signal.clone(),
        stdout: stream(),
        stderr: stream(),
        child: None,
        timer: None,
        kill_timer: None,
        abandon_timer: None,
        abort_listener: None,
        timed_out: false,
        cancelled: false,
        settled: false,
        unheard: false,
        task: task.clone(),
    }));
    let heard = run.clone();
    let spawned = crate::host::spawn(
        &*host,
        &options.command,
        &options.args,
        SpawnOptions {
            cwd: Some(options.cwd),
            stdio: Stdio::Output,
            env: options.env.map_or(ChildEnv::ProcessEnv, ChildEnv::Object),
            // POSIX: its own process group, so a timeout reaches what the command started.
            detached: platform != "win32",
            windows_hide: true,
        },
        Rc::new(move |event| on_event(&heard, event)),
    );
    match spawned {
        // `child.stdout.setEncoding` throws before anything listens.
        Ok(child) if !child.has_output() => {
            run.borrow_mut().unheard = true;
            task.settle(Err(ProcError::Type(
                "Cannot read properties of undefined (reading 'setEncoding')".to_owned(),
            )));
            return task;
        }
        Ok(child) => run.borrow_mut().child = Some(child),
        Err(error) => {
            task.settle(Err(error));
            return task;
        }
    }

    let timed = run.clone();
    let timer = sb_rt::set_timeout(options.timeout_ms, move || {
        timed.borrow_mut().timed_out = true;
        stop(&timed);
    });
    run.borrow_mut().timer = Some(timer);
    if let Some(signal) = &options.signal {
        let aborted = run.clone();
        let listener = signal.add_listener(move |_| {
            let timer = {
                let mut run = aborted.borrow_mut();
                run.cancelled = true;
                run.timer.clone()
            };
            if let Some(timer) = timer {
                timer.clear();
            }
            stop(&aborted);
            Ok(())
        });
        run.borrow_mut().abort_listener = Some(listener);
    }
    task
}
