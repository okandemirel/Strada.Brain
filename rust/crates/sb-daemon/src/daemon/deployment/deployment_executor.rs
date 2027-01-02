//! `src/daemon/deployment/deployment-executor.ts`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::LocalFuture;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_proc::daemon::deployment::bounded_process::{
    BoundedProcessOptions, run_bounded_process_with,
};
use sb_proc::host::{Child, Host};
use sb_rt::{date_now, start};
use sb_sqlite::{Db, Handle};

use super::deployment_types::{
    CircuitState, DeployError, DeployResult, DeploymentConfig, DeploymentLogEntry, DeploymentStats,
};
use super::logger::{DeployLogger, meta};
use super::readiness_checker::ProcessEnvSource;
use super::validate_script_path::{resolve, validate_script_path};
use crate::daemon::security::approval_queue::random_uuid;

/// Cap per captured stream and stored output, in UTF-16 units.
const MAX_OUTPUT_BYTES: i64 = 10 * 1024;

/// Every status a deploy that did not go out ends in.
const FAILED_STATUSES: [&str; 5] = [
    "failed",
    "post_verify_failed",
    "cancelled",
    "rollback_completed",
    "rollback_failed",
];

const SCHEMA: &str = "
      CREATE TABLE IF NOT EXISTS deployment_log (
        id TEXT PRIMARY KEY,
        proposed_at INTEGER NOT NULL,
        approved_at INTEGER,
        approved_by TEXT,
        agent_id TEXT,
        status TEXT NOT NULL DEFAULT 'proposed',
        script_output TEXT,
        duration INTEGER,
        error TEXT
      )
    ";

/// The approved proposal `execute` is given.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Proposal {
    pub id: String,
    pub approved_by: Option<String>,
    pub agent_id: Option<String>,
}

#[derive(Default)]
pub struct DeploymentExecutorOptions {
    /// The deploy circuit breaker's state, for [`DeploymentExecutor::get_stats`].
    pub circuit_state: Option<Box<dyn Fn() -> CircuitState>>,
}

/// A script's run, before its duration is known.
#[derive(Clone)]
struct ScriptRun {
    success: bool,
    exit_code: Option<i64>,
    signal: Option<String>,
    stdout: JsString,
    stderr: JsString,
}

struct Failure {
    output: JsString,
    error: JsString,
}

struct Inner {
    config: DeploymentConfig,
    project_root: String,
    logger: Rc<dyn DeployLogger>,
    db: Db,
    connection: Handle,
    host: Rc<dyn Host>,
    env: ProcessEnvSource,
    active_process: RefCell<Option<Rc<dyn Child>>>,
    active_proposal_id: RefCell<Option<String>>,
    deployment_in_progress: Cell<bool>,
    circuit_state: Option<Box<dyn Fn() -> CircuitState>>,
}

#[derive(Clone)]
pub struct DeploymentExecutor(Rc<Inner>);

fn text(value: impl Into<JsString>) -> Value {
    Value::String(value.into())
}

fn optional_text(value: Option<&str>) -> Value {
    value.map_or(Value::Null, text)
}

fn joined(parts: &[&JsString]) -> JsString {
    sb_js::js_concat(parts)
}

fn or_else(value: &JsString, other: &str) -> JsString {
    if value.is_empty() {
        other.into()
    } else {
        value.clone()
    }
}

/// A script path that is configured: there and not empty.
fn configured(path: &Option<String>) -> Option<&str> {
    path.as_deref().filter(|path| !path.is_empty())
}

impl DeploymentExecutor {
    /// `host` and `env` stand for `child_process` and `process.env`.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        config: DeploymentConfig,
        project_root: &str,
        logger: Rc<dyn DeployLogger>,
        db: Db,
        connection: Handle,
        options: DeploymentExecutorOptions,
        host: Rc<dyn Host>,
        env: ProcessEnvSource,
    ) -> Result<Self, DeployError> {
        let executor = DeploymentExecutor(Rc::new(Inner {
            config,
            project_root: resolve(&[project_root]),
            logger,
            db,
            connection,
            host,
            env,
            active_process: RefCell::new(None),
            active_proposal_id: RefCell::new(None),
            deployment_in_progress: Cell::new(false),
            circuit_state: options.circuit_state,
        }));
        executor.init_schema()?;
        executor.end_interrupted_deployments()?;
        Ok(executor)
    }

    /// Runs the deployment script for an approved proposal and records what happened.
    pub fn execute(
        &self,
        proposal: Proposal,
    ) -> LocalFuture<'static, Result<DeployResult, DeployError>> {
        let this = self.clone();
        Box::pin(async move {
            let inner = &this.0;
            if inner.deployment_in_progress.get() {
                return this.refuse_approved(&proposal, "Deployment already in progress");
            }
            let Some(script_path) = configured(&inner.config.script_path) else {
                return this.refuse_approved(
                    &proposal,
                    "No deployment script configured (DEPLOY_SCRIPT_PATH)",
                );
            };

            inner.deployment_in_progress.set(true);
            *inner.active_proposal_id.borrow_mut() = Some(proposal.id.clone());
            let start_time = date_now();

            let outcome = this
                .deploy(&proposal, script_path, start_time)
                .await
                .or_else(|error| Err(this.end_thrown(&proposal, start_time, error)?));
            inner.deployment_in_progress.set(false);
            inner.active_process.borrow_mut().take();
            inner.active_proposal_id.borrow_mut().take();
            outcome
        })
    }

    /// The `catch` of `execute`: whatever threw after the approval still ends the row, and is
    /// thrown on, unless the logger throws in its place.
    fn end_thrown(
        &self,
        proposal: &Proposal,
        start_time: f64,
        error: DeployError,
    ) -> Result<DeployError, DeployError> {
        if let Err(log_error) = self.update_log_entry(
            &proposal.id,
            "failed",
            None,
            Some(date_now() - start_time),
            Some(&error.message.as_str().into()),
        ) {
            self.0.logger.error(
                "Could not record the failed deployment",
                meta([
                    ("proposalId", text(proposal.id.as_str())),
                    ("error", text(log_error.message)),
                ]),
            )?;
        }
        Ok(error)
    }

    /// The body of `execute`'s `try`.
    async fn deploy(
        &self,
        proposal: &Proposal,
        script_path: &str,
        start_time: f64,
    ) -> Result<DeployResult, DeployError> {
        let inner = &self.0;
        self.mark_executing(proposal)?;
        let resolved = validate_script_path(script_path, &inner.project_root)?;
        let run = start(self.clone().run_script(resolved, proposal.clone())).await?;
        let duration_ms = date_now() - start_time;
        let result = DeployResult {
            success: run.success,
            exit_code: run.exit_code,
            signal: run.signal,
            stdout: run.stdout,
            stderr: run.stderr,
            duration_ms,
        };

        if result.success {
            if configured(&inner.config.post_script_path).is_some() {
                let (success, stderr) =
                    start(self.clone().run_post_verify(proposal.clone())).await?;
                if !success {
                    let failure = Failure {
                        error: joined(&[
                            &"Post-verify failed: ".into(),
                            &or_else(&stderr, "the script exited non-zero"),
                        ]),
                        output: stderr,
                    };
                    self.update_log_entry(
                        &proposal.id,
                        "post_verify_failed",
                        Some(&failure.output),
                        Some(duration_ms),
                        Some(&failure.error),
                    )?;
                    inner.logger.error(
                        "Post-verify script failed",
                        meta([("proposalId", text(proposal.id.as_str()))]),
                    )?;
                    // The new version is live and failed its health check.
                    start(
                        self.clone()
                            .run_rollback(proposal.clone(), duration_ms, failure),
                    )
                    .await?;
                    return Ok(DeployResult {
                        success: false,
                        ..result
                    });
                }
            }
            self.update_log_entry(
                &proposal.id,
                "completed",
                Some(&result.stdout),
                Some(duration_ms),
                None,
            )?;
            inner.logger.info(
                "Deployment completed successfully",
                meta([
                    ("proposalId", text(proposal.id.as_str())),
                    ("durationMs", Value::Number(duration_ms)),
                ]),
            )?;
        } else {
            let ended = result.signal.clone().unwrap_or_else(|| {
                let code = result
                    .exit_code
                    .map_or_else(|| "null".to_owned(), |code| code.to_string());
                format!("exit code {code}")
            });
            let failure = Failure {
                output: result.stderr.clone(),
                error: or_else(
                    &result.stderr,
                    &format!("Deployment script ended with {ended}"),
                ),
            };
            self.update_log_entry(
                &proposal.id,
                "failed",
                Some(&failure.output),
                Some(duration_ms),
                Some(&failure.error),
            )?;
            inner.logger.error(
                "Deployment failed",
                meta([
                    ("proposalId", text(proposal.id.as_str())),
                    (
                        "exitCode",
                        result
                            .exit_code
                            .map_or(Value::Null, |code| Value::Number(code as f64)),
                    ),
                    ("signal", optional_text(result.signal.as_deref())),
                ]),
            )?;
            start(
                self.clone()
                    .run_rollback(proposal.clone(), duration_ms, failure),
            )
            .await?;
        }
        Ok(result)
    }

    /// An approved proposal this executor will not run still ends, as `failed` with the
    /// reason; the row of the deploy that is running is left alone.
    fn refuse_approved(
        &self,
        proposal: &Proposal,
        reason: &str,
    ) -> Result<DeployResult, DeployError> {
        if self.0.active_proposal_id.borrow().as_deref() != Some(proposal.id.as_str()) {
            self.mark_executing(proposal)?;
            self.update_log_entry(
                &proposal.id,
                "failed",
                None,
                Some(0.0),
                Some(&reason.into()),
            )?;
        }
        Ok(DeployResult {
            success: false,
            exit_code: None,
            signal: None,
            stdout: JsString::new(),
            stderr: reason.into(),
            duration_ms: 0.0,
        })
    }

    async fn run_rollback(
        self,
        proposal: Proposal,
        duration_ms: f64,
        failure: Failure,
    ) -> Result<(), DeployError> {
        let inner = &self.0;
        let Some(script) = configured(&inner.config.rollback_script_path) else {
            return Ok(());
        };
        let attempt: Result<(), DeployError> = async {
            let path = validate_script_path(script, &inner.project_root)?;
            inner.logger.info(
                "Running rollback script",
                meta([
                    ("proposalId", text(proposal.id.as_str())),
                    ("rollbackPath", text(path.as_str())),
                ]),
            )?;
            let run = start(self.clone().run_script(path, proposal.clone())).await?;
            // The rollback's output is added to the deploy's, not put in its place.
            let with_rollback = |output: &JsString| {
                if output.is_empty() {
                    return failure.output.clone();
                }
                let newline = if failure.output.is_empty() { "" } else { "\n" };
                joined(&[
                    &failure.output,
                    &newline.into(),
                    &"--- rollback ---\n".into(),
                    output,
                ])
            };
            if run.success {
                inner.logger.info(
                    "Rollback completed",
                    meta([("proposalId", text(proposal.id.as_str()))]),
                )?;
                self.update_log_entry(
                    &proposal.id,
                    "rollback_completed",
                    Some(&with_rollback(&run.stdout)),
                    Some(duration_ms),
                    Some(&failure.error),
                )
            } else {
                inner.logger.error(
                    "Rollback failed",
                    meta([
                        ("proposalId", text(proposal.id.as_str())),
                        ("stderr", text(run.stderr.clone())),
                    ]),
                )?;
                self.update_log_entry(
                    &proposal.id,
                    "rollback_failed",
                    Some(&with_rollback(&run.stderr)),
                    Some(duration_ms),
                    Some(&joined(&[
                        &failure.error,
                        &"\nRollback failed: ".into(),
                        &or_else(&run.stderr, "the script exited non-zero"),
                    ])),
                )
            }
        }
        .await;
        let Err(error) = attempt else {
            return Ok(());
        };
        inner.logger.error(
            "Rollback script error",
            meta([
                ("proposalId", text(proposal.id.as_str())),
                ("error", text(error.message.as_str())),
            ]),
        )?;
        self.update_log_entry(
            &proposal.id,
            "rollback_failed",
            Some(&failure.output),
            Some(duration_ms),
            Some(&joined(&[
                &failure.error,
                &"\nRollback could not run: ".into(),
                &error.message.as_str().into(),
            ])),
        )
    }

    /// Sends SIGTERM to the running script.
    pub fn cancel(&self) -> Result<(), DeployError> {
        let child = self.0.active_process.borrow().clone();
        if let Some(child) = child {
            child.kill("SIGTERM");
            let id = self.0.active_proposal_id.borrow().clone();
            if let Some(id) = id.filter(|id| !id.is_empty()) {
                self.run(
                    "UPDATE deployment_log SET status = ? WHERE id = ?",
                    vec![text("cancelled"), text(id)],
                )?;
            }
            self.0.logger.warn("Deployment cancelled", None)?;
        }
        Ok(())
    }

    pub fn is_in_progress(&self) -> bool {
        self.0.deployment_in_progress.get()
    }

    /// Creates a `proposed` row and returns its id.
    pub fn log_proposal(&self, agent_id: Option<&str>) -> Result<String, DeployError> {
        let id = random_uuid();
        let now = date_now();
        self.run(
            "INSERT INTO deployment_log (id, proposed_at, agent_id, status) VALUES (?, ?, ?, ?)",
            vec![
                text(id.as_str()),
                Value::Number(now),
                optional_text(agent_id),
                text("proposed"),
            ],
        )?;
        Ok(id)
    }

    /// The most recent rows; 20 when no limit is given.
    pub fn get_history(&self, limit: Option<f64>) -> Result<Vec<DeploymentLogEntry>, DeployError> {
        let rows = self.all(
            "SELECT * FROM deployment_log ORDER BY proposed_at DESC LIMIT ?",
            vec![Value::Number(limit.unwrap_or(20.0))],
        )?;
        Ok(rows.iter().map(row_to_entry).collect())
    }

    pub fn get_stats(
        &self,
        circuit_breaker_state: Option<CircuitState>,
    ) -> Result<DeploymentStats, DeployError> {
        let count = |row: Option<Object>| match row.as_ref().and_then(|row| row.get("cnt")) {
            Some(Value::Number(n)) => *n,
            _ => 0.0,
        };
        let total = self.get("SELECT COUNT(*) as cnt FROM deployment_log", vec![])?;
        let successful = self.get(
            "SELECT COUNT(*) as cnt FROM deployment_log WHERE status = ?",
            vec![text("completed")],
        )?;
        let failed = self.get(
            "SELECT COUNT(*) as cnt FROM deployment_log WHERE status IN (?, ?, ?, ?, ?)",
            FAILED_STATUSES.iter().map(|status| text(*status)).collect(),
        )?;
        let last = self.get(
            "SELECT * FROM deployment_log ORDER BY proposed_at DESC LIMIT 1",
            vec![],
        )?;
        Ok(DeploymentStats {
            total_deployments: count(total),
            successful: count(successful),
            failed: count(failed),
            last_deployment: last.as_ref().map(row_to_entry),
            circuit_breaker_state: circuit_breaker_state
                .or_else(|| self.0.circuit_state.as_ref().map(|state| state()))
                .unwrap_or(CircuitState::Closed),
        })
    }

    fn exec(&self, sql: &'static str) -> Result<(), DeployError> {
        Ok(self
            .0
            .db
            .with(&self.0.connection, move |c| sb_sqlite::exec(c, sql))?)
    }

    fn run(&self, sql: &'static str, params: Vec<Value>) -> Result<usize, DeployError> {
        Ok(self
            .0
            .db
            .with(&self.0.connection, move |c| sb_sqlite::run(c, sql, &params))?)
    }

    fn get(&self, sql: &'static str, params: Vec<Value>) -> Result<Option<Object>, DeployError> {
        Ok(self
            .0
            .db
            .with(&self.0.connection, move |c| sb_sqlite::get(c, sql, &params))?)
    }

    fn all(&self, sql: &'static str, params: Vec<Value>) -> Result<Vec<Object>, DeployError> {
        Ok(self
            .0
            .db
            .with(&self.0.connection, move |c| sb_sqlite::all(c, sql, &params))?)
    }

    fn init_schema(&self) -> Result<(), DeployError> {
        self.exec(SCHEMA)?;
        self.exec(
            "CREATE INDEX IF NOT EXISTS idx_deployment_log_status ON deployment_log(status)",
        )?;
        self.exec(
            "CREATE INDEX IF NOT EXISTS idx_deployment_log_proposed ON deployment_log(proposed_at DESC)",
        )
    }

    /// A row still `executing` belongs to a runtime that stopped mid-deploy.
    fn end_interrupted_deployments(&self) -> Result<(), DeployError> {
        let ended = self.run(
            "UPDATE deployment_log SET status = ?, error = ? WHERE status = ?",
            vec![
                text("failed"),
                text("Strada stopped while this deployment ran; whether the script finished is unknown"),
                text("executing"),
            ],
        )?;
        if ended > 0 {
            self.0.logger.warn(
                "Ended deployments a stopped runtime left executing",
                meta([("count", Value::Number(ended as f64))]),
            )?;
        }
        Ok(())
    }

    /// The environment of a script: an allowlist, never the whole of `process.env`.
    fn script_env(&self, proposal: &Proposal) -> Vec<(String, Option<String>)> {
        let windows = self.0.host.platform() == "win32";
        let env = (self.0.env)();
        let inherited = |name: &str, fallback: &str| {
            let value = env.get(name).or_else(|| {
                // Windows reads `process.env` without regard to case.
                env.iter()
                    .filter(|(key, _)| windows && key.eq_ignore_ascii_case(name))
                    .min_by_key(|(key, _)| key.as_str())
                    .map(|(_, value)| value)
            });
            (
                name.to_owned(),
                Some(value.cloned().unwrap_or_else(|| fallback.to_owned())),
            )
        };
        let set = |name: &str, value: &str| (name.to_owned(), Some(value.to_owned()));
        vec![
            inherited("PATH", "/usr/local/bin:/usr/bin:/bin"),
            inherited("HOME", ""),
            inherited("SHELL", "/bin/sh"),
            inherited("LANG", "en_US.UTF-8"),
            inherited("TERM", "xterm-256color"),
            inherited("NODE_ENV", "production"),
            set("DEPLOY_TRIGGER", "auto"),
            set("DEPLOY_PROPOSAL_ID", &proposal.id),
            set(
                "DEPLOY_APPROVED_BY",
                proposal.approved_by.as_deref().unwrap_or(""),
            ),
        ]
    }

    /// One script, without a shell, bounded in time and output.
    async fn run_script(
        self,
        script: String,
        proposal: Proposal,
    ) -> Result<ScriptRun, DeployError> {
        let inner = &self.0;
        let env = self.script_env(&proposal);
        let spawned = self.clone();
        let run = run_bounded_process_with(
            Rc::clone(&inner.host),
            BoundedProcessOptions {
                command: script,
                args: None,
                cwd: inner.project_root.clone(),
                env: Some(env),
                timeout_ms: inner.config.execution_timeout_ms,
                max_output_chars: MAX_OUTPUT_BYTES as f64,
                kill_tree_on_exit: false,
                on_spawn: Some(Box::new(move |child| {
                    *spawned.0.active_process.borrow_mut() = Some(Rc::clone(child));
                    Ok(())
                })),
            },
        )
        .await?;
        let mut stderr = run.stderr;
        if let Some(error) = &run.error {
            stderr = error.to_string().as_str().into();
        } else if run.timed_out {
            if !stderr.is_empty() {
                stderr.push_str("\n");
            }
            stderr.push_str(&format!(
                "Script timed out after {}ms",
                sb_js::number::number_to_string(inner.config.execution_timeout_ms)
            ));
        }
        Ok(ScriptRun {
            success: run.error.is_none()
                && !run.timed_out
                && run.exit_code == Some(0)
                && run.signal.is_none(),
            exit_code: run.exit_code,
            signal: run.signal,
            stdout: run.stdout,
            stderr,
        })
    }

    async fn run_post_verify(self, proposal: Proposal) -> Result<(bool, JsString), DeployError> {
        let Some(script) = configured(&self.0.config.post_script_path) else {
            return Ok((true, JsString::new()));
        };
        // A post-verify script that cannot run fails verification, so the rollback runs.
        let resolved = match validate_script_path(script, &self.0.project_root) {
            Ok(resolved) => resolved,
            Err(error) => return Ok((false, error.message.as_str().into())),
        };
        let run = start(self.clone().run_script(resolved, proposal)).await?;
        Ok((run.success, run.stderr))
    }

    /// The approval is the moment the proposal starts running.
    fn mark_executing(&self, proposal: &Proposal) -> Result<(), DeployError> {
        self.run(
            "UPDATE deployment_log SET status = ?, approved_at = ?, approved_by = ? WHERE id = ?",
            vec![
                text("executing"),
                Value::Number(date_now()),
                optional_text(proposal.approved_by.as_deref()),
                text(proposal.id.as_str()),
            ],
        )?;
        Ok(())
    }

    fn update_log_entry(
        &self,
        id: &str,
        status: &str,
        output: Option<&JsString>,
        duration: Option<f64>,
        error: Option<&JsString>,
    ) -> Result<(), DeployError> {
        self.run(
            "UPDATE deployment_log SET status = ?, script_output = ?, duration = ?, error = ? WHERE id = ?",
            vec![
                text(status),
                output.map_or(Value::Null, |o| text(o.slice(0, Some(MAX_OUTPUT_BYTES)))),
                duration.map_or(Value::Null, Value::Number),
                error.map_or(Value::Null, |e| text(e.clone())),
                text(id),
            ],
        )?;
        Ok(())
    }
}

fn row_to_entry(row: &Object) -> DeploymentLogEntry {
    let column = |name: &str| row.get(name).cloned().unwrap_or(Value::Undefined);
    let optional = |name: &str| match column(name) {
        Value::Null => Value::Undefined,
        value => value,
    };
    DeploymentLogEntry {
        id: column("id"),
        proposed_at: column("proposed_at"),
        approved_at: optional("approved_at"),
        approved_by: optional("approved_by"),
        agent_id: optional("agent_id"),
        status: column("status"),
        script_output: optional("script_output"),
        duration: optional("duration"),
        error: optional("error"),
    }
}
