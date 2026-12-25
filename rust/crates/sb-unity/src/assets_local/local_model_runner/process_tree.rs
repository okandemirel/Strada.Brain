//! Running a model subprocess so that a timeout reaches everything it started.

use std::cell::RefCell;
use std::rc::Rc;

use sb_proc::host::{
    Child, ChildEnv, ChildEvent, ErrorCode, ExecFileOptions, Host, SpawnOptions, Stdio, SystemHost,
    Utf8Decoder, exec_file,
};
use sb_proc::utils::process_runner::{TreeKillPlan, plan_tree_kill};
use sb_rt::{Task, TimerHandle};

use super::env::model_subprocess_env;
use super::{SpawnImpl, SpawnOpts, SpawnOutput};
use crate::assets_local::machine;

/// Captured output of both streams in UTF-16 units; past it the run is stopped.
const MODEL_OUTPUT_CAP: usize = 32 * 1024 * 1024;
/// Between the polite and the forced kill of a timed-out tree.
const MODEL_KILL_GRACE_MS: f64 = 5_000.0;
/// After the forced kill, the answer does not wait on pipes a survivor still holds.
const MODEL_ABANDON_MS: f64 = 3_000.0;

#[derive(Default)]
struct Stream {
    decoder: Utf8Decoder,
    text: String,
    units: usize,
}

struct Run {
    host: Rc<dyn Host>,
    child: Option<Rc<dyn Child>>,
    stdout: Stream,
    stderr: Stream,
    killed_by: Option<String>,
    settled: bool,
    timers: Vec<TimerHandle>,
    task: Task<Result<SpawnOutput, super::RunnerError>>,
}

type Shared = Rc<RefCell<Run>>;

/// Signals the child and what it started: the child leads its own process group on POSIX,
/// `taskkill /T /F` on Windows.
fn kill_model_tree(run: &Shared, signal: &'static str) {
    let (host, child) = {
        let run = run.borrow();
        (Rc::clone(&run.host), run.child.clone())
    };
    let Some(child) = child else { return };
    let Some(pid) = child.pid() else {
        child.kill(signal);
        return;
    };
    match plan_tree_kill(&host.platform(), f64::from(pid), signal, &host.env()) {
        TreeKillPlan::Group { pid, signal: named } => {
            if !host.kill(pid, &named) {
                child.kill(signal);
            }
        }
        TreeKillPlan::Taskkill { command, args } => {
            let direct = Rc::clone(&child);
            let options = ExecFileOptions {
                timeout: 10_000.0,
                windows_hide: true,
                ..ExecFileOptions::default()
            };
            let started = exec_file(&*host, &command, &args, options, move |error, _, _| {
                // taskkill that could not start is not "already gone": at least the child goes.
                if error.is_some_and(|e| matches!(e.code, ErrorCode::Name(_))) {
                    direct.kill(signal);
                }
            });
            if started.is_err() {
                child.kill(signal);
            }
        }
    }
}

fn finish(run: &Shared, result: SpawnOutput) {
    let task = {
        let mut run = run.borrow_mut();
        if run.settled {
            return;
        }
        run.settled = true;
        for timer in &run.timers {
            timer.clear();
        }
        run.task.clone()
    };
    task.settle(Ok(result));
}

/// A timeout, a missing interpreter or an overflowed buffer is a failed inference, not an
/// exception.
fn failed(run: &Shared, why: &str) {
    let result = {
        let run = run.borrow();
        SpawnOutput {
            code: -1,
            stdout: run.stdout.text.clone(),
            stderr: sb_js::trim(&format!("{}\n{why}", run.stderr.text)).to_owned(),
        }
    };
    finish(run, result);
}

fn stop_tree(run: &Shared, why: String) {
    {
        let mut run = run.borrow_mut();
        if run.killed_by.is_some() {
            return;
        }
        run.killed_by = Some(why.clone());
    }
    kill_model_tree(run, "SIGTERM");
    let again = Rc::clone(run);
    let timer = sb_rt::set_timeout(MODEL_KILL_GRACE_MS, move || {
        kill_model_tree(&again, "SIGKILL");
        let abandoned = Rc::clone(&again);
        let timer = sb_rt::set_timeout(MODEL_ABANDON_MS, move || failed(&abandoned, &why));
        again.borrow_mut().timers.push(timer);
    });
    run.borrow_mut().timers.push(timer);
}

/// A `data` event of one of the streams; `None` is the end of its pipe.
fn data(run: &Shared, out: bool, chunk: Option<&[u8]>) {
    let over = {
        let mut run = run.borrow_mut();
        let stream = if out {
            &mut run.stdout
        } else {
            &mut run.stderr
        };
        let text = match chunk {
            Some(bytes) => stream.decoder.write(bytes),
            None => stream.decoder.end(),
        };
        if text.is_empty() {
            return;
        }
        stream.units += sb_js::len16(&text);
        stream.text.push_str(&text);
        run.stdout.units + run.stderr.units > MODEL_OUTPUT_CAP
    };
    if over {
        stop_tree(run, "stdout maxBuffer length exceeded".to_owned());
    }
}

fn on_event(run: &Shared, event: ChildEvent) {
    match event {
        ChildEvent::Stdout(chunk) => data(run, true, Some(&chunk)),
        ChildEvent::Stderr(chunk) => data(run, false, Some(&chunk)),
        ChildEvent::StdoutEnd => data(run, true, None),
        ChildEvent::StderrEnd => data(run, false, None),
        ChildEvent::Exit(_) => {}
        ChildEvent::Error(error) => failed(run, &error.to_string()),
        ChildEvent::Close(status) => {
            let killed = run.borrow().killed_by.clone();
            if let Some(why) = killed {
                failed(run, &why);
            } else if let Some(code) = status.code {
                let result = {
                    let run = run.borrow();
                    SpawnOutput {
                        code,
                        stdout: run.stdout.text.clone(),
                        stderr: run.stderr.text.clone(),
                    }
                };
                finish(run, result);
            } else {
                let signal = status.signal.unwrap_or_else(|| "a signal".to_owned());
                failed(run, &format!("killed by {signal}"));
            }
        }
    }
}

fn run_on(
    host: Rc<dyn Host>,
    command: &str,
    args: &[String],
    options: SpawnOpts,
) -> Task<Result<SpawnOutput, super::RunnerError>> {
    // No env given is never "inherit everything".
    let env = options
        .env
        .unwrap_or_else(|| model_subprocess_env(&machine::env(), &[], machine::platform()));
    let task = Task::pending();
    let run: Shared = Rc::new(RefCell::new(Run {
        host: Rc::clone(&host),
        child: None,
        stdout: Stream::default(),
        stderr: Stream::default(),
        killed_by: None,
        settled: false,
        timers: Vec::new(),
        task: task.clone(),
    }));
    let heard = Rc::clone(&run);
    let spawned = sb_proc::host::spawn(
        &*host,
        command,
        args,
        SpawnOptions {
            cwd: None,
            env: ChildEnv::Object(env.into_iter().map(|(k, v)| (k, Some(v))).collect()),
            // Its own process group on POSIX, so a timeout reaches the whole tree.
            detached: host.platform() != "win32",
            windows_hide: true,
            stdio: Stdio::Output,
        },
        Rc::new(move |event| on_event(&heard, event)),
    );
    match spawned {
        Ok(child) => run.borrow_mut().child = Some(child),
        Err(error) => {
            failed(&run, &error.to_string());
            return task;
        }
    }
    let late = Rc::clone(&run);
    let timeout = options.timeout_ms;
    let timer = sb_rt::set_timeout(timeout, move || {
        let why = format!(
            "killed by SIGTERM after {} ms",
            sb_js::number::number_to_string(timeout)
        );
        stop_tree(&late, why);
    });
    run.borrow_mut().timers.push(timer);
    task
}

/// [`default_spawn`] on a given machine.
#[must_use]
pub fn spawn_on(host: Rc<dyn Host>) -> SpawnImpl {
    Rc::new(move |command, args, options| run_on(Rc::clone(&host), &command, &args, options))
}

/// `defaultSpawn`.
#[must_use]
pub fn default_spawn() -> SpawnImpl {
    spawn_on(Rc::new(SystemHost::default()))
}
