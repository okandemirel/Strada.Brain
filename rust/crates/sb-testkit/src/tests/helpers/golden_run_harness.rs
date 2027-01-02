//! `tests/helpers/golden-run-harness.ts`: one request through the real bootstrap, with only the
//! edges of the process replaced. Shared by every golden run.
//!
//! Replaced, and nothing else: the provider and channel factories and the framework vault
//! targets (see [`super::golden_run_edges`]); the network (every `fetch` is refused, git children
//! may not reach a remote, the framework sync's git fallback is off); the disk outside the run's
//! own folder. Workspace leases are kept, with their root moved into the run's folder.
//!
//! A Rust process cannot change its own environment, so each golden test runs in a child of its
//! own test binary ([`golden_test`]), started with the environment the original's worker has.

use std::cell::RefCell;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

use sb_app::core::bootstrap::compose::product::{HostOptions, product_host};
use sb_app::core::bootstrap::{BootstrapOptions, BootstrapResult, bootstrap};
use sb_app::core::shutdown_handlers::system::SystemProcess;
use sb_config::config::config::load_config;
use sb_config::config::config_types::Config;
use sb_contracts::tasks::types::{TERMINAL_STATUSES, Task as TaskRecord, TaskStatus};
use sb_js::JsString;
use sb_log::logger::capture::{self, CapturedLine};
use sb_log::logger::{create_logger_with_console, get_log_ring_buffer};
use sb_log::runtime_paths::{Env, process_env};
use sb_net::net::{ErrorInfo, Fetch, RequestInit, Response, Thrown};
use sb_records::tasks::task_storage::TaskStorage;
use sb_rt::{Task, date_now, sleep, start};
use sb_sqlite::Db;
use sb_workspace::core::bootstrap_stages::workspace_lease_setup::test_edges as workspace_edges;

use super::checkout_runtime_entries::{new_runtime_entries, runtime_entries_in};
use super::golden_run_edges::{
    self as edges, Delivered, ProviderCall, Step, load_script, reset_edges,
};
use super::mock_provider::CapturedToolResult;
use crate::error::TestkitError;

// ─── The process of one golden test ──────────────────────────────────────────

/// The child's name of the test it runs.
const CHILD: &str = "SB_GOLDEN_CHILD";
/// The test's own folder, made by the parent and removed by it.
const SANDBOX: &str = "SB_GOLDEN_SANDBOX";
/// A folder the outcomes of the child's runs are written to, when the caller asks for one.
const KEEP: &str = "SB_GOLDEN_KEEP";

/// The checkout this crate was built in.
pub fn repository() -> PathBuf {
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    sb_log::node_fs::canonicalize(&from).unwrap_or(from)
}

/// The checkout as the run's install: a link in the run's `sandbox`, so that the Strada checkouts
/// a developer keeps beside this one are not found.
pub fn install_root(sandbox: &Path) -> PathBuf {
    sandbox.join("install")
}

#[cfg(unix)]
fn link_install(sandbox: &Path) -> std::io::Result<PathBuf> {
    let link = install_root(sandbox);
    if !link.exists() {
        std::os::unix::fs::symlink(repository(), &link)?;
    }
    Ok(link)
}

/// A link needs a right here that a test does not have.
#[cfg(not(unix))]
fn link_install(_: &Path) -> std::io::Result<PathBuf> {
    Ok(repository())
}

/// Where the test runs: the checkout. A run must leave no `.strada*` entry here.
pub fn golden_working_dir() -> PathBuf {
    repository()
}

fn failed(message: impl Into<String>) -> TestkitError {
    TestkitError::GoldenRun(message.into())
}

fn io(error: std::io::Error) -> TestkitError {
    failed(error.to_string())
}

/// Runs `body` as the golden test `name` (the test's full name in its binary): in this process
/// when it is the child, else in a child with the sandboxed environment, whose failure is this
/// test's.
///
/// # Panics
///
/// When the test fails, with the child's output.
#[allow(clippy::panic)]
pub fn golden_test<F>(name: &str, body: impl FnOnce() -> F)
where
    F: Future<Output = ()> + 'static,
{
    if std::env::var(CHILD).is_ok_and(|child| child == name) {
        let body = body();
        let in_time = sb_rt::run(async move {
            let done = start(async move {
                body.await;
                true
            });
            let limit = start(async {
                sleep(GOLDEN_RUN_TIMEOUT_MS).await;
                false
            });
            sb_rt::race(vec![done, limit]).await.value
        });
        match in_time {
            Ok(true) => return,
            Ok(false) => panic!("Test timed out in {GOLDEN_RUN_TIMEOUT_MS}ms."),
            Err(error) => panic!("golden run: {error}"),
        }
    }
    if let Err(error) = run_child(name) {
        panic!("{error}");
    }
}

/// One golden child at a time, as the original's files run theirs: the runs are about timers,
/// and they look for stray entries in the one checkout.
static ONE_RUN: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn run_child(name: &str) -> Result<(), TestkitError> {
    let _turn = ONE_RUN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let sandbox = std::env::temp_dir().join(format!(
        "golden-run-{}-{}",
        std::process::id(),
        sandbox_number()
    ));
    let fakes = sandbox.join("fakes");
    std::fs::create_dir_all(&fakes).map_err(io)?;
    let sandbox = sb_log::node_fs::canonicalize(&sandbox).map_err(io)?;
    // No program that signs in, installs or publishes is ever the real one.
    for fake in ["claude", "codex", "gh", "npm", "dotnet"] {
        write_program(&sandbox.join("fakes").join(fake), "#!/bin/sh\nexit 1\n")?;
        // Windows runs no such script: its stand-in is a `.cmd`.
        #[cfg(windows)]
        write_program(
            &sandbox.join("fakes").join(format!("{fake}.cmd")),
            "@exit /b 1\r\n",
        )?;
    }
    let path = std::env::join_paths(std::iter::once(sandbox.join("fakes")).chain(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
    ))
    .map_err(|e| failed(e.to_string()))?;
    let mut child = Command::new(std::env::current_exe().map_err(io)?);
    child
        .args(["--exact", name, "--nocapture", "--test-threads", "1"])
        .current_dir(repository())
        .env_clear()
        .env("PATH", path)
        .env(CHILD, name)
        .env(SANDBOX, &sandbox)
        .env("HOME", &sandbox)
        .env("USERPROFILE", &sandbox)
        .env("STRADA_HOME", sandbox.join(".strada"))
        // As the original's global setup: the checkout is not the config root.
        .env("STRADA_SOURCE_CHECKOUT", "false")
        // As its test runner sets them: failed plans and tool calls are archived apart.
        .env("VITEST", "true")
        .env("NODE_ENV", "test")
        .env("TMPDIR", &sandbox)
        .env("TZ", "UTC")
        .env("LANG", "en_US.UTF-8")
        // A git child is outside this process: no remote for it.
        .env("GIT_ALLOW_PROTOCOL", "file");
    // Where Windows looks for what Unix names `TMPDIR`.
    #[cfg(windows)]
    child.env("TEMP", &sandbox).env("TMP", &sandbox);
    for passed in [
        "GOLDEN_RUN_PROVIDER_DELAY_MS",
        KEEP,
        "SYSTEMROOT",
        "PATHEXT",
        "COMSPEC",
    ] {
        if let Some(value) = std::env::var_os(passed) {
            child.env(passed, value);
        }
    }
    let ran = child.output();
    let _ = std::fs::remove_dir_all(&sandbox);
    let ran = ran.map_err(io)?;
    let out = String::from_utf8_lossy(&ran.stdout);
    // A name no test of the binary has would run nothing and pass.
    if ran.status.success() && out.contains("1 passed") {
        return Ok(());
    }
    Err(failed(format!(
        "golden test {name}: {}\n{out}\n{}",
        ran.status,
        String::from_utf8_lossy(&ran.stderr)
    )))
}

fn sandbox_number() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos())
}

fn write_program(path: &Path, script: &str) -> Result<(), TestkitError> {
    std::fs::write(path, script).map_err(io)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).map_err(io)?;
    }
    Ok(())
}

// ─── The edges of the process ────────────────────────────────────────────────

thread_local! {
    /// Every request the process tried to send. Each one is refused.
    static CONNECT_ATTEMPTS: RefCell<Vec<String>> = RefCell::default();
}

/// `connect ECONNREFUSED` for every request.
struct Refused;

impl Fetch for Refused {
    fn fetch(&self, url: &str, _: RequestInit) -> Task<Result<Response, Thrown>> {
        let target = url
            .split_once("://")
            .map_or(url, |(_, rest)| rest.split('/').next().unwrap_or(rest));
        CONNECT_ATTEMPTS.with_borrow_mut(|attempts| attempts.push(target.to_owned()));
        start(async {
            // Delivered in the I/O phase, as a real refusal is.
            sb_rt::set_immediate().await;
            Err(Thrown::Error(Box::new(ErrorInfo {
                name: "TypeError".to_owned(),
                message: JsString::from("fetch failed"),
                code: None,
                errno: None,
                syscall: None,
                hostname: None,
                cause: Some(Thrown::Error(Box::new(ErrorInfo {
                    name: "Error".to_owned(),
                    message: JsString::from("connect ECONNREFUSED (golden run: no network)"),
                    code: Some(sb_js::json::Value::from("ECONNREFUSED")),
                    errno: None,
                    syscall: None,
                    hostname: None,
                    cause: None,
                    dom: false,
                }))),
                dom: false,
            })))
        })
    }
}

/// The test's own folder and the quiet logger, made once per process on the first run.
fn sandbox() -> Result<PathBuf, TestkitError> {
    let folder = std::env::var(SANDBOX)
        .map_err(|_| failed("golden run: a run belongs inside golden_test"))?;
    let folder = PathBuf::from(folder);
    // Made before bootstrap, whose createLogger then returns it: at info and without the
    // console.
    let log = folder.join("golden-run.log");
    create_logger_with_console("info", &log.to_string_lossy(), Box::new(std::io::sink()))
        .map_err(|e| failed(e.to_string()))?;
    Ok(folder)
}

/// The run's warnings that its lease managers could not be built, so it ran without leases.
pub fn isolation_disabled(run: &GoldenOutcome) -> Vec<String> {
    run.logged
        .iter()
        .map(|line| line.message.clone())
        .filter(|message| message.starts_with("Workspace isolation disabled"))
        .collect()
}

// ─── Where a stalled run stopped ─────────────────────────────────────────────

/// Boot and run share one budget, and shutdown has its own, all inside the test's two minutes.
const BOOT_AND_RUN_MS: f64 = 108_000.0;
const SHUTDOWN_MS: f64 = 10_000.0;
/// How long a test may take.
const GOLDEN_RUN_TIMEOUT_MS: f64 = 120_000.0;

fn fixed(value: f64, digits: u32) -> String {
    sb_js::number::to_fixed(value, digits).unwrap_or_default()
}

fn seconds(ms: f64) -> String {
    format!("{} s", fixed(ms / 1000.0, 1))
}

struct RunClock {
    start: f64,
    phases: Vec<String>,
    run: Rc<edges::ScriptedRun>,
}

impl RunClock {
    fn new(run: Rc<edges::ScriptedRun>) -> Self {
        Self {
            start: date_now(),
            phases: Vec::new(),
            run,
        }
    }

    fn boot_and_run_left(&self) -> f64 {
        (self.start + BOOT_AND_RUN_MS - date_now()).max(0.0)
    }

    fn progress(&self) -> String {
        let ring = get_log_ring_buffer();
        let last_lines = ring
            .iter()
            .skip(ring.len().saturating_sub(6))
            .map(|entry| {
                format!(
                    "[{}] {}",
                    entry.level.name(),
                    entry.message.to_string_lossy()
                )
            })
            .collect::<Vec<_>>()
            .join(" | ");
        let phases = if self.phases.is_empty() {
            "no phase finished".to_owned()
        } else {
            self.phases.join(", ")
        };
        // Diagnostic only; not known where there is no /proc.
        let load = std::fs::read_to_string("/proc/loadavg")
            .ok()
            .and_then(|text| text.split(' ').next().map(sb_js::number::to_number))
            .map_or_else(|| "?".to_owned(), |one| fixed(one, 0));
        format!(
            "{} in ({phases}; load {load}). Steps served: [{}]; connections refused: [{}]; last log lines: {}",
            seconds(date_now() - self.start),
            self.run.served().join(", "),
            CONNECT_ATTEMPTS.with_borrow(|a| a.join(", ")),
            if last_lines.is_empty() {
                "(none)"
            } else {
                &last_lines
            }
        )
    }

    /// Waits for `work` at most `limit_ms`, and records how long the phase took.
    async fn within<T: Clone + 'static>(
        &mut self,
        phase: &str,
        limit_ms: f64,
        work: Task<T>,
    ) -> Result<T, TestkitError> {
        let started = date_now();
        let done = start(async move { Some(work.await) });
        let limit = start(async move {
            sleep(limit_ms).await;
            None
        });
        match sb_rt::race(vec![done, limit]).await.value {
            Some(value) => {
                self.phases
                    .push(format!("{phase} {}", seconds(date_now() - started)));
                Ok(value)
            }
            None => Err(failed(format!(
                "golden run: the budget ran out during {phase}. {}",
                self.progress()
            ))),
        }
    }
}

/// The progress reporter's heartbeat is a real timer: with it on, the messages a run delivers
/// depend on the machine's load. A run therefore starts with it off (0 means off).
const HEARTBEAT_OFF_MS: f64 = 0.0;

fn make_config(
    project: &str,
    memory_dir: &str,
    chain: &[String],
    heartbeat_after_ms: f64,
) -> Result<Rc<Config>, TestkitError> {
    let mut env: Env = Env::new();
    let mut set = |name: &str, value: String| {
        env.insert(name.to_owned(), value);
    };
    set("UNITY_PROJECT_PATH", project.to_owned());
    set("PROVIDER_CHAIN", chain.join(","));
    for seat in chain {
        set(
            &format!("{}_API_KEY", seat.to_uppercase()),
            format!("golden-run-not-a-{seat}-key"),
        );
    }
    set("MEMORY_DB_PATH", memory_dir.to_owned());
    // Relative by default: it, and the dynamic profiles opened beside it, would land in the
    // checkout.
    set(
        "MODEL_INTELLIGENCE_DB_PATH",
        sb_js::path::join(&[memory_dir, "model-intelligence.db"]),
    );
    // What a child process logs at. This process's logger is made by the test.
    set("LOG_LEVEL", "error".to_owned());
    // Embeddings: semantic memory and RAG call an embedding API.
    set("MEMORY_ENABLED", "false".to_owned());
    set("RAG_ENABLED", "false".to_owned());
    // Unity project discovery, and the self vault, which indexes this repository.
    set("STRADA_VAULT_ENABLED", "false".to_owned());
    set("STRADA_VAULT_SELF_ENABLED", "false".to_owned());
    // Listeners and the update check are not the loop.
    set("DASHBOARD_ENABLED", "false".to_owned());
    set("AUTO_UPDATE_ENABLED", "false".to_owned());
    set(
        "INTERACTION_HEARTBEAT_AFTER_MS",
        sb_js::number::number_to_string(heartbeat_after_ms),
    );
    let mut config = load_config(Some(&env)).map_err(|e| failed(e.to_string()))?;
    // Not settable from the environment. The sync itself still runs.
    Rc::make_mut(&mut config)
        .strada
        .framework_sync
        .get_or_insert_with(Default::default)
        .git_fallback_enabled = Some(false);
    Ok(config)
}

// ─── The run ─────────────────────────────────────────────────────────────────

pub const GOLDEN_CHAT_ID: &str = "cli-local";

/// Whether the run is over, of the chat's tasks, oldest first, and the texts it received.
pub type Settled = Rc<dyn Fn(&[TaskRecord], &[JsString]) -> bool>;

#[derive(Clone)]
pub struct GoldenRequest {
    /// The run's folder under the test's sandbox: its project and memory live there.
    pub name: String,
    pub request: String,
    pub script: Vec<Step>,
    /// PROVIDER_CHAIN's seats, in order; each needs its `scripted_seat` edge. One deepseek seat
    /// when unset.
    pub chain: Option<Vec<String>>,
    /// `interaction.heartbeatAfterMs` for this run; off when unset.
    pub heartbeat_after_ms: Option<f64>,
    /// Read every 50 ms once the request is handed off. An unscripted provider call ends the
    /// wait at once.
    pub settled: Settled,
}

pub struct GoldenOutcome {
    /// The chat's newest task as the task store recorded it.
    pub task: Option<TaskRecord>,
    /// Every task the chat's request produced, oldest first.
    pub tasks: Vec<TaskRecord>,
    /// Every message the chat received, in order.
    pub delivered: Vec<Delivered>,
    pub served: Vec<String>,
    /// The call each served step answered, in the order of `served`.
    pub calls: Vec<ProviderCall>,
    pub violations: Vec<JsString>,
    /// What each tool reported back to the worker, in order.
    pub tool_results: Vec<CapturedToolResult>,
    pub project: String,
    /// Where the run's workspace leases were made: a folder beside the project.
    pub lease_root: String,
    /// Where bootstrap keeps provider health.
    pub provider_health_file: String,
    /// Every line the run logged, from boot to shutdown, in order.
    pub logged: Vec<CapturedLine>,
    /// `.strada*` entries the run left in the working directory.
    pub stray_entries: Vec<String>,
}

/// The usual end of a run: the newest task is terminal and, when it completed, the result it
/// recorded reached the chat.
pub fn settled_when_answered(tasks: &[TaskRecord], delivered: &[JsString]) -> bool {
    let Some(task) = tasks.last() else {
        return false;
    };
    if !TERMINAL_STATUSES.contains(&task.status) {
        return false;
    }
    task.status != TaskStatus::Completed
        || task
            .result
            .as_ref()
            .is_some_and(|result| delivered.contains(result))
}

fn to_chat() -> Vec<Delivered> {
    edges::delivered()
        .into_iter()
        .filter(|m| m.chat_id == GOLDEN_CHAT_ID)
        .collect()
}

fn chat_tasks(store: &TaskStorage) -> Result<Vec<TaskRecord>, TestkitError> {
    let mut tasks = store
        .list_by_chat_id(GOLDEN_CHAT_ID, None)
        .map_err(|e| failed(e.to_string()))?;
    tasks.reverse();
    Ok(tasks)
}

pub async fn run_golden(request: GoldenRequest) -> Result<GoldenOutcome, TestkitError> {
    let folder = sandbox()?.join(&request.name);
    let at = |part: &str| folder.join(part).to_string_lossy().into_owned();
    let project = at("project");
    let memory_dir = at("memory");
    let lease_root = at("leases");
    std::fs::create_dir_all(&project).map_err(io)?;
    std::fs::write(
        folder.join("project/README.md"),
        "# A tiny project with no Unity in it\n",
    )
    .map_err(io)?;
    // Read when bootstrap builds its lease managers.
    workspace_edges::set_lease_root(Some(lease_root.clone()));
    let process = process_env();
    capture::start();
    let working_dir = golden_working_dir();
    let entries_before = runtime_entries_in(&working_dir).map_err(io)?;
    let chain = request
        .chain
        .clone()
        .unwrap_or_else(|| vec!["deepseek".to_owned()]);
    let run = load_script(&request.script, &chain);
    reset_edges(run.clone());
    let mut clock = RunClock::new(run.clone());

    let config = make_config(
        &project,
        &memory_dir,
        &chain,
        request.heartbeat_after_ms.unwrap_or(HEARTBEAT_OFF_MS),
    )?;
    let repo = repository().to_string_lossy().into_owned();
    let install = link_install(&sandbox()?).map_err(io)?;
    // A fresh host has its own provider health: nothing an earlier run recorded cools a
    // provider down.
    let host = product_host(HostOptions {
        skill_env: sb_extensions::env::ProcessEnv::from_entries(
            process
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        ),
        process: Rc::new(SystemProcess::new(process.clone())),
        env: process,
        module_dir: format!("{repo}/src/core"),
        nodehost_script: format!("{repo}/rust/crates/sb-nodehost/nodehost/host.mjs"),
        install_root: install.to_string_lossy().into_owned(),
        cwd: repo,
        http: Rc::new(Refused),
    })
    .map_err(|e| failed(e.to_string()))?;

    let booting: Task<Result<Rc<BootstrapResult>, String>> = start(async move {
        bootstrap(
            BootstrapOptions {
                channel_type: "cli".to_owned(),
                config,
                daemon_mode: false,
                before_channel_connect: None,
                post_setup_bootstrap: None,
            },
            Rc::new(host),
        )
        .await
        .map(Rc::new)
        .map_err(|e| e.to_string())
    });
    let left = clock.boot_and_run_left();
    let app = clock
        .within("bootstrap", left, booting.clone())
        .await
        .and_then(|booted| booted.map_err(failed));
    let app = match app {
        Ok(app) => app,
        Err(error) => {
            // A boot that finishes after its limit is still shut down.
            drop(start(async move {
                if let Ok(late) = booting.await {
                    let _ = (late.shutdown)().await;
                }
            }));
            capture::take();
            return Err(error);
        }
    };

    let mut tasks: Vec<TaskRecord> = Vec::new();
    let worked = async {
        let Some(channel) = edges::channel() else {
            return Err(failed(
                "golden run: bootstrap did not build its channel through initializeChannel",
            ));
        };
        let db = Db::spawn().map_err(|e| failed(e.to_string()))?;
        let store = TaskStorage::new(db, sb_js::path::join(&[&memory_dir, "tasks.db"]));
        store.initialize().map_err(|e| failed(e.to_string()))?;
        let waited = async {
            // Awaits the real message handler, so it shares the budget too.
            let text = JsString::from(request.request.as_str());
            let handed = start(async move {
                channel
                    .simulate_incoming_message(GOLDEN_CHAT_ID, &text, None, None, None)
                    .await
                    .map_err(|e| e.to_string())
            });
            let left = clock.boot_and_run_left();
            clock
                .within("the hand-off", left, handed)
                .await?
                .map_err(failed)?;
            let deadline = date_now() + clock.boot_and_run_left();
            loop {
                if !run.violations().is_empty() {
                    break;
                }
                let seen = chat_tasks(&store)?;
                let texts: Vec<JsString> = to_chat().into_iter().map(|m| m.text).collect();
                let over = (request.settled)(&seen, &texts);
                if over {
                    break;
                }
                if date_now() >= deadline {
                    let statuses = seen
                        .iter()
                        .map(|t| t.status.as_str())
                        .collect::<Vec<_>>()
                        .join(" → ");
                    let statuses = if statuses.is_empty() {
                        "not created".to_owned()
                    } else {
                        statuses
                    };
                    return Err(failed(format!(
                        "golden run: the chat's tasks are {statuses}. {}",
                        clock.progress()
                    )));
                }
                sleep(50.0).await;
            }
            // As they stand when the wait ended, which a violation ends early.
            chat_tasks(&store)
        }
        .await;
        let closed = store.close().map_err(|e| failed(e.to_string()));
        let waited = waited?;
        closed?;
        Ok(waited)
    }
    .await;

    // The shutdown runs whatever happened, and its failure is the one reported.
    let stopping = (app.shutdown)();
    let stopped = clock
        .within("shutdown", SHUTDOWN_MS, stopping)
        .await
        .and_then(|done| done.map_err(|e| failed(format!("golden run: shutdown failed: {e:?}"))));
    let logged = capture::take();
    stopped?;
    tasks.extend(worked?);

    Ok(GoldenOutcome {
        task: tasks.last().cloned(),
        tasks,
        delivered: to_chat(),
        served: run.served(),
        calls: run.calls(),
        violations: run.violations(),
        tool_results: run.provider.get_tool_results(),
        project,
        lease_root,
        provider_health_file: sb_js::path::join(&[&memory_dir, "provider-health.json"]),
        logged,
        stray_entries: new_runtime_entries(&working_dir, &entries_before).map_err(io)?,
    })
}
