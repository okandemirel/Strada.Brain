//! `bootstrap.ts` 1702-1922: tasks, commands, checkpoints, the daemon store, the budget, the
//! rate limits and model selection.

use std::rc::Rc;

use sb_agent::agents::orchestrator::Orchestrator;
use sb_budget::budget::budget_types::BudgetSource;
use sb_budget::budget::unified_budget_manager::UnifiedBudgetManager;
use sb_campaign::campaign::campaign_manager::manager::CampaignSpend;
use sb_contracts::core::bootstrap_disposables::BootstrapDisposables as _;
use sb_contracts::rag::traits::IRAGPipeline;
use sb_contracts::skills::types::SkillEntry;
use sb_contracts::tasks::orchestrator_contract::IOrchestrator;
use sb_contracts::traits::{CommandGate, TaskControl};
use sb_contracts::{AppError, LocalFuture};
use sb_extensions::skills::skill_manager::SkillManager;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::Meta;
use sb_log::logger::Logger;
use sb_records::checkpoint_store::TaskCheckpointStore;
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_records::history::project_history_recorder::{
    ProjectHistoryRecorder, create_project_history_recorder,
};
use sb_retrieval::vault::dev_knowledge_writer::{
    CompletionTaskState, CompletionTrajectoryStep, CompletionWriteParams,
    fire_dev_knowledge_completion_note,
};
use sb_rt::{start, yield_now};
use sb_web::dashboard::server::CoreServices;
use sb_web::dashboard::server_types::DashboardSkillManager;
use sb_workspace::agents::multi::lease_code_index::PublishedCodeIndex;

use super::agents::OrchestratorPhase;
use super::host::BootHost;
use super::intelligence::RunDependencies;
use super::providers::ProvidersPhase;
use super::tools::ToolsPhase;
use super::vaults::VaultsPhase;
use crate::core::bootstrap::host_orchestrator::HostOrchestrator;
use crate::core::bootstrap_providers::apply_flat_fee_rates;
use crate::core::bootstrap_spend_counters::{
    BudgetLedger, SpendCountersParams, StoredRateLimits, wire_spend_counters,
};
use crate::core::bootstrap_stages::bootstrap_stages_types::StoppableServer;
use crate::core::bootstrap_stages::bootstrap_stages_types::TaskRuntimeStageResult;
use crate::core::bootstrap_stages::device_installer::{HoldTarget, RegisteredTools};
use crate::core::bootstrap_stages::stage_runtime::task_runtime::{
    TaskOrchestrator, TaskRuntimeParams, initialize_task_runtime_stage,
};
use crate::core::bootstrap_wiring::BootstrapDisposables;
use crate::core::budget_storage::{BudgetBus, BudgetDaemonStorage};
use crate::core::model_selection_boot::{
    ModelSelection, ModelSelectionParams, SelectionServed, start_model_selection,
};
use crate::core::promise::{resolved, started};
use sb_rt::Task;

fn meta<const N: usize>(pairs: [(&str, Value); N]) -> Option<Meta> {
    Some(pairs.into_iter().collect())
}

/// The orchestrator as the task runtime stage wires it.
struct TaskHost(Rc<Orchestrator>);

impl TaskOrchestrator for TaskHost {
    fn runner(&self) -> Rc<dyn IOrchestrator> {
        Rc::new(HostOrchestrator(self.0.clone()))
    }

    fn set_task_manager(&self, manager: Rc<dyn TaskControl>) {
        self.0.set_task_manager(manager);
    }

    fn set_command_gate(&self, gate: Rc<dyn CommandGate>) {
        self.0.set_command_gate(Some(gate));
    }
}

/// The search index as a lease write-back publishes into it.
pub(super) struct LeaseIndex(pub(super) Rc<dyn IRAGPipeline>);

#[async_trait::async_trait(?Send)]
impl PublishedCodeIndex for LeaseIndex {
    async fn index_file(&self, file_path: &str, content: &str) -> Result<(), AppError> {
        self.0.index_file(file_path, content).await.map(drop)
    }

    async fn remove_file(&self, file_path: &str) -> Result<(), AppError> {
        self.0.remove_file(file_path).await
    }
}

/// The skills as the dashboard lists them.
struct SkillView(SkillManager);

impl DashboardSkillManager for SkillView {
    fn get_entries(&self) -> Result<Vec<SkillEntry>, AppError> {
        Ok((*self.0.get_entries()).clone())
    }
}

pub struct TasksPhase {
    pub runtime: TaskRuntimeStageResult,
    /// The guardian's stop, which also unhooks it from lease write-backs.
    pub stop_guardian: Option<Rc<dyn Fn()>>,
    pub checkpoint_store: Option<Rc<TaskCheckpointStore>>,
    pub daemon_storage: Rc<DaemonStorage>,
    pub budget: Rc<UnifiedBudgetManager>,
    pub project_history: ProjectHistoryRecorder,
    pub model_selection: Option<Rc<ModelSelection>>,
}

struct SelectionStop(Rc<ModelSelection>);

impl StoppableServer for SelectionStop {
    fn stop(self: Rc<Self>) -> Task<Result<(), String>> {
        self.0.stop();
        resolved(Ok(()))
    }
}

/// Runs from the task runtime stage to model selection.
#[allow(clippy::too_many_arguments)]
pub async fn compose_tasks(
    daemon_mode: bool,
    channel_type: &str,
    phase: &ProvidersPhase,
    vaults: &VaultsPhase,
    tools: &ToolsPhase,
    run: &RunDependencies,
    agents: &OrchestratorPhase,
    host: &Rc<BootHost>,
    disposables: &Rc<BootstrapDisposables>,
    logger: &'static Logger,
) -> Result<TasksPhase, AppError> {
    let config = &phase.config;
    let orchestrator = agents.orchestrator.clone();
    let held: Rc<dyn HoldTarget> = Rc::new(RegisteredTools {
        registry: phase.tool_registry.clone(),
        orchestrator: Some(orchestrator.clone()),
    });
    let params = TaskRuntimeParams {
        daemon_mode,
        config: config.clone(),
        logger,
        orchestrator: Rc::new(TaskHost(orchestrator.clone())),
        provider_manager: phase.provider_init.manager.clone(),
        channel: phase.channel.clone(),
        dm_policy: run.session.dm_policy.clone(),
        user_profile_store: run.session.user_profile_store.clone(),
        soul_loader: run.session.soul_loader.clone(),
        runtime_artifact_manager: phase.runtime_state.runtime_artifact_manager.clone(),
        activity_registry: phase.activity_registry.clone(),
        goal_decomposer: tools.goals.goal_decomposer.clone(),
        goal_storage: tools.goals.goal_storage.clone(),
        identity_manager: phase.runtime_state.identity_manager.clone(),
        provider_router: run
            .intelligence
            .provider_router
            .clone()
            .map(|router| router as _),
        startup_notices: phase.startup_notices.borrow().clone(),
        metrics: Some(phase.metrics.clone()),
        tools: Some(Rc::new(phase.tool_registry.clone())),
        held_tools: Some(held),
        run_responses: phase
            .learning
            .pipeline
            .as_ref()
            .map(|pipeline| pipeline.get_response_attributions() as _),
        code_index: phase
            .rag_pipeline
            .clone()
            .map(|pipeline| Rc::new(LeaseIndex(pipeline)) as _),
        provider_health: host.provider_health.clone(),
        chat_work: agents.chat_work.clone(),
        db: host.db.clone(),
        machine: (host.machine)(),
    };
    let runtime =
        started(async move { initialize_task_runtime_stage(params, &Default::default()).await })
            .await?;

    runtime
        .command_handler
        .set_vault_registry(Rc::new(vaults.vault_registry.clone()));
    let storage = runtime.task_storage.clone();
    disposables.push(
        "taskStorage",
        Box::new(move || resolved(storage.close().map_err(|e| e.to_string()))),
    );
    let executor = runtime.background_executor.clone();
    disposables.push(
        "backgroundExecutor",
        Box::new(move || {
            start(async move {
                (*executor)
                    .clone()
                    .shutdown()
                    .await
                    .map_err(|e| e.to_string())
            })
        }),
    );
    if let Some(updater) = runtime.auto_updater.clone() {
        disposables.push(
            "autoUpdater",
            Box::new(move || {
                updater.shutdown();
                resolved(Ok(()))
            }),
        );
    }
    let stop_guardian = runtime.real_tree_guardian.clone().map(|guardian| {
        let executor = runtime.background_executor.clone();
        Rc::new(move || {
            executor.set_workspace_committed_listener(None);
            guardian.stop();
        }) as Rc<dyn Fn()>
    });
    if let Some(stop) = stop_guardian.clone() {
        disposables.push(
            "realTreeGuardian",
            Box::new(move || {
                stop();
                resolved(Ok(()))
            }),
        );
    }
    if let Some(manager) = runtime.campaign.clone() {
        disposables.push(
            "campaignManager",
            Box::new(move || {
                let disposing = manager.dispose();
                start(async move {
                    disposing.map_err(|e| e.to_string())?.await;
                    Ok(())
                })
            }),
        );
    }
    let router = runtime.message_router.clone();
    disposables.push(
        "messageRouter",
        Box::new(move || {
            router.dispose();
            resolved(Ok(()))
        }),
    );

    let checkpoint_store = open_checkpoints(
        host.db.clone(),
        phase,
        &orchestrator,
        &runtime,
        channel_type,
        disposables,
        logger,
    )
    .await;

    if let Some(dashboard) = &phase.dashboard {
        dashboard.register_services(CoreServices {
            memory_manager: phase.memory.as_ref().map(|memory| memory.manager.clone()),
            channel: Some(phase.channel.clone()),
            metrics_storage: phase.metrics_storage.clone(),
            learning_storage: phase.learning.storage.clone().map(Rc::new),
            runtime_artifact_manager: phase.runtime_state.runtime_artifact_manager.clone(),
            project_scope_fingerprint: runtime
                .project_scope_fingerprint
                .as_ref()
                .map(JsString::to_string_lossy),
            goal_storage: tools.goals.goal_storage.clone(),
            chain_resilience_config: Some(config.tool_chain.resilience.clone()),
        });
        dashboard.register_skill_manager(Rc::new(SkillView(tools.skill_manager.clone())));
    }

    // Opened in every mode, so that `/token` and the budget editor work without a daemon.
    let daemon_db = sb_js::path::join(&[config.memory.db_path.as_str(), "daemon.db"]);
    let daemon_storage = Rc::new(DaemonStorage::new(host.db.clone(), daemon_db));
    daemon_storage
        .initialize()
        .map_err(|e| AppError::new(e.to_string()))?;
    let closing = daemon_storage.clone();
    disposables.push(
        "daemonStorage",
        Box::new(move || resolved(closing.close().map_err(|e| e.to_string()))),
    );
    apply_flat_fee_rates(config, logger);
    // Without a daemon nothing listens: the events go to a bus of their own.
    let events = runtime
        .daemon_event_bus
        .clone()
        .unwrap_or_else(sb_contracts::core::event_bus::typed_event_bus);
    let env = host.process_env();
    let budget = Rc::new(UnifiedBudgetManager::new(
        Rc::new(BudgetDaemonStorage(daemon_storage.clone())),
        Rc::new(BudgetBus(events)),
        Some(Rc::new(move |name: &str| env.get(name).cloned())),
        Default::default(),
    ));
    #[cfg(feature = "test-hooks")]
    crate::core::test_edges::budget_built(Rc::as_ptr(&budget).addr());
    daemon_storage
        .migrate_budget_source()
        .map_err(|e| AppError::new(e.to_string()))?;
    if let Some(manager) = &runtime.campaign {
        let spend = daemon_storage.clone();
        manager.set_campaign_spend_reader(Rc::new(move |campaign_id| {
            Ok(spend
                .sum_budget_for_campaign(campaign_id)
                .ok()
                .map(|total| CampaignSpend {
                    total_usd: total.total_usd,
                    entries: total.entries,
                }))
        }));
    }
    // The project is named by its root: the only project identity there is.
    let project = if config.unity_project_path.is_empty() {
        std::env::current_dir()
            .map(|dir| dir.to_string_lossy().into_owned())
            .unwrap_or_default()
    } else {
        config.unity_project_path.clone()
    };
    let project_history = create_project_history_recorder(daemon_storage.clone(), &project);
    if let Some(manager) = &runtime.campaign {
        manager.set_project_history_recorder(project_history.clone());
    }
    // What runs that did not survive had reserved and not billed is booked first.
    budget
        .reconcile_orphaned_reservations()
        .map_err(|e| AppError::new(e.to_string()))?;
    orchestrator.set_unified_budget_manager(budget.clone());
    runtime
        .command_handler
        .set_unified_budget_manager(budget.clone());
    runtime
        .background_executor
        .set_unified_budget_manager(budget.clone());

    if let Some(writer) = vaults.note_writer.clone() {
        // The dynamic import of the writer module.
        yield_now().await;
        runtime
            .background_executor
            .set_dev_knowledge_completion_hook(Rc::new(move |note| {
                fire_dev_knowledge_completion_note(
                    Some(writer.clone()),
                    CompletionWriteParams {
                        goal: note.goal,
                        success: note.success,
                        reason: note.reason,
                        task_run_id: Some(note.task_run_id.into()),
                        state: CompletionTaskState {
                            iterations_used: note.iterations_used,
                            mutations_since_verify: 0.0,
                            error_history: Vec::new(),
                        },
                        steps: note
                            .touched_files
                            .into_iter()
                            .map(|file| CompletionTrajectoryStep {
                                tool_name: "file_write".to_owned(),
                                input: Some(Value::Object(Object::from_iter([(
                                    "path",
                                    Value::from(file.as_str()),
                                )]))),
                            })
                            .collect(),
                        error_count: note.error_count,
                        logger: None,
                    },
                );
                Ok(())
            }));
    }
    if let Some(dashboard) = &phase.dashboard {
        dashboard.set_unified_budget_manager(budget.clone());
    }

    wire_spend_counters(SpendCountersParams {
        rate_limiter: phase.rate_limiter.clone(),
        metrics: phase.metrics.clone(),
        overrides: &StoredRateLimits(daemon_storage.clone()),
        ledger: Rc::new(BudgetLedger(budget.clone())),
        dashboard: phase.dashboard.as_deref().map(|dashboard| dashboard as _),
        logger,
    })
    .map_err(|e| AppError::new(e.to_string()))?;

    let model_selection = select_models(phase, run, &budget, host, disposables, logger);

    Ok(TasksPhase {
        runtime,
        stop_guardian,
        checkpoint_store,
        daemon_storage,
        budget,
        project_history,
        model_selection,
    })
}

/// The checkpoints an interrupted task resumes from. A failure leaves the boot without them.
async fn open_checkpoints(
    db: sb_sqlite::Db,
    phase: &ProvidersPhase,
    orchestrator: &Rc<Orchestrator>,
    runtime: &TaskRuntimeStageResult,
    channel_type: &str,
    disposables: &Rc<BootstrapDisposables>,
    logger: &'static Logger,
) -> Option<Rc<TaskCheckpointStore>> {
    // `await import("node:path")` and `await import("../tasks/task-checkpoint-store.js")`
    yield_now().await;
    yield_now().await;
    let path = sb_js::path::join(&[phase.config.memory.db_path.as_str(), "task-checkpoints.db"]);
    let mut store = TaskCheckpointStore::new(db, path.clone());
    if let Err(error) = store.initialize() {
        let _ = logger.warn(
            "Task checkpoint store failed to initialize — continuing without checkpointing",
            meta([("error", Value::from(error.to_string().as_str()))]),
        );
        return None;
    }
    let store = Rc::new(store);
    let closing = store.clone();
    disposables.push(
        "checkpointStore",
        Box::new(move || resolved(closing.close_shared().map_err(|e| e.to_string()))),
    );
    orchestrator.set_task_checkpoint_store(store.clone());
    runtime
        .command_handler
        .set_task_checkpoint_store(store.clone());
    runtime.task_manager.set_checkpoint_store(store.clone());
    runtime
        .command_handler
        .set_orchestrator(orchestrator.clone());
    // `typeof channel.setTaskOwnerResolver === "function"`: the web channel and the hub.
    let members = sb_values::channels::channel_spec::parse_channel_spec(Some(channel_type));
    if members.len() > 1 || members.iter().any(|member| member.as_str() == "web") {
        let owners = store.clone();
        phase
            .channel
            .set_task_owner_resolver(Rc::new(move |task_id| {
                let owners = owners.clone();
                Box::pin(async move {
                    let found = owners.load_by_task_id(&JsString::from(task_id)).await;
                    Ok(found.ok().flatten().and_then(|checkpoint| {
                        match checkpoint.as_object().get("chatId") {
                            Some(Value::String(chat)) => Some(chat.to_string_lossy()),
                            _ => None,
                        }
                    }))
                }) as LocalFuture<'static, _>
            }));
        let _ = logger.info("Task ownership resolver wired into web channel", None);
    }
    let _ = logger.info(
        "Task checkpoint store initialized",
        meta([("dbPath", Value::from(path.as_str()))]),
    );
    Some(store)
}

/// The roster and the probes, when the configuration turns model selection on.
fn select_models(
    phase: &ProvidersPhase,
    run: &RunDependencies,
    budget: &Rc<UnifiedBudgetManager>,
    host: &Rc<BootHost>,
    disposables: &Rc<BootstrapDisposables>,
    logger: &'static Logger,
) -> Option<Rc<ModelSelection>> {
    let wallet = budget.clone();
    #[cfg(feature = "test-hooks")]
    crate::core::test_edges::selection_wired(Rc::as_ptr(&wallet).addr());
    let intelligence = run.intelligence.model_intelligence.clone();
    let selection = Rc::new(start_model_selection(ModelSelectionParams {
        config: phase.config.clone(),
        served: phase
            .provider_init
            .served
            .as_ref()
            .map(SelectionServed::from),
        budget: Some(Rc::new(move |estimate| {
            wallet
                .can_spend(estimate, BudgetSource::Daemon, None, Default::default())
                .map_err(|e| AppError::new(e.to_string()))
        })),
        price: intelligence.map(|service| {
            Rc::new(move |seat: &str, model: &str| service.get_seat_price(seat, model)) as _
        }),
        logger,
        router: run
            .intelligence
            .provider_router
            .clone()
            .map(|router| router as _),
        db: host.db.clone(),
        health: host.provider_health.clone(),
    })?);
    phase
        .stoppable_servers
        .borrow_mut()
        .push(Rc::new(SelectionStop(selection.clone())));
    let stopping = selection.clone();
    disposables.push(
        "modelSelection",
        Box::new(move || {
            stopping.stop();
            resolved(Ok(()))
        }),
    );
    Some(selection)
}
