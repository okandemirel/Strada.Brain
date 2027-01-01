//! `src/tasks/background-executor.lost-node-workspace.test.ts`: a supervisor node whose own
//! worktree vanished, through the real orchestrator, the real runner, the real executor and the
//! real node bridge. Only the provider, the tool and the channel are stand-ins.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Mutex, PoisonError};

use sb_agent::agents::orchestrator::{Orchestrator, OrchestratorOptions};
use sb_app::core::bootstrap::node_bridge::{
    BridgeOrchestrator, NodeBridgeParams, create_supervisor_execute_node_bridge,
};
use sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_contracts::agents::multi::workspace_lease_manager::{WorkspaceLease, WorkspaceLeaseKind};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, TokenUsage, ToolCall,
    ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::agents::supervisor::supervisor_types::{NodeWorkspaces, WorkerExecutionEnvelope};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult, ToolResultMetadata,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::goals::types::{GoalNode, GoalStatus};
use sb_contracts::supervisor::supervisor_types::{NodeResult, NodeStatus, SupervisorContext};
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::engine::synthesis::EngineProviderManager;
use sb_goals::supervisor::supervisor_types::{
    CapabilityProfile, CapabilitySource, Preference, TaggedGoalNode,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_providers::agents::providers::selection::model_selector::{ActiveInfo, PickedProviders};
use sb_replay::TempDir;
use sb_rt::AbortController;
use sb_tasks::tasks::background_executor::{
    BackgroundExecutor, BackgroundExecutorOptions, ExecutorTasks, LeaseSource,
};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::RoutingProviders;
use sb_workspace::agents::multi::workspace_lease_manager::{
    WorkspaceLeaseManager, WorkspaceLeaseManagerOptions, WorkspaceLeaseRequest,
};

const WRITTEN: &str = "Assets/LevelSelect.cs";
const REAPING: &str = "Reaping run whose workspace vanished";

/// The model: a plan, one call of `edit_file`, and then what `after` does.
struct Model {
    calls: Cell<usize>,
    after: Box<dyn Fn() -> Result<ProviderResponse, AppError>>,
}

fn answer(text: &str) -> ProviderResponse {
    ProviderResponse {
        text: text.into(),
        tool_calls: Vec::new(),
        stop_reason: StopReason::EndTurn,
        usage: Some(TokenUsage {
            input_tokens: 5.0,
            output_tokens: 5.0,
            total_tokens: 10.0,
            ..TokenUsage::default()
        }),
        served_by: None,
        meta: None,
        auxiliary_usage: None,
    }
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Model {
    fn name(&self) -> String {
        "mock".to_owned()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            max_tokens: 4096.0,
            streaming: false,
            structured_streaming: false,
            tool_calling: true,
            vision: false,
            system_prompt: true,
            ..ProviderCapabilities::default()
        }
    }
    async fn chat(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.calls.set(self.calls.get() + 1);
        match self.calls.get() {
            1 => Ok(answer("the plan")),
            2 => {
                let mut input = Object::new();
                input.insert("path", Value::from(WRITTEN));
                Ok(ProviderResponse {
                    tool_calls: vec![ToolCall {
                        id: "tc-1".into(),
                        name: "edit_file".into(),
                        input: Value::Object(input),
                        provider_metadata: None,
                    }],
                    stop_reason: StopReason::ToolUse,
                    ..answer("")
                })
            }
            _ => (self.after)(),
        }
    }
}

struct Providers(Rc<Model>);

impl PickedProviders for Providers {
    fn get_active_info(&self, _: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(Some(ActiveInfo {
            provider_name: Some("mock".to_owned()),
            model: Some("mock-model".to_owned()),
            selection_mode: None,
        }))
    }
}

impl EngineProviderManager for Providers {}

impl RoutingProviders for Providers {
    fn get_provider(&self, _: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        Ok(self.0.clone())
    }
    fn get_provider_by_name(
        &self,
        _: &str,
        _: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(Some(self.0.clone()))
    }
}

/// `edit_file`: counts its calls, and writes into the lease where a case asks for it.
struct EditFile {
    runs: Rc<Cell<usize>>,
    write_into: Rc<RefCell<Option<String>>>,
}

#[async_trait::async_trait(?Send)]
impl IToolBase for EditFile {
    fn name(&self) -> String {
        "edit_file".to_owned()
    }
    fn description(&self) -> String {
        "Mock edit_file".to_owned()
    }
    fn input_schema(&self) -> Object {
        let mut schema = Object::new();
        schema.insert("type", Value::from("object"));
        schema.insert("properties", Value::Object(Object::new()));
        schema
    }
    async fn execute(&self, _: Object, _: ToolContext) -> Result<ToolExecutionResult, AppError> {
        self.runs.set(self.runs.get() + 1);
        if let Some(lease) = self.write_into.borrow().as_deref() {
            std::fs::write(format!("{lease}/{WRITTEN}"), "class LevelSelect {}").unwrap();
        }
        let mut extra = Object::new();
        extra.insert("touchedFiles", Value::Array(vec![Value::from(WRITTEN)]));
        Ok(ToolExecutionResult {
            content: "edit_file result".into(),
            metadata: Some(ToolResultMetadata {
                execution_time_ms: None,
                items_affected: None,
                files_affected: None,
                extra,
            }),
            ..ToolExecutionResult::default()
        })
    }
}

impl ITool for EditFile {}

struct Quiet;

#[async_trait::async_trait(?Send)]
impl IChannelSender for Quiet {
    async fn send_text(&self, _: &str, _: &JsString) -> Result<(), AppError> {
        Ok(())
    }
    async fn send_markdown(
        &self,
        _: &str,
        _: &JsString,
        _: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        Ok(())
    }
}

impl Channel for Quiet {}

/// The task manager of the case: nothing is known to it, and it counts the failures.
#[derive(Default)]
struct Tasks {
    failed: Cell<usize>,
}

impl ExecutorTasks for Tasks {
    fn update_status(&self, _: &str, _: TaskStatus) -> Result<(), AppError> {
        Ok(())
    }
    fn complete(&self, _: &str, _: &JsString) -> Result<(), AppError> {
        Ok(())
    }
    fn fail(&self, _: &str, _: &JsString) -> Result<(), AppError> {
        self.failed.set(self.failed.get() + 1);
        Ok(())
    }
    fn block(&self, _: &str, _: &JsString) -> Result<(), AppError> {
        Ok(())
    }
    fn append_task_notice(&self, _: &str, _: &JsString) -> Result<(), AppError> {
        Ok(())
    }
    fn retry_goal_root(&self, _: &str) -> Result<Option<Task>, AppError> {
        Ok(None)
    }
    fn replan_goal_root(&self, _: &str, _: &[JsString]) -> Result<Option<Task>, AppError> {
        Ok(None)
    }
    fn retry_task(&self, _: &str) -> Result<Option<Task>, AppError> {
        Ok(None)
    }
    fn list_tasks(&self, _: &str, _: f64) -> Result<Vec<Task>, AppError> {
        Ok(Vec::new())
    }
    fn get_status(&self, _: &str) -> Result<Option<Task>, AppError> {
        Ok(None)
    }
}

/// The lease of the first case: a given folder whose commit publishes nothing and says nothing.
struct EmptyLease(String);

#[async_trait::async_trait(?Send)]
impl WorkspaceLease for EmptyLease {
    fn id(&self) -> String {
        "lease-node".to_owned()
    }
    fn kind(&self) -> WorkspaceLeaseKind {
        WorkspaceLeaseKind::TempCopy
    }
    fn source_root(&self) -> String {
        self.0.clone()
    }
    fn lease_root(&self) -> String {
        self.0.clone()
    }
    fn path(&self) -> String {
        self.0.clone()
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
        Ok(WorkspaceCommitResult {
            written: Vec::new(),
            conflicts: Vec::new(),
            refused_system_owned: None,
            refused_framework_package: None,
            removed: Vec::new(),
            deleted: Vec::new(),
            failed: Vec::new(),
            conflicts_quarantined_under: None,
            quarantined: 0.0,
            captures_pruned: None,
            commits_replayed: None,
            change_review: None,
        })
    }
    async fn release(&self) -> Result<(), AppError> {
        Ok(())
    }
}

struct OneLease(String);

impl LeaseSource for OneLease {
    fn acquire_lease(
        &self,
        _: WorkspaceLeaseRequest,
    ) -> LocalFuture<'static, Result<Rc<dyn WorkspaceLease>, AppError>> {
        let lease: Rc<dyn WorkspaceLease> = Rc::new(EmptyLease(self.0.clone()));
        Box::pin(std::future::ready(Ok(lease)))
    }
    fn dispose(&self) -> LocalFuture<'static, Result<(), AppError>> {
        Box::pin(std::future::ready(Ok(())))
    }
}

/// The real lease manager, which says where each lease it gives is.
struct Telling {
    leases: Rc<WorkspaceLeaseManager>,
    path: Rc<RefCell<Option<String>>>,
}

impl LeaseSource for Telling {
    fn acquire_lease(
        &self,
        request: WorkspaceLeaseRequest,
    ) -> LocalFuture<'static, Result<Rc<dyn WorkspaceLease>, AppError>> {
        let acquired = LeaseSource::acquire_lease(self.leases.as_ref(), request);
        let path = self.path.clone();
        Box::pin(async move {
            let lease = acquired.await?;
            *path.borrow_mut() = Some(lease.path());
            Ok(lease)
        })
    }
    fn dispose(&self) -> LocalFuture<'static, Result<(), AppError>> {
        LeaseSource::dispose(self.leases.as_ref())
    }
}

struct Engine {
    executor: BackgroundExecutor,
    orchestrator: Rc<Orchestrator>,
    tasks: Rc<Tasks>,
}

fn engine(model: Rc<Model>, tool: EditFile, project: &str, leases: Rc<dyn LeaseSource>) -> Engine {
    let health = ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
    let tools: Vec<Rc<dyn ITool>> = vec![Rc::new(tool)];
    let mut options = OrchestratorOptions::new(
        Rc::new(Providers(model)),
        tools,
        Rc::new(Quiet),
        project.to_owned(),
        health.clone(),
    );
    options.read_only = false;
    options.require_confirmation = false;
    let orchestrator = Orchestrator::new(options).unwrap();
    let mut options = BackgroundExecutorOptions::new(orchestrator.handle(), health);
    options.workspace_lease_manager = Some(leases);
    let executor = BackgroundExecutor::new(options);
    let tasks = Rc::new(Tasks::default());
    executor.set_task_manager(tasks.clone());
    Engine {
        executor,
        orchestrator,
        tasks,
    }
}

/// The node as the supervisor dispatches it, in its own worktree.
async fn dispatch(engine: &Engine, id: &str, chat: &str, run: &str) -> (NodeResult, bool) {
    let bridge = create_supervisor_execute_node_bridge(NodeBridgeParams {
        background_executor: Rc::new(Rc::new(engine.executor.clone())),
        orchestrator: Rc::new(engine.orchestrator.clone()),
        workspace_bus: None,
        default_channel_type: None,
    });
    let node = TaggedGoalNode {
        node: GoalNode {
            id: id.to_owned(),
            parent_id: None,
            task: "Build the level select screen".into(),
            depends_on: Vec::new(),
            depth: 1.0,
            status: GoalStatus::Pending,
            result: None,
            error: None,
            created_at: 0.0,
            updated_at: 0.0,
            started_at: None,
            completed_at: None,
            retry_count: None,
            redecomposition_count: None,
            review_status: None,
            review_iterations: None,
        },
        capability_profile: CapabilityProfile {
            primary: Vec::new(),
            preference: Preference::Quality,
            confidence: 1.0,
            source: CapabilitySource::Heuristic,
        },
        time_budget_notice: None,
        assigned_provider: None,
        assigned_model: None,
    };
    let context = SupervisorContext {
        envelope: WorkerExecutionEnvelope {
            chat_id: chat.to_owned(),
            task_run_id: Some(run.to_owned()),
            node_workspaces: Some(NodeWorkspaces::PerNode),
            ..WorkerExecutionEnvelope::default()
        },
        ..SupervisorContext::default()
    };
    let supervisor = AbortController::new();
    let result = bridge(node, context, supervisor.signal().clone())
        .await
        .unwrap();
    (result, supervisor.signal().aborted())
}

fn reaping_lines() -> usize {
    sb_log::get_log_ring_buffer()
        .iter()
        .filter(|entry| entry.message == REAPING)
        .count()
}

fn run(work: impl Future<Output = ()> + 'static) {
    // One case at a time: both count lines in the process's one log.
    static ONE_CASE: Mutex<()> = Mutex::new(());
    let _one = ONE_CASE.lock().unwrap_or_else(PoisonError::into_inner);
    let logs = TempDir::new().unwrap();
    sb_log::logger::create_logger("warn", &format!("{}/log", logs.path())).unwrap();
    sb_rt::run(work).unwrap();
}

#[test]
fn reports_the_node_failed_with_the_reap_reason_not_ok_with_artifacts_that_never_landed() {
    run(async {
        let lease = TempDir::new().unwrap();
        let at = lease.path();
        let runs: Rc<Cell<usize>> = Rc::default();
        let reaper: Rc<RefCell<Option<BackgroundExecutor>>> = Rc::default();
        let (gone, reap) = (at.clone(), reaper.clone());
        // The node's worktree is deleted under it and the reaper's tick finds it gone mid-call;
        // the provider then rejects on its tripped signal.
        let model = Rc::new(Model {
            calls: Cell::new(0),
            after: Box::new(move || {
                let _ = std::fs::remove_dir_all(&gone);
                reap.borrow()
                    .as_ref()
                    .unwrap()
                    .reap_lost_workspaces_for_tests()?;
                Err(AppError::new("This operation was aborted"))
            }),
        });
        let engine = engine(
            model.clone(),
            EditFile {
                runs: runs.clone(),
                write_into: Rc::default(),
            },
            "/tmp/test-project",
            Rc::new(OneLease(at)),
        );
        *reaper.borrow_mut() = Some(engine.executor.clone());

        let before = reaping_lines();
        let (node, supervisor_aborted) = dispatch(&engine, "node_y", "chat-node", "task_x").await;

        // Premise: the run really reached the reap: the node wrote, then lost its worktree.
        assert_eq!(runs.get(), 1);
        assert!(model.calls.get() >= 3, "{}", model.calls.get());
        assert!(reaping_lines() > before);
        assert_eq!(node.status, NodeStatus::Failed);
        let output = node.output.to_string_lossy();
        assert!(output.contains("workspace directory is gone"), "{output}");
        // The node is stopped, not its supervisor, and no task row is failed.
        assert!(!supervisor_aborted);
        assert_eq!(engine.tasks.failed.get(), 0);
        reaper.borrow_mut().take();
        engine.executor.shutdown().await.unwrap();
    });
}

#[test]
fn fails_the_node_when_its_workspace_is_gone_at_commit_with_no_reap_having_happened() {
    run(async {
        let project = TempDir::new().unwrap();
        let lease_root = TempDir::new().unwrap();
        let root = sb_log::node_fs::canonicalize(project.path())
            .unwrap()
            .to_string_lossy()
            .into_owned();
        std::fs::create_dir_all(format!("{root}/Assets")).unwrap();
        std::fs::write(
            format!("{root}/Assets/Greenhouse.cs"),
            "class Greenhouse {{}}",
        )
        .unwrap();
        let path: Rc<RefCell<Option<String>>> = Rc::default();
        let runs: Rc<Cell<usize>> = Rc::default();
        let gone = path.clone();
        // The worktree goes away during the summary turn; nobody reaps it.
        let model = Rc::new(Model {
            calls: Cell::new(0),
            after: Box::new(move || {
                let _ = std::fs::remove_dir_all(gone.borrow().as_deref().unwrap());
                Ok(answer("Level select screen is built."))
            }),
        });
        let leases = Rc::new(
            WorkspaceLeaseManager::new(WorkspaceLeaseManagerOptions {
                project_root: root.clone(),
                lease_root: Some(lease_root.path()),
                prefer_git_worktree: Some(false),
                command_runner: None,
                worktree_timeout_ms: None,
                submodule_timeout_ms: None,
                additional_excludes: None,
                project_lock_timeout_ms: None,
                code_index: None,
            })
            .unwrap(),
        );
        let engine = engine(
            model,
            EditFile {
                runs: runs.clone(),
                write_into: path.clone(),
            },
            &root,
            Rc::new(Telling {
                leases: leases.clone(),
                path: path.clone(),
            }),
        );

        let before = reaping_lines();
        let (node, _) = dispatch(&engine, "node_z", "chat-node-z", "task_z").await;

        // Premise: the node wrote into its worktree, then lost it, and no reap ran.
        assert_eq!(runs.get(), 1);
        assert_eq!(reaping_lines(), before);
        assert_eq!(node.status, NodeStatus::Failed);
        let output = node.output.to_string_lossy();
        assert!(output.contains("no longer exists"), "{output}");
        engine.executor.shutdown().await.unwrap();
        LeaseSource::dispose(leases.as_ref()).await.unwrap();
    });
}
