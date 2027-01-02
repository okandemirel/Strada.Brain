//! `src/daemon/deployment/readiness-checker.ts`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::LocalFuture;
use sb_js::JsString;
use sb_js::{is_js_space, trim, trim_units};
use sb_log::runtime_paths::Env;
use sb_proc::daemon::deployment::bounded_process::{
    BoundedProcessOptions, run_bounded_process_with,
};
use sb_proc::host::{ChildEnv, ChildEvent, Host, SpawnOptions, Stdio, spawn};
use sb_rt::{Task, Thrown, TimerHandle, date_now, set_timeout, start, uncaught};

use super::deployment_types::{DeployError, DeploymentConfig, ReadinessResult};
use super::logger::{DeployLogger, meta};
use super::validate_script_path::{resolve, validate_script_path};

/// `process.env` as it stands when asked.
pub type ProcessEnvSource = Rc<dyn Fn() -> Env>;

/// `process.env` as an `env` option, the names sorted: the map has no order of its own.
fn env_object(env: &Env) -> Vec<(String, Option<String>)> {
    let mut entries: Vec<(String, Option<String>)> = env
        .iter()
        .map(|(key, value)| (key.clone(), Some(value.clone())))
        .collect();
    entries.sort();
    entries
}

struct Inner {
    config: DeploymentConfig,
    project_root: String,
    logger: Rc<dyn DeployLogger>,
    host: Rc<dyn Host>,
    env: ProcessEnvSource,
    cached_result: RefCell<Option<ReadinessResult>>,
}

#[derive(Clone)]
pub struct ReadinessChecker(Rc<Inner>);

impl ReadinessChecker {
    /// `host` and `env` stand for `child_process` and `process.env`.
    pub fn new(
        config: DeploymentConfig,
        project_root: &str,
        logger: Rc<dyn DeployLogger>,
        host: Rc<dyn Host>,
        env: ProcessEnvSource,
    ) -> Self {
        ReadinessChecker(Rc::new(Inner {
            config,
            project_root: resolve(&[project_root]),
            logger,
            host,
            env,
            cached_result: RefCell::new(None),
        }))
    }

    /// The cached result unless `force_refresh`.
    pub fn check_readiness(
        &self,
        force_refresh: bool,
    ) -> LocalFuture<'static, Result<ReadinessResult, DeployError>> {
        let this = self.clone();
        Box::pin(async move {
            let inner = &this.0;
            if !force_refresh && let Some(cached) = inner.cached_result.borrow().clone() {
                return Ok(ReadinessResult {
                    cached: true,
                    ..cached
                });
            }

            let timestamp = date_now();
            let test_passed = start(this.clone().run_test_command()).await?;

            let mut git_clean = true;
            if inner.config.require_clean_git {
                git_clean = this.check_git_clean().await?;
            }
            let branch_match = this.check_branch().await?;

            let script_configured = inner
                .config
                .script_path
                .as_deref()
                .is_some_and(|path| !path.is_empty());
            let ready = test_passed && git_clean && branch_match && script_configured;
            let mut reasons: Vec<String> = Vec::new();
            if !script_configured {
                reasons.push("no deployment script configured (DEPLOY_SCRIPT_PATH)".to_owned());
            }
            if !test_passed {
                reasons.push("test command failed".to_owned());
            }
            if !git_clean {
                reasons.push("git working directory has uncommitted changes".to_owned());
            }
            if !branch_match {
                reasons.push(format!(
                    "current branch does not match target branch \"{}\"",
                    inner.config.target_branch
                ));
            }

            let result = ReadinessResult {
                ready,
                reason: (!reasons.is_empty()).then(|| reasons.join("; ")),
                test_passed,
                git_clean,
                branch_match,
                timestamp,
                cached: false,
            };
            *inner.cached_result.borrow_mut() = Some(result.clone());
            inner.logger.debug(
                "Readiness check complete",
                meta([
                    ("ready", ready.into()),
                    ("testPassed", test_passed.into()),
                    ("gitClean", git_clean.into()),
                    ("branchMatch", branch_match.into()),
                ]),
            )?;
            Ok(result)
        })
    }

    pub fn invalidate_cache(&self) {
        *self.0.cached_result.borrow_mut() = None;
    }

    pub fn validate_script_path(&self, script_path: &str) -> Result<String, DeployError> {
        validate_script_path(script_path, &self.0.project_root)
    }

    async fn run_test_command(self) -> Result<bool, DeployError> {
        let inner = &self.0;
        let test_command = &inner.config.test_command;
        inner
            .logger
            .debug(&format!("Running test command: {test_command}"), None)?;

        let Some((command, args)) = parse_command(test_command) else {
            inner
                .logger
                .warn(&format!("Invalid test command: {test_command}"), None)?;
            return Ok(false);
        };

        let run = run_bounded_process_with(
            Rc::clone(&inner.host),
            BoundedProcessOptions {
                command,
                args: Some(args),
                cwd: inner.project_root.clone(),
                env: Some(env_object(&(inner.env)())),
                timeout_ms: inner.config.test_timeout_ms,
                max_output_chars: 10.0 * 1024.0,
                kill_tree_on_exit: true,
                on_spawn: None,
            },
        )
        .await?;
        if let Some(error) = run.error {
            inner
                .logger
                .warn(&format!("Test command error: {error}"), None)?;
            return Ok(false);
        }
        if run.timed_out || run.signal.is_some() {
            inner.logger.warn(
                &format!(
                    "Test command killed by signal: {}{}",
                    run.signal.as_deref().unwrap_or("SIGTERM"),
                    if run.timed_out { " (timed out)" } else { "" }
                ),
                None,
            )?;
            return Ok(false);
        }
        if run.exit_code != Some(0) {
            let mut message = JsString::from(format!(
                "Test command failed with exit code {}: ",
                run.exit_code
                    .map_or_else(|| "null".to_owned(), |code| code.to_string())
            ));
            message.push(&run.stderr.slice(0, Some(200)));
            inner.logger.warn_units(message)?;
        }
        Ok(run.exit_code == Some(0))
    }

    fn check_git_clean(&self) -> Task<Result<bool, DeployError>> {
        self.git(
            &["status", "--porcelain"],
            30_000.0,
            64 * 1024,
            "Git status error",
            |stdout, _| stdout.is_empty(),
        )
    }

    fn check_branch(&self) -> Task<Result<bool, DeployError>> {
        self.git(
            &["rev-parse", "--abbrev-ref", "HEAD"],
            10_000.0,
            1024,
            "Git branch check error",
            |stdout, config| JsString::from(config.target_branch.as_str()).units() == stdout,
        )
    }

    /// One `spawn("git", ...)` with Node's `timeout` option; `judge` reads the trimmed output of
    /// a run that exited 0.
    fn git(
        &self,
        args: &[&str],
        timeout_ms: f64,
        cap: usize,
        failure: &'static str,
        judge: fn(&[u16], &DeploymentConfig) -> bool,
    ) -> Task<Result<bool, DeployError>> {
        let task: Task<Result<bool, DeployError>> = Task::pending();
        let stdout = RefCell::new(JsString::new());
        let timer: Rc<Cell<Option<TimerHandle>>> = Rc::default();
        let settle = task.clone();
        let inner = Rc::clone(&self.0);
        let armed = Rc::clone(&timer);
        let broken = Cell::new(false);
        let listener = Rc::new(move |event: ChildEvent| match event {
            ChildEvent::Stdout(chunk) => {
                let mut kept = stdout.borrow_mut();
                if kept.len() < cap {
                    let mut units = JsString::new();
                    units.push_str(&String::from_utf8_lossy(&chunk));
                    let room = i64::try_from(cap - kept.len()).unwrap_or(i64::MAX);
                    kept.push(&units.slice(0, Some(room)));
                }
            }
            ChildEvent::Error(error) => {
                match inner.logger.warn(&format!("{failure}: {error}"), None) {
                    Ok(()) => settle.settle(Ok(false)),
                    // Thrown out of the emitter: the `close` that follows a failed spawn is
                    // never emitted then, and the check waits for good.
                    Err(thrown) => {
                        broken.set(true);
                        uncaught(Thrown(thrown.message));
                    }
                }
            }
            ChildEvent::Exit(_) => {
                if let Some(timer) = armed.take() {
                    timer.clear();
                }
            }
            ChildEvent::Close(_) if broken.get() => {}
            ChildEvent::Close(status) => {
                let clean = status.code == Some(0)
                    && judge(trim_units(stdout.borrow().units()), &inner.config);
                settle.settle(Ok(clean));
            }
            ChildEvent::Stderr(_) | ChildEvent::StdoutEnd | ChildEvent::StderrEnd => {}
        });
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        let spawned = spawn(
            &*self.0.host,
            "git",
            &args,
            SpawnOptions {
                cwd: Some(self.0.project_root.clone()),
                env: ChildEnv::Object(env_object(&(self.0.env)())),
                detached: false,
                windows_hide: false,
                stdio: Stdio::Output,
            },
            listener,
        );
        match spawned {
            Ok(spawned) => {
                // Its stderr is a pipe nobody reads: a git that says too much there waits.
                spawned.leave_stderr();
                timer.set(Some(set_timeout(timeout_ms, move || {
                    spawned.kill("SIGTERM");
                })));
            }
            // A throw inside the promise executor rejects it.
            Err(error) => task.settle(Err(error.into())),
        }
        task
    }
}

/// Splits a command line as the original does: quotes and backslashes, no shell.
fn parse_command(command_line: &str) -> Option<(String, Vec<String>)> {
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaping = false;

    for c in trim(command_line).chars() {
        if escaping {
            current.push(c);
            escaping = false;
            continue;
        }
        if c == '\\' {
            escaping = true;
            continue;
        }
        if let Some(open) = quote {
            if c == open {
                quote = None;
            } else {
                current.push(c);
            }
            continue;
        }
        if c == '\'' || c == '"' {
            quote = Some(c);
            continue;
        }
        if is_js_space(c) {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            continue;
        }
        current.push(c);
    }

    if escaping || quote.is_some() {
        return None;
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    let mut tokens = tokens.into_iter();
    let command = tokens.next()?;
    Some((command, tokens.collect()))
}
