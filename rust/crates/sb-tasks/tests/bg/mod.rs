//! The mocks of `src/tasks/background-executor.test.ts`: the mock orchestrator, the faked
//! agent runner of its `vi.mock`, a lease manager, and the helpers around them. The executor
//! is the real one; its task manager is `executor_fakes::Fake`.
//!
//! A binary using this also declares `mod executor_fakes;`.

// Every test binary uses a part of this.
#![allow(dead_code, clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;

use sb_agent::agents::orchestrator::{
    SupervisorAdmissionDecision, SupervisorAdmissionReason, SupervisorAdmissionRequest,
};
use sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_contracts::agents::multi::workspace_lease_manager::{WorkspaceLease, WorkspaceLeaseKind};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::goals::types::{GoalNode, GoalNodes, GoalStatus, GoalTree};
use sb_contracts::supervisor::supervisor_types::SupervisorResult;
use sb_contracts::tasks::orchestrator_contract::{IOrchestrator, ProgressSink};
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::runner::agent_runner::{
    AgentRunRequest, AgentRunResult, AgentRunner, IOStrategy, RunnerMode, TerminalStatus,
};
use sb_goals::goals::decompose::decomposer::{
    DecomposeOptions, DecomposerSettings, GoalDecomposer,
};
use sb_js::JsString;
use sb_js::json::Value;
use sb_rt::{AbortController, AbortSignal};
use sb_tasks::tasks::background_executor::{
    BackgroundExecutor, BackgroundExecutorOptions, LeaseSource, RunnerSource, SupervisorAdmitter,
    admission_hook,
};
use sb_workspace::agents::multi::workspace_lease_manager::WorkspaceLeaseRequest;

use crate::executor_fakes::{Fake, health, logger};

pub fn js(text: &str) -> JsString {
    JsString::from(text)
}

/// Runs `check` after each step of the virtual clock until it holds: `vi.waitFor`.
pub async fn wait_for(what: &str, check: impl Fn() -> bool) {
    for _ in 0..6000 {
        for _ in 0..16 {
            sb_rt::set_immediate().await;
        }
        if check() {
            return;
        }
        sb_rt::sleep(10.0).await;
    }
    panic!("never happened: {what}");
}

/// Lets everything that is due run, without moving the clock.
pub async fn settle() {
    for _ in 0..64 {
        sb_rt::set_immediate().await;
    }
}

// ─── The log (the original's `logSpies`) ────────────────────────────────────

/// The lines of this binary's log file, parsed. One file for all tests of a binary, so a
/// test that looks for a line names something only it wrote (a task id), or is alone in it.
pub fn log_lines() -> Vec<Value> {
    let written = std::fs::read_to_string(logger()).unwrap_or_default();
    written
        .lines()
        .filter_map(|line| sb_js::json::parse(line).ok())
        .collect()
}

/// The lines with this message; `level` as `logSpies.warn` is "warn".
pub fn logged(level: &str, message: &str) -> Vec<Value> {
    let is = |line: &Value, key: &str, want: &str| {
        line.get(key)
            .and_then(Value::as_str)
            .is_some_and(|got| got.to_string_lossy() == want)
    };
    log_lines()
        .into_iter()
        .filter(|line| is(line, "level", level) && is(line, "message", message))
        .collect()
}

// ─── The mock orchestrator ──────────────────────────────────────────────────

pub type Admission = Result<SupervisorAdmissionDecision, AppError>;
type AdmitFn = Rc<dyn Fn(SupervisorAdmissionRequest) -> LocalFuture<'static, Admission>>;

/// `evaluateSupervisorAdmission`: every call is kept; the default declines to `direct_worker`
/// for `low_complexity`.
#[derive(Default)]
pub struct Admitter {
    pub calls: RefCell<Vec<SupervisorAdmissionRequest>>,
    answer: RefCell<Option<AdmitFn>>,
}

impl Admitter {
    /// `mockImplementation`.
    pub fn answer_with<F>(&self, f: impl Fn(SupervisorAdmissionRequest) -> F + 'static)
    where
        F: Future<Output = Admission> + 'static,
    {
        *self.answer.borrow_mut() = Some(Rc::new(move |p| Box::pin(f(p))));
    }

    /// `mockResolvedValue`.
    pub fn resolve(&self, decision: SupervisorAdmissionDecision) {
        self.answer_with(move |_| std::future::ready(Ok(decision.clone())));
    }

    pub fn count(&self) -> usize {
        self.calls.borrow().len()
    }

    pub fn call(&self, nth: usize) -> SupervisorAdmissionRequest {
        self.calls.borrow()[nth].clone()
    }
}

impl SupervisorAdmitter for Admitter {
    fn evaluate_supervisor_admission(
        &self,
        params: SupervisorAdmissionRequest,
    ) -> LocalFuture<'static, Admission> {
        self.calls.borrow_mut().push(params.clone());
        match self.answer.borrow().clone() {
            Some(answer) => answer(params),
            None => Box::pin(std::future::ready(Ok(
                SupervisorAdmissionDecision::DirectWorker(SupervisorAdmissionReason::LowComplexity),
            ))),
        }
    }
}

/// `{ path: "supervisor", result: { success: true, output, succeeded, ... } }` with no nodes;
/// change the fields that differ.
pub fn supervisor_result(output: &str, succeeded: f64) -> SupervisorResult {
    SupervisorResult {
        success: true,
        partial: false,
        output: js(output),
        total_nodes: succeeded,
        succeeded,
        failed: 0.0,
        blocked: 0.0,
        skipped: 0.0,
        total_cost: 0.0,
        total_duration: 0.0,
        node_results: Vec::new(),
        verification: None,
    }
}

pub fn supervised(result: SupervisorResult) -> SupervisorAdmissionDecision {
    SupervisorAdmissionDecision::Supervisor(result)
}

pub fn direct(reason: SupervisorAdmissionReason) -> SupervisorAdmissionDecision {
    SupervisorAdmissionDecision::DirectWorker(reason)
}

// ─── The decomposer ─────────────────────────────────────────────────────────

/// A prompt the decomposer would take apart: `shouldDecompose` answers yes.
pub const LONG_PROMPT: &str =
    "Do something complex, at a length that the decomposer would want to take apart";

/// `createMockDecomposer()`: the real decomposer, on a provider that counts its calls and
/// answers none. A plan it is asked for is a call.
pub struct Planner {
    pub decomposer: Rc<GoalDecomposer>,
    asked: Rc<Cell<usize>>,
}

struct Counting(Rc<Cell<usize>>);

#[async_trait::async_trait(?Send)]
impl IAIProvider for Counting {
    fn name(&self) -> String {
        "mock".into()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }
    async fn chat(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.0.set(self.0.get() + 1);
        Err(AppError::new("no plan"))
    }
}

impl Planner {
    pub fn new() -> Self {
        let asked = Rc::new(Cell::new(0));
        Self {
            decomposer: GoalDecomposer::new(
                Some(Rc::new(Counting(asked.clone()))),
                health(),
                Rc::default(),
                DecomposerSettings::default(),
            ),
            asked,
        }
    }

    /// `shouldDecompose.mockReturnValue(true)`, for this prompt.
    pub fn wants(&self, prompt: &str) {
        assert!(self.decomposer.should_decompose(&js(prompt)));
    }

    /// `expect(decomposeProactive).not.toHaveBeenCalled()`; a plan asked for here is counted,
    /// so the count can tell.
    pub async fn never_decomposed(&self) {
        assert_eq!(self.asked.get(), 0, "the decomposer was asked for a plan");
        let _ = self
            .decomposer
            .clone()
            .decompose_proactive("s".into(), js(LONG_PROMPT), DecomposeOptions::default())
            .await;
        assert!(self.asked.get() > 0);
    }
}

// ─── The faked runner ───────────────────────────────────────────────────────

/// The `baseResult` of the `vi.mock`, completed with this text.
pub fn run_result(status: TerminalStatus, text: &str) -> AgentRunResult {
    AgentRunResult {
        status,
        final_text: js(text),
        final_summary: js(text),
        reason: None,
        provider: "mock".into(),
        model: None,
        catalog_version: "mock:default".into(),
        assignment_version: 0.0,
        workspace_id: None,
        touched_files: Vec::new(),
        tool_trace: Vec::new(),
        verification_results: Vec::new(),
        review_findings: Vec::new(),
        artifacts: Vec::new(),
        usage: None,
        terminal_state: None,
        cancel_reason: None,
    }
}

pub fn completed(text: &str) -> AgentRunResult {
    run_result(TerminalStatus::Completed, text)
}

/// One run: the request, and `io` (`signal` is `io.external_signal()`, `onProgress` is
/// `io.on_event`).
#[derive(Clone)]
pub struct Run {
    pub request: Rc<AgentRunRequest>,
    pub io: Rc<dyn IOStrategy>,
}

impl Run {
    pub fn signal(&self) -> AbortSignal {
        self.io.external_signal()
    }

    pub fn prompt(&self) -> String {
        self.request.prompt.to_string_lossy()
    }
}

pub type Answer = Result<AgentRunResult, AppError>;
type RunFn = Rc<dyn Fn(Run) -> LocalFuture<'static, Answer>>;

/// `runWorkerTask` and `runBackgroundTask` in one: the default completes with "task done".
/// A `runBackgroundTask` answer `text` is `Ok(completed(text))`.
#[derive(Default)]
pub struct Runner {
    pub calls: RefCell<Vec<Run>>,
    answer: RefCell<Option<RunFn>>,
}

impl Runner {
    pub fn answer_with<F>(&self, f: impl Fn(Run) -> F + 'static)
    where
        F: Future<Output = Answer> + 'static,
    {
        *self.answer.borrow_mut() = Some(Rc::new(move |run| Box::pin(f(run))));
    }

    pub fn resolve(&self, result: AgentRunResult) {
        self.answer_with(move |_| std::future::ready(Ok(result.clone())));
    }

    pub fn resolve_text(&self, text: &str) {
        self.resolve(completed(text));
    }

    pub fn reject(&self, message: &str) {
        let message = message.to_owned();
        self.answer_with(move |_| std::future::ready(Err(AppError::new(message.clone()))));
    }

    pub fn count(&self) -> usize {
        self.calls.borrow().len()
    }

    pub fn call(&self, nth: usize) -> Run {
        self.calls.borrow()[nth].clone()
    }
}

struct Selected(Rc<Runner>);

pub struct Runners(pub Rc<Runner>);

impl RunnerSource for Runners {
    fn select(
        &self,
        _: &Rc<dyn IOrchestrator>,
        _: RunnerMode,
    ) -> Result<Rc<dyn AgentRunner>, AppError> {
        Ok(Rc::new(Selected(self.0.clone())))
    }
}

impl AgentRunner for Selected {
    fn run(
        &self,
        request: AgentRunRequest,
        io: Rc<dyn IOStrategy>,
    ) -> LocalFuture<'static, Answer> {
        let run = Run {
            request: Rc::new(request),
            io,
        };
        self.0.calls.borrow_mut().push(run.clone());
        match self.0.answer.borrow().clone() {
            Some(answer) => answer(run),
            None => Box::pin(std::future::ready(Ok(completed("task done")))),
        }
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

pub struct Orchestrator {
    /// `None`: a host without `evaluateSupervisorAdmission`.
    pub admitter: Option<Rc<Admitter>>,
}

impl IOrchestrator for Orchestrator {
    fn create_agent_core_port(&self) -> Result<Rc<dyn std::any::Any>, AppError> {
        Err(AppError::new("no port"))
    }
    fn get_agent_core_clock(&self) -> Result<Rc<dyn std::any::Any>, AppError> {
        Err(AppError::new("no clock"))
    }
    fn supervisor_admission(&self) -> Option<Rc<dyn std::any::Any>> {
        self.admitter
            .clone()
            .map(|a| admission_hook(a as Rc<dyn SupervisorAdmitter>))
    }
}

/// `createMockOrchestrator()`.
#[derive(Clone, Default)]
pub struct Mocks {
    pub admit: Rc<Admitter>,
    pub runner: Rc<Runner>,
}

impl Mocks {
    pub fn new() -> Self {
        Self::default()
    }

    /// The options of `new BackgroundExecutor({ orchestrator })`, the runner faked.
    pub fn options(&self) -> BackgroundExecutorOptions {
        let mut options = BackgroundExecutorOptions::new(
            Rc::new(Orchestrator {
                admitter: Some(self.admit.clone()),
            }),
            health(),
        );
        options.runners = Some(Rc::new(Runners(self.runner.clone())));
        options
    }

    /// A host that cannot be asked about the supervisor.
    pub fn options_without_admission(&self) -> BackgroundExecutorOptions {
        let mut options = self.options();
        options.orchestrator = Rc::new(Orchestrator { admitter: None });
        options
    }

    /// An executor with `manager` set. Its mission re-arm timer is armed, as the original's.
    pub fn executor(&self, manager: &Rc<Fake>) -> BackgroundExecutor {
        executor_with(self.options(), manager)
    }
}

pub fn executor_with(options: BackgroundExecutorOptions, manager: &Rc<Fake>) -> BackgroundExecutor {
    let executor = BackgroundExecutor::new(options);
    executor.set_task_manager(manager.clone());
    executor
}

/// The mock task manager: every write is recorded in order (`manager.count("complete")`,
/// `manager.texts("fail")`, ...).
pub fn manager() -> Rc<Fake> {
    Fake::new(Vec::new())
}

// ─── Tasks and trees ────────────────────────────────────────────────────────

/// `createTestTask()`: change the fields the test overrides.
pub fn test_task() -> Task {
    let mut task = crate::executor_fakes::task("task_test123");
    task.chat_id = "chat1".into();
    task.channel_type = "cli".into();
    task.title = js("Test task");
    task.status = TaskStatus::Pending;
    task.prompt = js("Do something complex");
    task.created_at = sb_rt::date_now();
    task.updated_at = sb_rt::date_now();
    task.origin = None;
    task
}

pub fn task_with(edit: impl FnOnce(&mut Task)) -> Task {
    let mut task = test_task();
    edit(&mut task);
    task
}

pub fn node(
    id: &str,
    parent: Option<&str>,
    task: &str,
    depends_on: &[&str],
    depth: f64,
) -> GoalNode {
    let now = sb_rt::date_now();
    GoalNode {
        id: id.into(),
        parent_id: parent.map(Into::into),
        task: js(task),
        depends_on: depends_on.iter().map(|d| (*d).into()).collect(),
        depth,
        status: GoalStatus::Pending,
        result: None,
        error: None,
        created_at: now,
        updated_at: now,
        started_at: None,
        completed_at: None,
        retry_count: None,
        redecomposition_count: None,
        review_status: None,
        review_iterations: None,
    }
}

/// `buildTestGoalTree()`: ids are new on every call.
pub fn goal_tree() -> GoalTree {
    thread_local!(static NEXT: Cell<u32> = const { Cell::new(0) });
    let n = NEXT.with(|next| {
        next.set(next.get() + 1);
        next.get()
    });
    let (root, first, second) = (
        format!("goal_{n}_root"),
        format!("goal_{n}_c1"),
        format!("goal_{n}_c2"),
    );
    let mut nodes = GoalNodes::default();
    for node in [
        node(&root, None, "Root task", &[], 0.0),
        node(&first, Some(&root), "Step 1", &[], 1.0),
        node(&second, Some(&root), "Step 2", &[&first], 1.0),
    ] {
        nodes.set(node.id.clone(), node);
    }
    GoalTree {
        root_id: root.as_str().into(),
        session_id: "test-session".into(),
        task_description: js("Root task"),
        nodes,
        created_at: sb_rt::date_now(),
        plan_summary: Some(js("Test plan")),
    }
}

/// `enqueue(task, new AbortController().signal, vi.fn())`.
pub fn enqueue(executor: &BackgroundExecutor, task: Task) -> Submitted {
    let controller = AbortController::new();
    let progress = Rc::new(RefCell::new(Vec::new()));
    let sink: ProgressSink = {
        let progress = progress.clone();
        Rc::new(move |update| {
            progress.borrow_mut().push(update);
            Ok(())
        })
    };
    executor
        .enqueue(task, controller.signal().clone(), sink)
        .unwrap();
    Submitted {
        controller,
        progress,
    }
}

pub struct Submitted {
    pub controller: AbortController,
    pub progress: Rc<RefCell<Vec<sb_contracts::tasks::types::TaskProgressUpdate>>>,
}

// ─── Leases ─────────────────────────────────────────────────────────────────

/// `{ written: [], conflicts: [], removed: [], deleted: [], failed: [],
/// conflictsQuarantinedUnder: null, quarantined: 0 }`.
pub fn commit_result() -> WorkspaceCommitResult {
    WorkspaceCommitResult {
        written: Vec::new(),
        conflicts: Vec::new(),
        removed: Vec::new(),
        deleted: Vec::new(),
        failed: Vec::new(),
        quarantined: 0.0,
        conflicts_quarantined_under: None,
        refused_system_owned: None,
        refused_framework_package: None,
        captures_pruned: None,
        commits_replayed: None,
        change_review: None,
    }
}

type CommitFn = Rc<dyn Fn() -> LocalFuture<'static, Result<WorkspaceCommitResult, AppError>>>;
type ReleaseFn = Rc<dyn Fn() -> Result<(), AppError>>;

/// A lease whose `commit` and `release` are counted and logged into `order`.
pub struct Lease {
    pub id: String,
    pub path: RefCell<String>,
    pub commits: Cell<usize>,
    pub releases: Cell<usize>,
    pub order: Rc<RefCell<Vec<String>>>,
    commit: RefCell<CommitFn>,
    release: RefCell<ReleaseFn>,
}

impl Lease {
    pub fn new(id: &str, path: &str) -> Rc<Self> {
        Rc::new(Self {
            id: id.to_owned(),
            path: RefCell::new(path.to_owned()),
            commits: Cell::new(0),
            releases: Cell::new(0),
            order: Rc::default(),
            commit: RefCell::new(Rc::new(|| {
                Box::pin(std::future::ready(Ok(commit_result())))
            })),
            release: RefCell::new(Rc::new(|| Ok(()))),
        })
    }

    pub fn commit_with<F>(&self, f: impl Fn() -> F + 'static)
    where
        F: Future<Output = Result<WorkspaceCommitResult, AppError>> + 'static,
    {
        *self.commit.borrow_mut() = Rc::new(move || Box::pin(f()));
    }

    pub fn commits_as(&self, result: WorkspaceCommitResult) {
        self.commit_with(move || std::future::ready(Ok(result.clone())));
    }

    pub fn release_with(&self, f: impl Fn() -> Result<(), AppError> + 'static) {
        *self.release.borrow_mut() = Rc::new(f);
    }
}

#[async_trait::async_trait(?Send)]
impl WorkspaceLease for Lease {
    fn id(&self) -> String {
        self.id.clone()
    }
    fn kind(&self) -> WorkspaceLeaseKind {
        WorkspaceLeaseKind::TempCopy
    }
    fn source_root(&self) -> String {
        self.path.borrow().clone()
    }
    fn lease_root(&self) -> String {
        self.path.borrow().clone()
    }
    fn path(&self) -> String {
        self.path.borrow().clone()
    }
    fn label(&self) -> Option<String> {
        None
    }
    fn worker_id(&self) -> Option<String> {
        None
    }
    fn created_at(&self) -> f64 {
        0.0
    }
    async fn commit(&self) -> Result<WorkspaceCommitResult, AppError> {
        self.commits.set(self.commits.get() + 1);
        self.order.borrow_mut().push("commit".into());
        let commit = self.commit.borrow().clone();
        commit().await
    }
    async fn release(&self) -> Result<(), AppError> {
        self.releases.set(self.releases.get() + 1);
        self.order.borrow_mut().push("release".into());
        let release = self.release.borrow().clone();
        release()
    }
}

/// `{ acquireLease: vi.fn().mockResolvedValue(lease) }`.
pub struct Leases {
    pub lease: Rc<Lease>,
    pub requests: RefCell<Vec<WorkspaceLeaseRequest>>,
}

impl Leases {
    pub fn of(lease: &Rc<Lease>) -> Rc<Self> {
        Rc::new(Self {
            lease: lease.clone(),
            requests: RefCell::default(),
        })
    }
}

impl LeaseSource for Leases {
    fn acquire_lease(
        &self,
        request: WorkspaceLeaseRequest,
    ) -> LocalFuture<'static, Result<Rc<dyn WorkspaceLease>, AppError>> {
        self.requests.borrow_mut().push(request);
        let lease: Rc<dyn WorkspaceLease> = self.lease.clone();
        Box::pin(std::future::ready(Ok(lease)))
    }

    fn dispose(&self) -> LocalFuture<'static, Result<(), AppError>> {
        Box::pin(std::future::ready(Ok(())))
    }
}
