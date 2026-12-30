//! One delegation attempt: the sub-agent's orchestrator, its lease, its run and every way the
//! run can end.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_agent::agents::orchestrator::{
    EngineShell, FrameworkKnowledge, Orchestrator, OrchestratorOptions,
};
use sb_budget::budget::unified_budget_manager::UnifiedBudgetManager;
use sb_contracts::agent_core::control::budget::{Budget, ChildBudget};
use sb_contracts::agents::multi::delegation::delegation_types::{
    DelegationCompletedEvent, DelegationFailedEvent, DelegationRequest, DelegationResult,
    DelegationResultMetadata, DelegationStartedEvent, DelegationTypeConfig, ModelTier,
};
use sb_contracts::agents::multi::workspace_lease_manager::WorkspaceLease;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::agents::supervisor::supervisor_types::{
    WorkerRunResult, WorkerRunStatus, WorkerUsageEvent,
};
use sb_contracts::channels::channel_messages_interface::{ChannelType, IncomingMessage};
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::tasks::types::TaskUsageEvent;
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::runner::agent_runner::{AgentRunner, to_worker_run_result};
use sb_engine::agent_core::runner::runner_factory::select_agent_runner;
use sb_js::JsString;
use sb_js::number::number_to_string;
use sb_kernel::agent_core::engine::instinct_scope::InstinctOwner;
use sb_kernel::agent_core::runner::agent_runner::{AgentRunRequest, IOStrategy, RunnerMode};
use sb_rt::common::asking_a_person::start_deadline;
use sb_rt::{
    AbortController, AbortReason, AbortSignal, Task, date_now, race, set_timeout, start, yield_now,
};
use sb_values::common::cost_model::CacheableTokenUsage;
use sb_workspace::agents::multi::workspace_lease_manager::{
    WorkspaceLeaseManager, WorkspaceLeaseRequest,
};

use super::billing::Billing;
use super::lease_publication::{Publication, describe_commit_shortfall};
use super::sub_agent_providers::SubAgentProviders;
use super::supervisor::DelegationManager;
use crate::agents::multi::delegation::capture_channel::CaptureChannel;
use crate::agents::multi::delegation::delegation_brief::delegation_brief;
use crate::agents::multi::delegation::delegation_log::{DelegationCompletion, DelegationStart};
use crate::agents::providers::selection::delegation_model_choice::{
    DelegationChoiceRequest, RunModel, delegation_model_choice,
};

/// How long an aborted run is given to stop writing before its lease is committed.
pub const DELEGATION_ABORT_GRACE_MS: f64 = 90_000.0;

/// What the manager uses of the sub-agent's orchestrator.
pub trait DelegateOrchestrator {
    fn set_unified_budget_manager(&self, manager: Rc<UnifiedBudgetManager>);
    fn seed_user_authorized_paths(&self, chat_id: &str, paths: &[String]);
    fn set_framework_prompt_generator(
        &self,
        generator: Rc<dyn FrameworkKnowledge>,
    ) -> Result<(), AppError>;
    /// `selectAgentRunner(orchestrator.createAgentCorePort(), mode)`.
    fn select_runner(&self, mode: RunnerMode) -> Result<Rc<dyn AgentRunner>, AppError>;
    fn dispose(&self) -> LocalFuture<'static, ()>;
}

impl DelegateOrchestrator for Rc<Orchestrator> {
    fn set_unified_budget_manager(&self, manager: Rc<UnifiedBudgetManager>) {
        Orchestrator::set_unified_budget_manager(self, manager);
    }
    fn seed_user_authorized_paths(&self, chat_id: &str, paths: &[String]) {
        Orchestrator::seed_user_authorized_paths(self, chat_id, paths);
    }
    fn set_framework_prompt_generator(
        &self,
        generator: Rc<dyn FrameworkKnowledge>,
    ) -> Result<(), AppError> {
        Orchestrator::set_framework_prompt_generator(self, generator)
            .map_err(|e| e.into_app_error())
    }
    fn select_runner(&self, mode: RunnerMode) -> Result<Rc<dyn AgentRunner>, AppError> {
        select_agent_runner(&EngineShell(self.clone()), mode)
    }
    fn dispose(&self) -> LocalFuture<'static, ()> {
        let settled = Orchestrator::dispose(self);
        Box::pin(async move { settled.await })
    }
}

/// `new Orchestrator(..)`.
pub type OrchestratorFactory =
    Rc<dyn Fn(OrchestratorOptions) -> Result<Rc<dyn DelegateOrchestrator>, AppError>>;

/// The factory of the product.
pub fn orchestrator_factory() -> OrchestratorFactory {
    Rc::new(|options| {
        let orchestrator = Orchestrator::new(options).map_err(|e| e.into_app_error())?;
        Ok(Rc::new(orchestrator) as Rc<dyn DelegateOrchestrator>)
    })
}

/// What the manager uses of a `WorkspaceLeaseManager`.
pub trait LeaseSource {
    fn acquire_lease(
        &self,
        request: WorkspaceLeaseRequest,
    ) -> LocalFuture<'static, Result<Rc<dyn WorkspaceLease>, AppError>>;
    fn dispose(&self) -> LocalFuture<'static, ()>;
}

impl LeaseSource for WorkspaceLeaseManager {
    fn acquire_lease(
        &self,
        request: WorkspaceLeaseRequest,
    ) -> LocalFuture<'static, Result<Rc<dyn WorkspaceLease>, AppError>> {
        let lease = WorkspaceLeaseManager::acquire_lease(self, request);
        Box::pin(async move {
            lease.await.map_err(|error| {
                let mut thrown = AppError::new(error.to_string());
                thrown.name = error.name();
                thrown
            })
        })
    }
    fn dispose(&self) -> LocalFuture<'static, ()> {
        Box::pin(WorkspaceLeaseManager::dispose(self))
    }
}

pub(super) struct ActiveDelegation {
    pub abort: AbortController,
    pub log_id: f64,
    pub parent_agent_id: String,
    pub r#type: String,
    pub started_at: f64,
    /// Set by `cancel`, so that the run does not write `timeout` over `cancelled`.
    pub cancelled: Cell<bool>,
    /// Settles once the run, its lease commit included, has wound down.
    pub settled: Task<()>,
}

/// What one attempt of an escalation is given.
#[derive(Clone)]
pub(super) struct Attempt {
    pub type_config: DelegationTypeConfig,
    pub tier: ModelTier,
    pub escalated_from: Option<ModelTier>,
    pub reservation_id: Option<String>,
    pub run_budget: Option<Rc<dyn Budget>>,
}

/// The `try` block's state that its `catch` and `finally` read too.
struct Run {
    sub_agent_id: String,
    delegate_chat_id: String,
    start_time: f64,
    attempt: Attempt,
    request: DelegationRequest,
    /// The caller's own work tree, when it runs on one that is not the project root.
    caller_tree: Option<String>,
    providers: Rc<sb_providers::agents::providers::provider_manager::ProviderManager>,
    engine_providers: Rc<SubAgentProviders>,
    runs: RunModel,
    chosen: Option<RunModel>,
    tools: Vec<Rc<dyn sb_contracts::agents::tools::tool_interface::ITool>>,
    abort: AbortController,
    log_id: f64,
    billing: Rc<Billing>,
    active: Rc<ActiveDelegation>,
    publication: Rc<Publication>,
    capture: Rc<CaptureChannel>,
    orchestrator: RefCell<Option<Rc<dyn DelegateOrchestrator>>>,
}

impl Run {
    fn elapsed(&self) -> f64 {
        date_now() - self.start_time
    }

    fn cancelled_or_timed_out(&self) -> AppError {
        let kind = &self.request.r#type;
        AppError::new(if self.active.cancelled.get() {
            format!("Delegation {kind} cancelled with its calling run")
        } else {
            format!(
                "Delegation {kind} timed out after {}ms",
                number_to_string(self.attempt.type_config.timeout_ms)
            )
        })
    }
}

fn random_bytes() -> [u8; 16] {
    let mut bytes = [0_u8; 16];
    // Without a random source Node does not start.
    #[allow(clippy::expect_used)]
    getrandom::fill(&mut bytes).expect("the system gives no random bytes");
    bytes
}

/// The runner's view of the caller: it delivers nothing and observes nothing.
struct SilentIo(AbortSignal);

impl IOStrategy for SilentIo {
    fn mode(&self) -> RunnerMode {
        RunnerMode::SupervisorNode
    }
    fn on_event(
        &self,
        _event: sb_contracts::agent_core::events::agent_event::ProgressInput,
    ) -> Result<(), sb_rt::Thrown> {
        Ok(())
    }
    fn deliver_final(
        &self,
        _text: &JsString,
        _state: &sb_contracts::agents::agent_state::AgentState,
    ) -> Result<(), sb_rt::Thrown> {
        Ok(())
    }
    fn external_signal(&self) -> AbortSignal {
        self.0.clone()
    }
}

/// The sub-agent's own provider, in the trait object the orchestrator takes.
fn engine_manager(
    providers: &Rc<SubAgentProviders>,
) -> Rc<dyn sb_engine::agent_core::engine::synthesis::EngineProviderManager> {
    providers.clone()
}

/// The caller's own checkout: its `projectPath` when that differs from the real root. Written
/// and real paths are compared, so a symlinked root does not read as another tree.
fn caller_work_tree(
    project_path: &str,
    context: &sb_contracts::agents::tools::tool_core_interface::ToolContext,
) -> Option<String> {
    let tree = context.project_path.as_str();
    let root = context
        .source_project_path
        .as_deref()
        .unwrap_or(project_path);
    let resolve = |path: &str| {
        sb_js::path::resolve(&[path], || {
            std::env::current_dir()
                .map(|d| d.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
    };
    if tree.is_empty() || root.is_empty() || resolve(tree) == resolve(root) {
        return None;
    }
    // A path the file system cannot resolve keeps the lexical verdict.
    if let (Ok(a), Ok(b)) = (std::fs::canonicalize(tree), std::fs::canonicalize(root))
        && a == b
    {
        return None;
    }
    Some(tree.to_owned())
}

impl DelegationManager {
    pub(super) async fn execute_single_delegation(
        self: Rc<Self>,
        request: DelegationRequest,
        attempt: Attempt,
    ) -> Result<DelegationResult, AppError> {
        let (run, deadline, parent_listener) = self.open_run(request, attempt)?;

        let outcome = match self.attempt_run(&run, &deadline).await {
            Ok(result) => Ok(result),
            Err(error) => Err(self.record_failure(&run, error)),
        };

        // `finally`
        deadline.clear();
        if let Some((signal, id)) = parent_listener {
            signal.remove_listener(id);
        }
        // Also on abort and error: the files the run wrote have no home outside this lease.
        start(
            run.publication
                .clone()
                .commit_workspace(run.sub_agent_id.clone()),
        )
        .await;
        run.publication.release_or_keep(&run.sub_agent_id).await;
        if let Some(store) = &self.opts.authorized_paths_store {
            store.borrow_mut().remove(&run.delegate_chat_id);
        }
        let orchestrator = run.orchestrator.borrow().clone();
        match orchestrator {
            Some(orchestrator) => orchestrator.dispose().await,
            None => yield_now().await,
        }
        // Flush this delegation's provider preferences and give up the database.
        run.providers.shutdown();
        self.cleanup(&run.sub_agent_id);
        run.active.settled.settle(());
        outcome
    }

    /// Everything before the `try`: a throw here leaves no log row.
    #[allow(clippy::type_complexity)]
    fn open_run(
        self: &Rc<Self>,
        request: DelegationRequest,
        attempt: Attempt,
    ) -> Result<
        (
            Rc<Run>,
            Rc<sb_rt::common::asking_a_person::Deadline>,
            Option<(AbortSignal, u64)>,
        ),
        AppError,
    > {
        let sub_agent_id = sb_js::uuid_v4(random_bytes());
        let delegate_chat_id = format!("delegation-{sub_agent_id}");
        let start_time = date_now();
        let tier = attempt.tier;

        let resolved = self.resolve_delegation_provider_config(tier, &attempt.type_config)?;
        let provider: Rc<dyn IAIProvider> = self.create_delegation_provider(&resolved)?;
        let providers = self.build_sub_agent_provider_manager(provider, &resolved.name)?;
        let engine_providers = Rc::new(SubAgentProviders(providers.clone()));
        let choice = delegation_model_choice(
            &*engine_providers,
            Some(&self.opts.tier_router),
            &DelegationChoiceRequest {
                run: &sub_agent_id,
                chat_id: &delegate_chat_id,
                spec: RunModel {
                    name: resolved.name.clone(),
                    model: resolved.model,
                },
                tier,
                r#type: &attempt.type_config.name,
                task: &request.task,
                escalated_from: attempt.escalated_from,
            },
            &self.opts.env,
        )?;
        let tools = self.build_sub_agent_tools();

        let abort = AbortController::new();
        let deadline = {
            let abort = abort.clone();
            // Time the sub-agent's tools spend waiting for a person is not counted.
            Rc::new(start_deadline(attempt.type_config.timeout_ms, move || {
                abort.abort(AbortReason::Aborted)
            }))
        };
        let log_id = self.opts.delegation_log.start(&DelegationStart {
            parent_agent_id: request.parent_agent_id.clone(),
            sub_agent_id: sub_agent_id.clone(),
            r#type: request.r#type.clone(),
            model: choice.runs.model.clone(),
            tier: tier.as_str().to_owned(),
            depth: request.depth,
        })?;
        let active = Rc::new(ActiveDelegation {
            abort: abort.clone(),
            log_id,
            parent_agent_id: request.parent_agent_id.clone(),
            r#type: request.r#type.clone(),
            started_at: start_time,
            cancelled: Cell::new(false),
            settled: Task::pending(),
        });
        self.active
            .borrow_mut()
            .insert(sub_agent_id.clone(), active.clone());

        // The calling run's cancel reaches the sub-agent, and writes its row once.
        let mut parent_listener = None;
        if let Some(signal) = request.tool_context.signal.clone() {
            let on_parent_abort = {
                let manager = self.clone();
                let abort = abort.clone();
                let active = active.clone();
                Rc::new(move || -> Result<(), sb_rt::Thrown> {
                    if abort.signal().aborted() {
                        return Ok(());
                    }
                    active.cancelled.set(true);
                    let cancelled = manager.opts.delegation_log.cancel(log_id);
                    cancelled.map_err(|e| sb_rt::Thrown(e.message))?;
                    abort.abort(AbortReason::Aborted);
                    Ok(())
                })
            };
            let listener = on_parent_abort.clone();
            let id = signal.add_listener(move |_| listener());
            parent_listener = Some((signal.clone(), id));
            if signal.aborted() {
                on_parent_abort().map_err(|thrown| AppError::new(thrown.0))?;
            }
        }

        self.opts
            .event_bus
            .emit(&LearningEvent::DelegationStarted(DelegationStartedEvent {
                parent_agent_id: request.parent_agent_id.clone(),
                sub_agent_id: sub_agent_id.clone(),
                r#type: request.r#type.clone(),
                tier,
                model: choice.runs.model.clone(),
                depth: request.depth,
                mode: request.mode,
                timestamp: start_time,
            }));

        let billing = Rc::new(Billing {
            tracker: self.opts.budget_tracker.clone(),
            parent_agent_id: request.parent_agent_id.clone(),
            reservation_id: attempt.reservation_id.clone(),
            sub_agent_id: sub_agent_id.clone(),
            tier,
            model: choice.runs.model.clone(),
            usage_events: Cell::new(0),
            measured_cost_usd: Cell::new(0.0),
        });
        let caller_tree = caller_work_tree(&self.opts.project_path, &request.tool_context);

        Ok((
            Rc::new(Run {
                sub_agent_id,
                delegate_chat_id,
                start_time,
                attempt,
                request,
                caller_tree,
                providers,
                engine_providers,
                runs: choice.runs,
                chosen: choice.chosen,
                tools,
                abort,
                log_id,
                billing,
                active,
                publication: Rc::default(),
                capture: Rc::default(),
                orchestrator: RefCell::default(),
            }),
            deadline,
            parent_listener,
        ))
    }

    /// The parent's tools without the delegation tools: a sub-agent does not delegate.
    fn build_sub_agent_tools(
        &self,
    ) -> Vec<Rc<dyn sb_contracts::agents::tools::tool_interface::ITool>> {
        self.opts
            .parent_tools
            .iter()
            .filter(|tool| {
                let name = tool.name();
                !name.starts_with("delegate_") && !name.starts_with("swarm_")
            })
            .cloned()
            .collect()
    }

    fn orchestrator_options(&self, run: &Rc<Run>) -> Result<OrchestratorOptions, AppError> {
        let request = &run.request;
        let opts = &self.opts;
        let lease_path = run.publication.lease().map(|lease| lease.path());
        let mut o = OrchestratorOptions::new(
            engine_manager(&run.engine_providers),
            run.tools.clone(),
            run.capture.clone(),
            lease_path
                .or_else(|| run.caller_tree.clone())
                .unwrap_or_else(|| opts.project_path.clone()),
            opts.provider_health.clone(),
        );
        opts.shared_orchestrator_deps.apply(&mut o);
        // The real root, not the lease: vault selection and write grants are keyed on it.
        o.source_project_path = Some(
            request
                .tool_context
                .source_project_path
                .clone()
                .unwrap_or_else(|| opts.project_path.clone()),
        );
        o.read_only = opts.read_only;
        o.require_confirmation = false;
        o.default_language = opts.default_language.clone();
        o.stream_initial_timeout_ms = opts.stream_initial_timeout_ms;
        o.stream_stall_timeout_ms = opts.stream_stall_timeout_ms;
        o.streaming_enabled = opts.streaming_enabled;
        o.strada_deps = Some(opts.strada_deps.clone());
        o.strada_config = opts.strada_config.clone();
        o.live_tool_metadata = Some(opts.tool_metadata_by_name.clone());
        o.provider_router = opts.provider_router.clone();
        o.vault_registry = opts.vault_registry.clone();
        o.vault_write_hook_budget_ms = opts.vault_write_hook_budget_ms;
        // Retrieval confined to this run's tree.
        let run_root = o.project_path.clone();
        o.rag_pipeline = sb_tools::agents::tools::code_search_paths::rag_pipeline_for_run(
            opts.rag_pipeline.clone(),
            &run_root,
        );
        // A sub-agent's turns reach the learning row of the run that asked for it.
        if request
            .tool_context
            .parent_run
            .as_ref()
            .is_none_or(|p| p.metric_id().is_none_or(|id| id.is_empty()))
        {
            o.metrics_recorder = None;
        }
        o.max_iterations = Some(run.attempt.type_config.max_iterations);
        o.authorized_paths_store = opts.authorized_paths_store.clone();
        o.env = Some(Rc::new(opts.env.clone()));
        o.on_usage = Some(Rc::new({
            let billing = run.billing.clone();
            move |event: TaskUsageEvent| {
                billing.on_usage(
                    &event.provider,
                    CacheableTokenUsage {
                        input_tokens: event.input_tokens,
                        output_tokens: event.output_tokens,
                        cache_creation_input_tokens: event.cache_creation_input_tokens,
                        cache_read_input_tokens: event.cache_read_input_tokens,
                        model: event.model,
                    },
                );
            }
        }));
        Ok(o)
    }

    fn set_up_orchestrator(&self, run: &Rc<Run>) -> Result<Rc<dyn DelegateOrchestrator>, AppError> {
        let request = &run.request;
        let options = self.orchestrator_options(run)?;
        let orchestrator = (self.opts.create_orchestrator)(options)?;
        *run.orchestrator.borrow_mut() = Some(orchestrator.clone());
        // Without the manager the sub-agent's loop has no USD cap.
        if let Some(budget) = self.unified_budget_manager.borrow().clone() {
            orchestrator.set_unified_budget_manager(budget);
        }
        let inherited = request.tool_context.user_authorized_paths.as_deref();
        orchestrator
            .seed_user_authorized_paths(&run.delegate_chat_id, inherited.unwrap_or_default());
        if let Some(generator) = self
            .opts
            .framework_prompt_generator
            .as_ref()
            .and_then(|make| make())
        {
            orchestrator.set_framework_prompt_generator(generator)?;
        }
        Ok(orchestrator)
    }

    /// The `try` block.
    async fn attempt_run(
        self: &Rc<Self>,
        run: &Rc<Run>,
        deadline: &Rc<sb_rt::common::asking_a_person::Deadline>,
    ) -> Result<DelegationResult, AppError> {
        let request = &run.request;
        let attempt = &run.attempt;

        // A lease of the sub-agent's own, taken from the caller's tree when it has one.
        if let Some(leases) = &self.opts.workspace_lease_manager {
            let mut lease_request = WorkspaceLeaseRequest {
                label: Some(format!("delegation-{}", request.r#type)),
                worker_id: Some(run.sub_agent_id.clone()),
                force_temp_copy: false,
                source_root: None,
            };
            if let Some(tree) = &run.caller_tree {
                lease_request.source_root = Some(tree.clone());
                lease_request.force_temp_copy = true;
            }
            let lease = leases.acquire_lease(lease_request).await?;
            *run.publication.lease.borrow_mut() = Some(lease);
        }
        // An abort during the lease leaves the runner unstarted.
        if run.abort.signal().aborted() {
            return Err(run.cancelled_or_timed_out());
        }

        let orchestrator = self.set_up_orchestrator(run)?;
        let message = IncomingMessage {
            channel_type: ChannelType::Cli,
            chat_id: run.delegate_chat_id.clone(),
            conversation_id: None,
            monitor_scope: None,
            user_id: "sub-agent".to_owned(),
            text: delegation_brief(
                &attempt.type_config,
                &request.task,
                request.context.as_ref(),
            ),
            attachments: None,
            reply_to: None,
            reply_token: None,
            timestamp: date_now(),
        };

        let abort_error = format!(
            "Aborted: delegation({}, sub={}, timeoutMs={}) (This operation was aborted)",
            request.r#type,
            run.sub_agent_id,
            number_to_string(attempt.type_config.timeout_ms)
        );
        let worker = self
            .run_sub_agent(run, deadline, &orchestrator, message, abort_error)
            .await?;

        // The runner surfaces an abort as a failed result, not a rejection.
        if run.abort.signal().aborted() {
            return Err(AppError::new(format!(
                "Delegation {} timed out after {}ms",
                request.r#type,
                number_to_string(attempt.type_config.timeout_ms)
            )));
        }
        if worker.status == WorkerRunStatus::Failed {
            let reason = match &worker.reason {
                Some(reason) => reason.to_string_lossy(),
                None if !worker.final_summary.is_empty() => worker.final_summary.to_string_lossy(),
                None => "Delegated worker did not complete".to_owned(),
            };
            return Err(AppError::new(reason));
        }

        // Publish before the delegation is recorded completed: the row and the result must
        // describe the project.
        start(
            run.publication
                .clone()
                .commit_workspace(run.sub_agent_id.clone()),
        )
        .await;
        if let Some(failure) = run.publication.publication_failure()? {
            return Err(failure);
        }
        self.record_success(run, worker)
    }

    /// Runs the runner against the abort signal; an aborted run is given a bounded moment to
    /// settle before its lease is committed.
    async fn run_sub_agent(
        self: &Rc<Self>,
        run: &Rc<Run>,
        deadline: &Rc<sb_rt::common::asking_a_person::Deadline>,
        orchestrator: &Rc<dyn DelegateOrchestrator>,
        message: IncomingMessage,
        abort_error: String,
    ) -> Result<WorkerRunResult, AppError> {
        let request = &run.request;
        let parent_run = request.tool_context.parent_run.clone();
        let runner = orchestrator.select_runner(RunnerMode::SupervisorNode)?;
        let child_budget = run.attempt.run_budget.as_ref().map(|budget| ChildBudget {
            slice: budget.carve_child(1.0, 1.0),
            parent: budget.clone(),
        });
        let on_usage: Rc<dyn Fn(WorkerUsageEvent)> = Rc::new({
            let billing = run.billing.clone();
            move |event: WorkerUsageEvent| {
                billing.on_usage(
                    &event.provider,
                    CacheableTokenUsage {
                        input_tokens: event.input_tokens,
                        output_tokens: event.output_tokens,
                        cache_creation_input_tokens: event.cache_creation_input_tokens,
                        cache_read_input_tokens: event.cache_read_input_tokens,
                        model: event.model,
                    },
                );
            }
        });
        let run_request = AgentRunRequest {
            prompt: message.text,
            chat_id: message.chat_id,
            channel_type: message.channel_type.as_str().to_owned(),
            conversation_id: None,
            user_id: Some(message.user_id),
            instinct_owner: Some(InstinctOwner {
                user_id: parent_run.as_ref().and_then(|p| p.instinct_user_id()),
            }),
            task_run_id: Some(run.sub_agent_id.clone()),
            attachments: None,
            user_content: None,
            assigned_provider: run.chosen.as_ref().map(|c| c.name.clone()),
            assigned_model: run.chosen.as_ref().map(|c| c.model.clone()),
            parent_metric_id: parent_run.as_ref().and_then(|p| p.metric_id()),
            workspace_lease: run.publication.lease(),
            workspace_lease_retained: None,
            workspace_policy: None,
            supervisor_mode: None,
            goal_context: None,
            monitor_scope: None,
            worker_mode: None,
            on_usage: Some(on_usage),
            interactive_session: None::<Rc<dyn Any>>,
            max_epochs: Some(1.0),
            parent_clock_view: parent_run.as_ref().map(|p| p.clock_view()),
            child_budget,
        };
        let signal = run.abort.signal();
        let io: Rc<dyn IOStrategy> = Rc::new(SilentIo(signal.clone()));

        let run_task = deadline.run(|| start(runner.run(run_request, io)));
        let outcome = {
            let finished: Task<Option<Result<WorkerRunResult, AppError>>> = Task::pending();
            let done = finished.clone();
            run_task.react(move |result| {
                done.settle(Some(match result {
                    Ok(r) => Ok(to_worker_run_result(r)),
                    Err(error) => Err(error.clone()),
                }));
            });
            // `waitForAbort`: listens from here on, rejects at once if already aborted.
            let aborted: Task<Option<Result<WorkerRunResult, AppError>>> = Task::pending();
            let reject = {
                let aborted = aborted.clone();
                let error = abort_error.clone();
                move || aborted.settle(Some(Err(AppError::new(error.clone()))))
            };
            if signal.aborted() {
                reject();
            } else {
                signal.add_listener(move |_| {
                    reject();
                    Ok(())
                });
            }
            race(vec![finished, aborted]).await.value
        };
        match outcome {
            Some(Ok(worker)) => Ok(worker),
            other => {
                if signal.aborted() {
                    let settled: Task<()> = Task::pending();
                    let done = settled.clone();
                    run_task.react(move |_| done.settle(()));
                    let grace: Task<()> = Task::pending();
                    let expire = grace.clone();
                    set_timeout(DELEGATION_ABORT_GRACE_MS, move || expire.settle(()));
                    race(vec![settled, grace]).await;
                }
                Err(match other {
                    Some(Err(error)) => error,
                    _ => AppError::new(abort_error),
                })
            }
        }
    }

    fn record_success(
        &self,
        run: &Rc<Run>,
        worker: WorkerRunResult,
    ) -> Result<DelegationResult, AppError> {
        let request = &run.request;
        let tier = run.attempt.tier;
        let commit = run.publication.summary();
        let commit_note = commit
            .as_ref()
            .map_or_else(String::new, describe_commit_shortfall);
        let duration_ms = run.elapsed();
        let response = run.capture.get_last_response();
        let cost_usd = run.billing.settle_cost(duration_ms, "completed")?;
        // A blocked run stopped short: never recorded as a completed delegation.
        let blocked = worker.status == WorkerRunStatus::Blocked;
        self.opts.delegation_log.complete(
            run.log_id,
            &DelegationCompletion {
                duration_ms,
                cost_usd,
                result_summary: response.slice(0, Some(200)),
                escalated_from: run
                    .attempt
                    .escalated_from
                    .map(|tier| tier.as_str().to_owned()),
                status: blocked.then_some("blocked"),
            },
        )?;
        self.opts
            .event_bus
            .emit(&LearningEvent::DelegationCompleted(
                DelegationCompletedEvent {
                    parent_agent_id: request.parent_agent_id.clone(),
                    sub_agent_id: run.sub_agent_id.clone(),
                    r#type: request.r#type.clone(),
                    tier,
                    model: run.runs.model.clone(),
                    success: !blocked,
                    duration_ms,
                    cost_usd,
                    escalated: run.attempt.escalated_from.is_some(),
                    timestamp: date_now(),
                },
            ));

        let content = if commit_note.is_empty() {
            worker.visible_response.clone()
        } else {
            let mut content = worker.visible_response.clone();
            content.push_str("\n\n");
            content.push_str(&commit_note);
            content
        };
        Ok(DelegationResult {
            content,
            metadata: DelegationResultMetadata {
                model: run.runs.model.clone(),
                tier,
                cost_usd,
                duration_ms,
                tools_used: Vec::new(),
                escalated: run.attempt.escalated_from.is_some(),
                escalated_from: run.attempt.escalated_from,
                commit,
            },
            worker_result: Some(worker),
        })
    }

    /// The `catch` block: the row, the bill and the event of a run that did not complete.
    fn record_failure(&self, run: &Rc<Run>, error: AppError) -> AppError {
        match self.write_failure(run, &error) {
            Ok(()) => error,
            Err(storage) => storage,
        }
    }

    fn write_failure(&self, run: &Rc<Run>, error: &AppError) -> Result<(), AppError> {
        let request = &run.request;
        let duration_ms = run.elapsed();
        let failed = |reason: String, original_tier: Option<ModelTier>| {
            self.opts
                .event_bus
                .emit(&LearningEvent::DelegationFailed(DelegationFailedEvent {
                    parent_agent_id: request.parent_agent_id.clone(),
                    sub_agent_id: run.sub_agent_id.clone(),
                    r#type: request.r#type.clone(),
                    reason,
                    original_tier,
                    timestamp: date_now(),
                }));
        };
        if run.active.cancelled.get() {
            // The row already reads `cancelled`.
            run.billing.settle_cost(duration_ms, "cancelled")?;
            failed("Delegation cancelled".to_owned(), None);
        } else if run.abort.signal().aborted() {
            let cost_usd = run.billing.settle_cost(duration_ms, "timeout")?;
            self.opts
                .delegation_log
                .timeout(run.log_id, Some(duration_ms), Some(cost_usd))?;
            failed("Delegation timed out".to_owned(), None);
        } else {
            let reason = error.message.clone();
            self.opts.delegation_log.fail(
                run.log_id,
                &reason,
                run.attempt.escalated_from.map(ModelTier::as_str),
            )?;
            failed(reason, run.attempt.escalated_from);
        }
        Ok(())
    }
}
