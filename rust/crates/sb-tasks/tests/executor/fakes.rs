//! The scripted runner, admission, leases, wallet and monitor of `record-world.ts`.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_agent::agents::orchestrator::{
    SupervisorAdmissionDecision, SupervisorAdmissionReason, SupervisorAdmissionRequest,
};
use sb_budget::budget::budget_types::{BudgetSource, CostMetadata};
use sb_contracts::agent_core::events::agent_event::ProgressInput;
use sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_contracts::agents::multi::workspace_lease_manager::{WorkspaceLease, WorkspaceLeaseKind};
use sb_contracts::agents::providers::provider_core_interface::ToolResult;
use sb_contracts::agents::supervisor::supervisor_types::{WorkerToolTrace, WorkerUsageEvent};
use sb_contracts::goals::types::GoalTree;
use sb_contracts::supervisor::supervisor_types::{
    FileChange, FileChangeAction, NodeResult, NodeStatus, SupervisorResult,
};
use sb_contracts::tasks::orchestrator_contract::IOrchestrator;
use sb_contracts::tasks::types::TaskUsageEvent;
use sb_contracts::traits::MonitorSink;
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::runner::agent_runner::{
    AgentRunRequest, AgentRunResult, AgentRunner, IOStrategy, RunnerMode, TerminalStatus,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_rt::{Task, sleep, start};
use sb_tasks::tasks::background_executor::{
    LeaseSource, RunWallet, RunnerSource, SupervisorAdmitter, admission_hook,
};
use sb_workspace::agents::multi::workspace_lease_manager::WorkspaceLeaseRequest;

use super::{Trace, clean, goal_tree, num_of, progress_update, push, strings_of};
use crate::common::{arr, flag, num, opt, text};

/// What the fakes share with the scenario that runs.
pub struct Scene {
    pub trace: Trace,
    /// The folder of the scenario, masked out of everything recorded.
    pub dir: String,
    /// The project of a scenario with git.
    pub root: Option<String>,
    pub start: f64,
}

impl Scene {
    fn under(&self, path: &str) -> Value {
        path.strip_prefix(&self.dir).unwrap_or(path).into()
    }

    pub fn git(&self, args: &[&str]) {
        super::git(self.root.as_deref().unwrap(), args);
    }

    fn branch(&self, name: &str) {
        self.git(&["checkout", "-q", "-b", name]);
        self.git(&["commit", "-q", "--allow-empty", "-m", name]);
        self.git(&["checkout", "-q", "main"]);
    }
}

/// Scripts by the token the prompt carries: each use takes the next one, the last one stays.
pub struct Scripts(RefCell<LinkedHashMap<JsString, VecDeque<Value>>>);

impl Scripts {
    pub fn new(setup: &Value, key: &str) -> Self {
        let mut map = LinkedHashMap::new();
        if let Some(Value::Object(scripts)) = opt(setup, key) {
            for (token, list) in scripts.iter() {
                let list = list.as_array().unwrap_or_default();
                map.insert(token.clone(), list.iter().cloned().collect());
            }
        }
        Scripts(RefCell::new(map))
    }

    fn take(&self, prompt: &JsString) -> Option<Value> {
        let text = prompt.to_string();
        for (token, list) in self.0.borrow_mut().iter_mut() {
            if text.contains(&token.to_string()) {
                return if list.len() > 1 {
                    list.pop_front()
                } else {
                    list.front().cloned()
                };
            }
        }
        None
    }
}

fn usage(value: &Value) -> WorkerUsageEvent {
    WorkerUsageEvent {
        provider: text(value, "provider").to_string(),
        model: opt(value, "model")
            .and_then(Value::as_str)
            .map(ToString::to_string),
        input_tokens: num(value, "inputTokens"),
        output_tokens: num(value, "outputTokens"),
        cache_creation_input_tokens: opt(value, "cacheCreationInputTokens")
            .and_then(Value::as_number),
        cache_read_input_tokens: opt(value, "cacheReadInputTokens").and_then(Value::as_number),
    }
}

pub struct Runners {
    pub scene: Rc<Scene>,
    pub scripts: Rc<Scripts>,
}

impl RunnerSource for Runners {
    fn select(
        &self,
        _: &Rc<dyn IOrchestrator>,
        mode: RunnerMode,
    ) -> Result<Rc<dyn AgentRunner>, AppError> {
        Ok(Rc::new(Runner {
            scene: self.scene.clone(),
            scripts: self.scripts.clone(),
            mode,
        }))
    }
}

struct Runner {
    scene: Rc<Scene>,
    scripts: Rc<Scripts>,
    mode: RunnerMode,
}

impl AgentRunner for Runner {
    fn run(
        &self,
        request: AgentRunRequest,
        io: Rc<dyn IOStrategy>,
    ) -> LocalFuture<'static, Result<AgentRunResult, AppError>> {
        let scene = self.scene.clone();
        let script = self
            .scripts
            .take(&request.prompt)
            .unwrap_or(Value::Object(Object::new()));
        let mut said = Object::new();
        said.insert("prompt", request.prompt.clone());
        if let Some(mode) = request.worker_mode {
            said.insert("workerMode", mode.as_str());
        }
        if let Some(id) = &request.task_run_id {
            said.insert("taskRunId", id.as_str());
        }
        said.insert("chatId", request.chat_id.as_str());
        if let Some(mode) = request.supervisor_mode {
            said.insert("supervisorMode", mode.as_str());
        }
        if let Some(policy) = request.workspace_policy {
            said.insert("workspacePolicy", policy.as_str());
        }
        if let Some(lease) = &request.workspace_lease {
            said.insert("lease", scene.under(&lease.path()));
        }
        if let Some(retained) = request.workspace_lease_retained {
            said.insert("retained", retained);
        }
        let mode = match self.mode {
            RunnerMode::Worker => "worker",
            _ => "other",
        };
        push(
            &scene.trace,
            vec!["run".into(), mode.into(), clean(&Value::Object(said))],
        );

        let signal = io.external_signal();
        let stopped: Task<bool> = Task::pending();
        if signal.aborted() {
            stopped.settle(true);
        } else {
            let stopped = stopped.clone();
            signal.add_listener(move |_| {
                stopped.settle(true);
                Ok(())
            });
        }
        let work: Task<bool> = start({
            let scene = scene.clone();
            let script = script.clone();
            async move {
                let mut at = 0.0;
                for step in arr(&script, "progress") {
                    sleep(num(step, "at") - at).await;
                    at = num(step, "at");
                    let update = progress_update(opt(step, "update").unwrap());
                    io.on_event(ProgressInput::Update(update)).unwrap();
                }
                for event in arr(&script, "usage") {
                    if let Some(on_usage) = &request.on_usage {
                        on_usage(usage(event));
                    }
                }
                if num(&script, "wait") > 0.0 {
                    sleep(num(&script, "wait")).await;
                }
                if let Some(branch) = opt(&script, "branch").and_then(Value::as_str) {
                    scene.branch(&branch.to_string());
                }
                if flag(&script, "hang") {
                    std::future::pending::<()>().await;
                }
                false
            }
        });
        Box::pin(async move {
            let aborted = if flag(&script, "ignoreAbort") {
                work.await
            } else {
                sb_rt::race(vec![work, stopped]).await.value
            };
            if aborted {
                return Err(AppError::new("This operation was aborted"));
            }
            if let Some(message) = opt(&script, "throws").and_then(Value::as_str) {
                return Err(AppError::new(message.to_string()));
            }
            let answer = opt(&script, "text")
                .and_then(Value::as_str)
                .cloned()
                .unwrap_or_else(|| "done".into());
            Ok(AgentRunResult {
                status: opt(&script, "status")
                    .and_then(Value::as_str)
                    .and_then(|s| TerminalStatus::parse(&s.to_string()))
                    .unwrap_or(TerminalStatus::Completed),
                final_text: answer.clone(),
                final_summary: answer,
                reason: opt(&script, "reason")
                    .and_then(Value::as_str)
                    .map(ToString::to_string),
                provider: "mock".into(),
                model: opt(&script, "model")
                    .and_then(Value::as_str)
                    .map(ToString::to_string),
                catalog_version: "v".into(),
                assignment_version: 0.0,
                workspace_id: None,
                touched_files: strings_of(&script, "touched"),
                tool_trace: arr(&script, "trace")
                    .iter()
                    .map(|t| WorkerToolTrace {
                        tool_name: text(t, "toolName").to_string(),
                        tool_call_id: None,
                        success: flag(t, "success"),
                        summary: text(t, "summary"),
                        timestamp: num(t, "timestamp"),
                        workspace_id: None,
                        args: None,
                    })
                    .collect(),
                verification_results: Vec::new(),
                review_findings: Vec::new(),
                artifacts: Vec::new(),
                usage: None,
                terminal_state: None,
                cancel_reason: None,
            })
        })
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

pub struct Orchestrator {
    /// Present when the scenario scripts an admission.
    pub admitter: Option<Rc<dyn SupervisorAdmitter>>,
}

impl IOrchestrator for Orchestrator {
    fn create_agent_core_port(&self) -> Result<Rc<dyn std::any::Any>, AppError> {
        Err(AppError::new("no port"))
    }
    fn get_agent_core_clock(&self) -> Result<Rc<dyn std::any::Any>, AppError> {
        Err(AppError::new("no clock"))
    }
    fn supervisor_admission(&self) -> Option<Rc<dyn std::any::Any>> {
        self.admitter.clone().map(admission_hook)
    }
}

pub struct Admitter {
    pub scene: Rc<Scene>,
    pub scripts: Scripts,
}

impl SupervisorAdmitter for Admitter {
    fn evaluate_supervisor_admission(
        &self,
        params: SupervisorAdmissionRequest,
    ) -> LocalFuture<'static, Result<SupervisorAdmissionDecision, AppError>> {
        let scene = self.scene.clone();
        let script = self.scripts.take(&params.prompt);
        let mut said = Object::new();
        said.insert("prompt", params.prompt.clone());
        said.insert("chatId", params.chat_id.as_str());
        if let Some(id) = &params.task_run_id {
            said.insert("taskRunId", id.as_str());
        }
        if let Some(tree) = &params.goal_tree {
            said.insert("goalTree", tree.root_id.to_string().as_str());
        }
        if let Some(policy) = params.workspace_policy {
            said.insert("workspacePolicy", policy.as_str());
        }
        if let Some(nodes) = params.node_workspaces {
            said.insert("nodeWorkspaces", nodes.as_str());
        }
        if let Some(lease) = &params.workspace_lease {
            said.insert("lease", scene.under(&lease.path()));
        }
        push(
            &scene.trace,
            vec!["admission".into(), clean(&Value::Object(said))],
        );

        Box::pin(async move {
            let Some(script) = script else {
                return Ok(SupervisorAdmissionDecision::DirectWorker(
                    SupervisorAdmissionReason::LowComplexity,
                ));
            };
            if let Some(message) = opt(&script, "throws").and_then(Value::as_str) {
                return Err(AppError::new(message.to_string()));
            }
            if let Some(reason) = opt(&script, "direct").and_then(Value::as_str) {
                let reason = match reason.to_string().as_str() {
                    "busy" => SupervisorAdmissionReason::Busy,
                    "not_decomposable" => SupervisorAdmissionReason::NotDecomposable,
                    "supervisor_off" => SupervisorAdmissionReason::SupervisorOff,
                    "unavailable" => SupervisorAdmissionReason::Unavailable,
                    "supervisor_error" => SupervisorAdmissionReason::SupervisorError,
                    "multimodal_passthrough" => SupervisorAdmissionReason::MultimodalPassthrough,
                    _ => SupervisorAdmissionReason::LowComplexity,
                };
                return Ok(SupervisorAdmissionDecision::DirectWorker(reason));
            }
            let spec = opt(&script, "supervisor").unwrap();
            if let Some(tree) = opt(spec, "tree")
                && let Some(decomposed) = &params.on_goal_decomposed
            {
                decomposed(goal_tree(tree, scene.start));
            }
            for markdown in arr(spec, "updates") {
                if let Some(report) = &params.report_update
                    && let Some(reporting) = report(markdown.as_str().unwrap().clone())
                {
                    reporting.await?;
                } else {
                    sb_rt::yield_now().await;
                }
            }
            for event in arr(spec, "usage") {
                if let Some(on_usage) = &params.on_usage {
                    let event = usage(event);
                    on_usage(TaskUsageEvent {
                        provider: event.provider,
                        model: event.model,
                        input_tokens: event.input_tokens,
                        output_tokens: event.output_tokens,
                        cache_creation_input_tokens: event.cache_creation_input_tokens,
                        cache_read_input_tokens: event.cache_read_input_tokens,
                    });
                }
            }
            if num(spec, "wait") > 0.0 {
                sleep(num(spec, "wait")).await;
            }
            if let Some(branch) = opt(spec, "branch").and_then(Value::as_str) {
                scene.branch(&branch.to_string());
            }
            let nodes: Vec<NodeResult> = arr(spec, "nodes").iter().map(node).collect();
            Ok(SupervisorAdmissionDecision::Supervisor(SupervisorResult {
                success: flag(spec, "success"),
                partial: flag(spec, "partial"),
                output: text(spec, "output"),
                total_nodes: nodes.len() as f64,
                succeeded: num(spec, "succeeded"),
                failed: num(spec, "failed"),
                blocked: num(spec, "blocked"),
                skipped: num(spec, "skipped"),
                total_cost: 0.0,
                total_duration: 0.0,
                node_results: nodes,
                verification: None,
            }))
        })
    }
}

fn node(n: &Value) -> NodeResult {
    let or = |key: &str, fallback: &str| {
        opt(n, key)
            .and_then(Value::as_str)
            .cloned()
            .unwrap_or_else(|| fallback.into())
    };
    NodeResult {
        node_id: text(n, "id").to_string(),
        status: NodeStatus::parse(&or("status", "ok").to_string()).unwrap(),
        output: or("output", "out"),
        blocked_reason: opt(n, "blockedReason").and_then(Value::as_str).cloned(),
        artifacts: arr(n, "artifacts")
            .iter()
            .map(|a| FileChange {
                path: text(a, "path").to_string(),
                action: FileChangeAction::parse(&text(a, "action").to_string()).unwrap(),
            })
            .collect(),
        tool_results: Vec::<ToolResult>::new(),
        provider: "mock".into(),
        model: or("model", "m1").to_string(),
        cost: 0.0,
        duration: 0.0,
        terminal_key: None,
        infrastructure_fault: None,
    }
}

pub struct Leases {
    pub scene: Rc<Scene>,
    pub setup: Value,
    pub count: Cell<usize>,
}

impl LeaseSource for Leases {
    fn acquire_lease(
        &self,
        request: WorkspaceLeaseRequest,
    ) -> LocalFuture<'static, Result<Rc<dyn WorkspaceLease>, AppError>> {
        let n = self.count.get();
        self.count.set(n + 1);
        let script = arr(&self.setup, "commits")
            .get(n)
            .cloned()
            .unwrap_or(Value::Object(Object::new()));
        let scene = self.scene.clone();
        // A missing workspace has a path of one length on every machine: a result quotes it.
        let path = if flag(&script, "missing") {
            format!("/nonexistent-w8/lease-{n}")
        } else {
            let path = format!("{}/lease-{n}", scene.dir);
            std::fs::create_dir(&path).unwrap();
            path
        };
        let mut said = Object::new();
        if let Some(v) = &request.label {
            said.insert("label", v.as_str());
        }
        if let Some(v) = &request.worker_id {
            said.insert("workerId", v.as_str());
        }
        if request.force_temp_copy {
            said.insert("forceTempCopy", true);
        }
        if let Some(v) = &request.source_root {
            said.insert("sourceRoot", scene.under(v));
        }
        push(
            &scene.trace,
            vec!["acquire".into(), clean(&Value::Object(said))],
        );
        let lease = Rc::new(Lease {
            scene,
            n,
            path,
            script: script.clone(),
            created_at: sb_rt::date_now(),
        });
        Box::pin(async move {
            match opt(&script, "acquireThrows").and_then(Value::as_str) {
                Some(message) => Err(AppError::new(message.to_string())),
                None => Ok(lease as Rc<dyn WorkspaceLease>),
            }
        })
    }

    fn dispose(&self) -> LocalFuture<'static, Result<(), AppError>> {
        push(&self.scene.trace, vec!["dispose".into()]);
        Box::pin(async { Ok(()) })
    }
}

struct Lease {
    scene: Rc<Scene>,
    n: usize,
    path: String,
    script: Value,
    created_at: f64,
}

#[async_trait::async_trait(?Send)]
impl WorkspaceLease for Lease {
    fn id(&self) -> String {
        format!("l{}", self.n)
    }
    fn kind(&self) -> WorkspaceLeaseKind {
        WorkspaceLeaseKind::TempCopy
    }
    fn source_root(&self) -> String {
        self.scene.dir.clone()
    }
    fn lease_root(&self) -> String {
        self.scene.dir.clone()
    }
    fn path(&self) -> String {
        self.path.clone()
    }
    fn label(&self) -> Option<String> {
        None
    }
    fn worker_id(&self) -> Option<String> {
        None
    }
    fn created_at(&self) -> f64 {
        self.created_at
    }
    async fn commit(&self) -> Result<WorkspaceCommitResult, AppError> {
        push(
            &self.scene.trace,
            vec!["commit".into(), (self.n as f64).into()],
        );
        if let Some(message) = opt(&self.script, "commitThrows").and_then(Value::as_str) {
            return Err(AppError::new(message.to_string()));
        }
        if num(&self.script, "wait") > 0.0 {
            sleep(num(&self.script, "wait")).await;
        }
        let result = opt(&self.script, "result").cloned().unwrap_or(Value::Null);
        Ok(WorkspaceCommitResult {
            written: strings_of(&result, "written"),
            conflicts: strings_of(&result, "conflicts"),
            removed: strings_of(&result, "removed"),
            deleted: strings_of(&result, "deleted"),
            failed: strings_of(&result, "failed"),
            quarantined: num_of(&result, "quarantined"),
            conflicts_quarantined_under: opt(&result, "conflictsQuarantinedUnder")
                .and_then(Value::as_str)
                .map(ToString::to_string),
            refused_system_owned: None,
            refused_framework_package: None,
            captures_pruned: None,
            commits_replayed: None,
            change_review: None,
        })
    }
    async fn release(&self) -> Result<(), AppError> {
        push(
            &self.scene.trace,
            vec!["release".into(), (self.n as f64).into()],
        );
        match opt(&self.script, "releaseThrows").and_then(Value::as_str) {
            Some(message) => Err(AppError::new(message.to_string())),
            None => Ok(()),
        }
    }
}

pub struct Wallet {
    pub scene: Rc<Scene>,
    pub exceeded: Cell<bool>,
    pub refuse: Cell<f64>,
    pub can_spend: Cell<bool>,
    pub throws: Cell<bool>,
    pub reserve_throws: Cell<bool>,
    pub reservations: Cell<usize>,
}

impl Wallet {
    pub fn new(scene: Rc<Scene>, setup: &Value) -> Self {
        let wallet = Wallet {
            scene,
            exceeded: Cell::new(false),
            refuse: Cell::new(0.0),
            can_spend: Cell::new(true),
            throws: Cell::new(false),
            reserve_throws: Cell::new(false),
            reservations: Cell::new(0),
        };
        wallet.assign(setup);
        wallet
    }

    /// `Object.assign(walletState, set)`.
    pub fn assign(&self, set: &Value) {
        let bool_of = |key: &str| opt(set, key).and_then(Value::as_bool);
        if let Some(v) = bool_of("exceeded") {
            self.exceeded.set(v);
        }
        if let Some(v) = opt(set, "refuse").and_then(Value::as_number) {
            self.refuse.set(v);
        }
        if let Some(v) = bool_of("canSpend") {
            self.can_spend.set(v);
        }
        if let Some(v) = bool_of("throws") {
            self.throws.set(v);
        }
        if let Some(v) = bool_of("reserveThrows") {
            self.reserve_throws.set(v);
        }
    }

    fn call(&self, name: &str, mut rest: Vec<Value>) {
        rest.insert(0, name.into());
        push(&self.scene.trace, rest);
    }
}

fn or_null(value: Option<&str>) -> Value {
    value.map_or(Value::Null, Into::into)
}

impl RunWallet for Wallet {
    fn reserve_if_affordable(
        &self,
        estimate_usd: f64,
        source: BudgetSource,
        source_id: Option<&str>,
    ) -> Result<Option<String>, AppError> {
        self.call(
            "reserve",
            vec![
                estimate_usd.into(),
                source.as_str().into(),
                or_null(source_id),
            ],
        );
        if self.reserve_throws.get() {
            return Err(AppError::new("wallet unreadable"));
        }
        if self.refuse.get() > 0.0 {
            self.refuse.set(self.refuse.get() - 1.0);
            return Ok(None);
        }
        let n = self.reservations.get();
        self.reservations.set(n + 1);
        Ok(Some(format!("res{n}")))
    }
    fn release(&self, reservation_id: &str) -> Result<(), AppError> {
        self.call("releaseReservation", vec![reservation_id.into()]);
        Ok(())
    }
    fn get_task_reservation_usd(&self) -> Result<f64, AppError> {
        Ok(1.5)
    }
    fn is_global_exceeded(&self, ignore: Option<&str>) -> Result<bool, AppError> {
        self.call("isGlobalExceeded", vec![or_null(ignore)]);
        if self.throws.get() {
            return Err(AppError::new("wallet unreadable"));
        }
        Ok(self.exceeded.get())
    }
    fn can_spend(
        &self,
        estimate_usd: f64,
        source: BudgetSource,
        source_id: Option<&str>,
    ) -> Option<Result<bool, AppError>> {
        self.call(
            "canSpend",
            vec![
                estimate_usd.into(),
                source.as_str().into(),
                or_null(source_id),
            ],
        );
        Some(Ok(self.can_spend.get()))
    }
    fn record_cost(
        &self,
        cost_usd: f64,
        source: BudgetSource,
        metadata: &CostMetadata,
    ) -> Result<(), AppError> {
        let mut said = Object::new();
        let texts = [
            ("model", &metadata.model),
            ("triggerName", &metadata.trigger_name),
            ("agentId", &metadata.agent_id),
            ("reservationId", &metadata.reservation_id),
            ("taskId", &metadata.task_id),
            ("campaignId", &metadata.campaign_id),
        ];
        for (key, value) in texts {
            if let Some(value) = value {
                said.insert(key, value.as_str());
            }
        }
        if let Some(v) = metadata.tokens_in {
            said.insert("tokensIn", v);
        }
        if let Some(v) = metadata.tokens_out {
            said.insert("tokensOut", v);
        }
        self.call(
            "recordCost",
            vec![
                cost_usd.into(),
                source.as_str().into(),
                clean(&Value::Object(said)),
            ],
        );
        Ok(())
    }
}

pub struct Monitor {
    pub scene: Rc<Scene>,
}

impl Monitor {
    fn call(&self, name: &str, args: Vec<Value>) -> Result<(), AppError> {
        let mut entry: Vec<Value> = vec![name.into()];
        entry.extend(args);
        push(&self.scene.trace, entry);
        Ok(())
    }
}

fn flag_or_null(value: Option<bool>) -> Value {
    value.map_or(Value::Null, Into::into)
}

impl MonitorSink for Monitor {
    fn request_start(
        &self,
        scope: String,
        message: String,
        _: Option<String>,
    ) -> Result<(), AppError> {
        self.call(
            "requestStart",
            vec![scope.as_str().into(), message.as_str().into()],
        )
    }
    fn join_episode(
        &self,
        scope: String,
        message: String,
        monitor: Option<String>,
    ) -> Result<(), AppError> {
        self.call(
            "joinEpisode",
            vec![
                scope.as_str().into(),
                message.as_str().into(),
                or_null(monitor.as_deref()),
            ],
        )
    }
    fn goal_decomposed(
        &self,
        scope: String,
        tree: GoalTree,
        monitor: Option<String>,
    ) -> Result<(), AppError> {
        self.call(
            "goalDecomposed",
            vec![
                scope.as_str().into(),
                tree.root_id.to_string().as_str().into(),
                or_null(monitor.as_deref()),
            ],
        )
    }
    fn goal_restructured(&self, _: String, _: GoalTree, _: Option<String>) -> Result<(), AppError> {
        self.call("goalRestructured", Vec::new())
    }
    fn request_end(
        &self,
        scope: String,
        failed: Option<bool>,
        _: Option<String>,
    ) -> Result<(), AppError> {
        self.call(
            "requestEnd",
            vec![scope.as_str().into(), flag_or_null(failed)],
        )
    }
    fn join_episode_end(
        &self,
        scope: String,
        failed: Option<bool>,
        monitor: Option<String>,
    ) -> Result<(), AppError> {
        self.call(
            "joinEpisodeEnd",
            vec![
                scope.as_str().into(),
                flag_or_null(failed),
                or_null(monitor.as_deref()),
            ],
        )
    }
    fn step_batch(
        &self,
        _: String,
        _: f64,
        _: String,
        _: Option<String>,
        _: Option<bool>,
    ) -> Result<(), AppError> {
        self.call("stepBatch", Vec::new())
    }
}
