//! Running a command of an update with a deadline, and saying why one failed.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_js::{JsString, number};
use sb_log::runtime_paths::Env;
use sb_proc::host::{Child, ChildEnv, ChildEvent, ExitStatus, Host, SpawnOptions, Stdio, spawn};
use sb_proc::utils::process_runner::{TreeKillPlan, plan_tree_kill};
use sb_rt::{Task, TimerHandle, set_timeout};

use super::js;
use super::{AutoUpdater, UpdateError};

/// Minutes for each `npm install` and `npm run build` of an update unless configured.
pub(crate) const DEFAULT_BUILD_TIMEOUT_MIN: f64 = 15.0;
/// How much of a failed command's output its error keeps: the end.
pub(crate) const OUTPUT_TAIL_CHARS: usize = 1500;

pub(crate) fn tail_of(text: &JsString, max: usize) -> JsString {
    let trimmed = js::trim(text);
    if trimmed.len() <= max {
        return trimmed;
    }
    let mut out = JsString::from("…");
    out.push(&trimmed.slice(-i64::try_from(max).unwrap_or(i64::MAX), None));
    out
}

/// The first line (which command) and the end of the rest.
pub(crate) fn describe_failure(message: &JsString, max: usize) -> JsString {
    let message = js::trim(message);
    if message.len() <= max {
        return message;
    }
    let first_line = js::first_line(&message).slice(0, Some(200));
    let keep = max.saturating_sub(first_line.len() + 3);
    let mut out = first_line;
    out.push_str(" … ");
    out.push(&message.slice(-i64::try_from(keep).unwrap_or(i64::MAX), None));
    out
}

/// How a command is run; `AutoUpdaterOptions.commandRunner` replaces it.
pub type CommandRunner =
    dyn Fn(&str, &[String], f64, Option<&str>) -> Task<Result<String, UpdateError>>;

impl AutoUpdater {
    pub(crate) fn run_command(
        &self,
        cmd: &str,
        args: &[&str],
        timeout_ms: f64,
        cwd: Option<&str>,
    ) -> Task<Result<String, UpdateError>> {
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        if let Some(runner) = &self.0.options.command_runner {
            return runner(cmd, &args, timeout_ms, cwd);
        }
        spawn_with_timeout(
            self.0.machine.host.clone(),
            &self.0.machine.env,
            cmd,
            &args,
            timeout_ms,
            cwd,
            SpawnWithTimeoutOptions::default(),
        )
    }

    /// The budget for each install and build step of an update.
    pub(crate) fn step_timeout_ms(&self) -> f64 {
        let minutes = self
            .0
            .config
            .build_timeout_min
            .filter(|m| *m > 0.0)
            .unwrap_or(DEFAULT_BUILD_TIMEOUT_MIN);
        minutes * 60_000.0
    }
}

#[derive(Clone, Debug, Default)]
pub struct SpawnWithTimeoutOptions {
    /// How long a timed-out command gets after `SIGTERM` before `SIGKILL`.
    pub kill_grace_ms: Option<f64>,
    pub platform: Option<String>,
}

/// One command being run.
struct Running {
    host: Rc<dyn Host>,
    env: Vec<(String, String)>,
    platform: String,
    command: String,
    timeout_ms: f64,
    kill_grace_ms: f64,
    child: RefCell<Option<Rc<dyn Child>>>,
    stdout: RefCell<String>,
    stderr: RefCell<String>,
    /// Both streams in arrival order, the last `2 * OUTPUT_TAIL_CHARS` units.
    recent: RefCell<Vec<u16>>,
    timed_out: Cell<bool>,
    settled: Cell<bool>,
    timer: RefCell<Option<TimerHandle>>,
    kill_timer: RefCell<Option<TimerHandle>>,
    abandon_timer: RefCell<Option<TimerHandle>>,
    task: Task<Result<String, UpdateError>>,
}

impl Running {
    fn settle(&self, finish: impl FnOnce() -> Result<String, UpdateError>) {
        if self.settled.replace(true) {
            return;
        }
        for timer in [&self.timer, &self.kill_timer, &self.abandon_timer] {
            if let Some(timer) = timer.take() {
                timer.clear();
            }
        }
        self.task.settle(finish());
    }

    fn timeout_error(&self) -> UpdateError {
        let last = tail_of(
            &JsString::from_units(self.recent.borrow().clone()),
            OUTPUT_TAIL_CHARS,
        );
        let seconds = number::number_to_string(number::round(self.timeout_ms / 1000.0));
        let mut message = JsString::from(
            format!("Command timed out after {seconds} s: {}", self.command).as_str(),
        );
        if !last.is_empty() {
            message.push_str("\nlast output: ");
            message.push(&last);
        }
        UpdateError::Failed(message)
    }

    fn exit_error(&self, cmd: &str, status: &ExitStatus) -> UpdateError {
        let code = status
            .code
            .map_or_else(|| "null".to_owned(), |c| c.to_string());
        let stderr = tail_of(&self.stderr.borrow().as_str().into(), OUTPUT_TAIL_CHARS);
        let stdout = tail_of(&self.stdout.borrow().as_str().into(), OUTPUT_TAIL_CHARS);
        let mut message = JsString::from(format!("{cmd} exited with code {code}: ").as_str());
        message.push(&stderr);
        if !stdout.is_empty() {
            message.push_str("\nstdout: ");
            message.push(&stdout);
        }
        UpdateError::Failed(message)
    }

    fn kill_child(&self, signal: &str) {
        // Taken out first: `kill` reports a refusal to the listener before it returns.
        let child = self.child.borrow().clone();
        if let Some(child) = child {
            child.kill(signal);
        }
    }

    fn kill_tree(self: &Rc<Self>, signal: &'static str) {
        let pid = self.child.borrow().as_ref().and_then(|c| c.pid());
        if self.platform == "win32"
            && let Some(pid) = pid
            && let TreeKillPlan::Taskkill { command, args } =
                plan_tree_kill(&self.platform, f64::from(pid), signal, &self.env)
        {
            let me = self.clone();
            let killer = spawn(
                &*self.host,
                &command,
                &args,
                SpawnOptions {
                    cwd: None,
                    env: child_env(&self.env),
                    detached: false,
                    windows_hide: true,
                    stdio: Stdio::Ignore,
                },
                Rc::new(move |event| {
                    if matches!(event, ChildEvent::Error(_)) {
                        me.kill_child(signal);
                    }
                }),
            );
            if killer.is_ok() {
                return;
            }
        }
        self.kill_child(signal);
    }

    fn data(&self, into: &RefCell<String>, data: &[u8]) {
        let chunk = String::from_utf8_lossy(data);
        into.borrow_mut().push_str(&chunk);
        let mut recent = self.recent.borrow_mut();
        recent.extend(chunk.encode_utf16());
        let keep = 2 * OUTPUT_TAIL_CHARS;
        if recent.len() > keep {
            let drop = recent.len() - keep;
            recent.drain(..drop);
        }
    }
}

fn child_env(env: &[(String, String)]) -> ChildEnv {
    ChildEnv::Object(
        env.iter()
            .map(|(k, v)| (k.clone(), Some(v.clone())))
            .collect(),
    )
}

/// `process.env`, in an order that does not change from run to run.
pub(crate) fn env_entries(env: &Env) -> Vec<(String, String)> {
    let mut entries: Vec<(String, String)> =
        env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    entries.sort();
    entries
}

/// Run an updater command (git, npm, node) with a deadline. A command that timed out settles
/// only once it has exited, so that the rollback never runs beside it.
pub fn spawn_with_timeout(
    host: Rc<dyn Host>,
    env: &Env,
    cmd: &str,
    args: &[String],
    timeout_ms: f64,
    cwd: Option<&str>,
    options: SpawnWithTimeoutOptions,
) -> Task<Result<String, UpdateError>> {
    let platform = options.platform.unwrap_or_else(|| host.platform());
    let kill_grace_ms = options.kill_grace_ms.unwrap_or(5000.0);
    // The `.cmd` shims of Windows run under a shell.
    let shell =
        platform == "win32" && (cmd == "npm" || cmd.ends_with(".cmd") || cmd.ends_with(".bat"));
    let env = env_entries(env);
    let (file, spawn_args) = if shell {
        shell_command(cmd, args, &env)
    } else {
        (cmd.to_owned(), args.to_vec())
    };
    let task = Task::pending();
    let running = Rc::new(Running {
        host: host.clone(),
        env: env.clone(),
        platform,
        command: format!("{cmd} {}", args.join(" ")),
        timeout_ms,
        kill_grace_ms,
        child: RefCell::default(),
        stdout: RefCell::default(),
        stderr: RefCell::default(),
        recent: RefCell::default(),
        timed_out: Cell::new(false),
        settled: Cell::new(false),
        timer: RefCell::default(),
        kill_timer: RefCell::default(),
        abandon_timer: RefCell::default(),
        task: task.clone(),
    });
    let heard = running.clone();
    let name = cmd.to_owned();
    let spawned = spawn(
        &*host,
        &file,
        &spawn_args,
        SpawnOptions {
            cwd: cwd.map(str::to_owned),
            env: child_env(&env),
            detached: false,
            windows_hide: true,
            stdio: Stdio::Output,
        },
        Rc::new(move |event| match event {
            ChildEvent::Stdout(data) => heard.data(&heard.stdout, &data),
            ChildEvent::Stderr(data) => heard.data(&heard.stderr, &data),
            // `exit`, not `close`: a grandchild that holds the pipes can keep them open.
            ChildEvent::Exit(_) => {
                if heard.timed_out.get() {
                    heard.settle(|| Err(heard.timeout_error()));
                }
            }
            ChildEvent::Close(status) => heard.settle(|| {
                if heard.timed_out.get() {
                    Err(heard.timeout_error())
                } else if status.code == Some(0) {
                    Ok(heard.stdout.borrow().clone())
                } else {
                    Err(heard.exit_error(&name, &status))
                }
            }),
            ChildEvent::Error(error) => {
                heard.settle(|| Err(UpdateError::new(error.to_string().as_str())))
            }
            ChildEvent::StdoutEnd | ChildEvent::StderrEnd => {}
        }),
    );
    match spawned {
        Ok(child) => *running.child.borrow_mut() = Some(child),
        Err(error) => {
            task.settle(Err(UpdateError::new(error.to_string().as_str())));
            return task;
        }
    }
    let deadline = running.clone();
    let timer = set_timeout(timeout_ms, move || {
        deadline.timed_out.set(true);
        deadline.kill_tree("SIGTERM");
        let kill = deadline.clone();
        let kill_timer = set_timeout(deadline.kill_grace_ms, move || {
            kill.kill_tree("SIGKILL");
            // A process that survives `SIGKILL` must not hang the updater for ever.
            let abandon = kill.clone();
            let abandon_timer = set_timeout(kill.kill_grace_ms, move || {
                abandon.settle(|| Err(abandon.timeout_error()));
            });
            *kill.abandon_timer.borrow_mut() = Some(abandon_timer);
        });
        *deadline.kill_timer.borrow_mut() = Some(kill_timer);
    });
    *running.timer.borrow_mut() = Some(timer);
    task
}

/// What `spawn` with `shell: true` starts on Windows.
fn shell_command(cmd: &str, args: &[String], env: &[(String, String)]) -> (String, Vec<String>) {
    let shell = env
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("comspec"))
        .map_or("cmd.exe", |(_, v)| v.as_str())
        .to_owned();
    let mut line = vec![cmd.to_owned()];
    line.extend(args.iter().cloned());
    let command = format!("\"{}\"", line.join(" "));
    (
        shell,
        vec!["/d".to_owned(), "/s".to_owned(), "/c".to_owned(), command],
    )
}
