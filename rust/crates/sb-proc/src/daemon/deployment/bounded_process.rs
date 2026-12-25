//! `src/daemon/deployment/bounded-process.ts`: completion follows the process's own exit (and a
//! short drain), a timeout ends the whole tree, and a hard deadline answers when nothing
//! reports back.

use std::cell::RefCell;
use std::rc::Rc;

use sb_js::JsString;
use sb_rt::{Task, Thrown, TimerHandle};

use crate::host::{
    Child, ChildEnv, ChildEvent, ExitStatus, Host, ProcError, SpawnOptions, Stdio, SystemHost,
    win32_dirname, win32_join,
};

/// How long output is still collected after the process exits.
pub const EXIT_DRAIN_GRACE_MS: f64 = 500.0;
/// Between the polite and the forced kill of a timed-out tree.
pub const KILL_GRACE_MS: f64 = 5000.0;

/// Receives the child right after the spawn (for cancellation, say).
pub type OnSpawn = Box<dyn FnOnce(&Rc<dyn Child>) -> Result<(), Thrown>>;

pub struct BoundedProcessOptions {
    pub command: String,
    pub args: Option<Vec<String>>,
    pub cwd: String,
    pub env: Option<Vec<(String, Option<String>)>>,
    /// Wall-clock budget; the whole process tree is terminated when it runs out.
    pub timeout_ms: f64,
    /// Cap per captured stream, in UTF-16 units.
    pub max_output_chars: f64,
    /// Terminate whatever the process left running once it exits.
    pub kill_tree_on_exit: bool,
    pub on_spawn: Option<OnSpawn>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BoundedProcessResult {
    pub exit_code: Option<i32>,
    pub signal: Option<String>,
    pub stdout: JsString,
    pub stderr: JsString,
    pub timed_out: bool,
    pub error: Option<ProcError>,
}

/// Only an `on_spawn` that throws rejects.
pub type Outcome = Result<BoundedProcessResult, ProcError>;

/// Signals a child together with its descendants: the process group on POSIX, `taskkill` on
/// Windows.
pub fn kill_process_tree(host: &dyn Host, child: &Rc<dyn Child>, signal: &str) {
    let Some(pid) = child.pid() else { return };
    if host.platform() == "win32" {
        let direct = child.clone();
        let name = signal.to_owned();
        let killer = crate::host::spawn(
            host,
            "taskkill",
            &[
                "/pid".to_owned(),
                pid.to_string(),
                "/T".to_owned(),
                "/F".to_owned(),
            ],
            SpawnOptions {
                cwd: None,
                env: ChildEnv::Inherit,
                detached: false,
                windows_hide: true,
                stdio: Stdio::Ignore,
            },
            Rc::new(move |event| {
                if let ChildEvent::Error(_) = event {
                    direct.kill(&name);
                }
            }),
        );
        if killer.is_err() {
            child.kill(signal);
        }
        return;
    }
    if !host.kill(-f64::from(pid), signal) {
        child.kill(signal);
    }
}

/// `npm` and `npx` are `.cmd` shims on Windows, which cannot be started without a shell: a bare
/// one runs the CLI script beside `exec_path` with that Node instead. Everything else is
/// spawned as given.
pub fn resolve_node_cli_command(
    command: &str,
    args: &[String],
    platform: &str,
    exec_path: &str,
    exists: impl Fn(&str) -> bool,
) -> (String, Vec<String>) {
    let as_given = || (command.to_owned(), args.to_vec());
    if platform != "win32" {
        return as_given();
    }
    let lower = command.to_lowercase();
    let cli = match lower.strip_suffix(".cmd").unwrap_or(&lower) {
        "npm" => "npm-cli.js",
        "npx" => "npx-cli.js",
        _ => return as_given(),
    };
    let script = win32_join(&[&win32_dirname(exec_path), "node_modules", "npm", "bin", cli]);
    if !exists(&script) {
        return as_given();
    }
    let mut with_script = vec![script];
    with_script.extend_from_slice(args);
    (exec_path.to_owned(), with_script)
}

struct Run {
    host: Rc<dyn Host>,
    child: Option<Rc<dyn Child>>,
    max: f64,
    stdout: JsString,
    stderr: JsString,
    timed_out: bool,
    exited: Option<ExitStatus>,
    settled: bool,
    /// Nothing listens to the child: its `error` is an uncaught exception.
    unheard: bool,
    kill_tree_on_exit: bool,
    timers: Vec<TimerHandle>,
    task: Task<Outcome>,
}

type Shared = Rc<RefCell<Run>>;

fn finish(run: &Shared, error: Option<ProcError>) {
    let (task, result) = {
        let mut run = run.borrow_mut();
        if run.settled {
            return;
        }
        run.settled = true;
        for timer in &run.timers {
            timer.clear();
        }
        // A descendant may still hold the pipes: they go on being drained.
        let exited = run.exited.as_ref();
        let result = BoundedProcessResult {
            exit_code: exited.and_then(|e| e.code),
            signal: exited
                .and_then(|e| e.signal.clone())
                .or_else(|| (run.timed_out && exited.is_none()).then(|| "SIGKILL".to_owned())),
            stdout: run.stdout.clone(),
            stderr: run.stderr.clone(),
            timed_out: run.timed_out,
            error,
        };
        (run.task.clone(), result)
    };
    task.settle(Ok(result));
}

/// `chunk.toString().slice(0, max - length)` onto a stream that is below the cap.
fn collect(kept: &mut JsString, max: f64, chunk: &[u8]) {
    let length = kept.len() as f64;
    if length < max {
        let mut units = JsString::new();
        units.push_str(&String::from_utf8_lossy(chunk));
        kept.push(&units.slice(0, Some((max - length) as i64)));
    }
}

fn kill(run: &Shared, signal: &str) {
    let (host, child) = {
        let run = run.borrow();
        (run.host.clone(), run.child.clone())
    };
    if let Some(child) = child {
        kill_process_tree(&*host, &child, signal);
    }
}

fn after(run: &Shared, ms: f64, then: impl FnOnce(&Shared) + 'static) {
    let held = run.clone();
    let timer = sb_rt::set_timeout(ms, move || then(&held));
    run.borrow_mut().timers.push(timer);
}

fn on_event(run: &Shared, event: ChildEvent) {
    if run.borrow().unheard {
        if let ChildEvent::Error(error) = event {
            sb_rt::uncaught(Thrown(error.to_string()));
        }
        return;
    }
    match event {
        ChildEvent::Stdout(chunk) => {
            let run = &mut *run.borrow_mut();
            collect(&mut run.stdout, run.max, &chunk);
        }
        ChildEvent::Stderr(chunk) => {
            let run = &mut *run.borrow_mut();
            collect(&mut run.stderr, run.max, &chunk);
        }
        ChildEvent::StdoutEnd | ChildEvent::StderrEnd => {}
        ChildEvent::Error(error) => finish(run, Some(error)),
        ChildEvent::Exit(status) => {
            let kill_tree = {
                let mut run = run.borrow_mut();
                run.exited.get_or_insert(status);
                if run.settled {
                    return;
                }
                run.kill_tree_on_exit && !run.timed_out
            };
            if kill_tree {
                kill(run, "SIGTERM");
            }
            // `close` normally follows at once; when a descendant keeps the pipes open it never
            // does, and this is the answer.
            after(run, EXIT_DRAIN_GRACE_MS, |run| finish(run, None));
        }
        ChildEvent::Close(status) => {
            run.borrow_mut().exited.get_or_insert(status);
            finish(run, None);
        }
    }
}

pub fn run_bounded_process(options: BoundedProcessOptions) -> Task<Outcome> {
    run_bounded_process_with(Rc::new(SystemHost::default()), options)
}

pub fn run_bounded_process_with(
    host: Rc<dyn Host>,
    options: BoundedProcessOptions,
) -> Task<Outcome> {
    let task = Task::pending();
    let run = Rc::new(RefCell::new(Run {
        host: host.clone(),
        child: None,
        max: options.max_output_chars,
        stdout: JsString::new(),
        stderr: JsString::new(),
        timed_out: false,
        exited: None,
        settled: false,
        unheard: false,
        kill_tree_on_exit: options.kill_tree_on_exit,
        timers: Vec::new(),
        task: task.clone(),
    }));

    let platform = host.platform();
    let (command, args) = resolve_node_cli_command(
        &options.command,
        options.args.as_deref().unwrap_or_default(),
        &platform,
        &host.exec_path(),
        |file| host.exists(file),
    );
    let heard = run.clone();
    let spawned = crate::host::spawn(
        &*host,
        &command,
        &args,
        SpawnOptions {
            cwd: Some(options.cwd),
            env: options.env.map_or(ChildEnv::Inherit, ChildEnv::Object),
            // Own process group on POSIX so the tree can be signalled as one.
            detached: platform != "win32",
            windows_hide: true,
            stdio: Stdio::Output,
        },
        Rc::new(move |event| on_event(&heard, event)),
    );
    let child = match spawned {
        Ok(child) => child,
        Err(error) => {
            task.settle(Ok(BoundedProcessResult {
                exit_code: None,
                signal: None,
                stdout: JsString::new(),
                stderr: JsString::new(),
                timed_out: false,
                error: Some(error),
            }));
            return task;
        }
    };
    run.borrow_mut().child = Some(child.clone());

    if let Some(on_spawn) = options.on_spawn
        && let Err(thrown) = on_spawn(&child)
    {
        // The throw ends the executor: nothing listens and no timer is armed.
        run.borrow_mut().unheard = true;
        child.leave_output();
        task.settle(Err(ProcError::Thrown(thrown.0)));
        return task;
    }

    after(&run, options.timeout_ms, |run| {
        run.borrow_mut().timed_out = true;
        kill(run, "SIGTERM");
        after(run, KILL_GRACE_MS, |run| kill(run, "SIGKILL"));
        // The hard deadline: resolve even if no exit is ever reported.
        after(run, KILL_GRACE_MS + 1000.0, |run| finish(run, None));
    });
    task
}
