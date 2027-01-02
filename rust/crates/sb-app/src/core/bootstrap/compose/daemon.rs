//! `bootstrap.ts` 1924-2105: the daemon. The heartbeat, the Agent Core, notifications and
//! digests, then the agents, consolidation and deployment.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use sb_agent::agents::orchestrator::Orchestrator;
use sb_config::config::config::get_available_provider_names;
use sb_contracts::AppError;
use sb_contracts::core::bootstrap_disposables::BootstrapDisposables as _;
use sb_contracts::tasks::orchestrator_contract::IOrchestrator;
use sb_daemon::agent_core::agent_core::{AgentCore, AgentCoreParts};
use sb_daemon::agent_core::observation_engine::ObservationEngine;
use sb_daemon::agent_core::observers::build_state_observer::BuildStateObserver;
use sb_daemon::agent_core::observers::git_state_observer::GitStateObserver;
use sb_daemon::agent_core::observers::trigger_observer::TriggerObserver;
use sb_daemon::agent_core::observers::user_activity_observer::UserActivityObserver;
use sb_daemon::agent_core::priority_scorer::PriorityScorer;
use sb_daemon::daemon::heartbeat_loop::HeartbeatLoop;
use sb_daemon::daemon::reporting::digest_reporter::{
    DigestAggregation, DigestBudgetUsage, DigestLearningStats, DigestLogger, DigestReporter,
    DigestReporterDeps,
};
use sb_daemon::daemon::reporting::notification_router::{
    NotificationRouter, NotificationRouterDeps,
};
use sb_js::json::Value;
use sb_log::Meta;
use sb_log::logger::Logger;
use sb_orchestrate::agents::multi::agent_manager::{AgentOrchestrator, AgentOrchestratorFactory};
use sb_orchestrate::agents::multi::delegation::delegation_manager::orchestrator_factory;
use sb_orchestrate::agents::multi::delegation::tier_resolution::{
    ResolveTierMapParams, TierSource, resolve_tier_map,
};
use sb_rt::{Emit, start, yield_now};
use sb_verify::agents::autonomy::self_verification::get_latest_global_build_state;
use sb_web::daemon::daemon_cli::DaemonContext;

use super::agents::OrchestratorPhase;
use super::host::BootHost;
use super::intelligence::{LateGenerator, RunDependencies};
use super::providers::ProvidersPhase;
use super::tasks::{LeaseIndex, TasksPhase};
use super::tools::ToolsPhase;
use super::vaults::VaultsPhase;
use crate::core::bootstrap::host_orchestrator::HostOrchestrator;
use crate::core::bootstrap_memory::BootEmbedder;
use crate::core::bootstrap_stages::bootstrap_stages_types::{
    DaemonHeartbeatStageResult, MultiAgentDelegationStageResult,
};
use crate::core::bootstrap_stages::stage_agents::{
    ConsolidationMemory, DeploymentParams, MemoryConsolidationParams, MultiAgentDelegationParams,
    TaskRunner, initialize_deployment_stage, initialize_memory_consolidation_stage,
    initialize_multi_agent_delegation_stage,
};
use crate::core::bootstrap_stages::stage_daemon::{
    DaemonHeartbeatParams, initialize_daemon_heartbeat_stage,
};
use crate::core::bootstrap_wiring::BootstrapDisposables;
use crate::core::file_watch_backend::NativeFileWatchBackend;
use crate::core::promise::{resolved, started};

fn meta<'a>(pairs: impl IntoIterator<Item = (&'a str, Value)>) -> Option<Meta> {
    Some(pairs.into_iter().collect())
}

fn text(value: &str) -> Value {
    Value::from(value)
}

fn failed(error: impl std::fmt::Display) -> AppError {
    AppError::new(error.to_string())
}

/// The loop as the tools built before it ask for its status.
pub type LateHeartbeat = Rc<RefCell<Option<Rc<HeartbeatLoop>>>>;

pub struct DaemonPhase {
    pub heartbeat: DaemonHeartbeatStageResult,
    pub notification_router: NotificationRouter,
    pub digest_reporter: DigestReporter,
    pub context: Rc<RefCell<DaemonContext>>,
    pub agents: MultiAgentDelegationStageResult,
}

struct DigestLog(&'static Logger);

impl DigestLogger for DigestLog {
    fn warn(&self, message: &str, meta: Option<Meta>) {
        let _ = self.0.warn(message, meta);
    }

    fn error(&self, message: &str, meta: Option<Meta>) {
        let _ = self.0.error(message, meta);
    }
}

/// Each agent's orchestrator, kept so that its tasks run on the object the manager holds.
type Built = Rc<RefCell<Vec<(Weak<dyn AgentOrchestrator>, Weak<Orchestrator>)>>>;

fn agent_factories(root: Rc<Orchestrator>) -> (AgentOrchestratorFactory, TaskRunner) {
    let built = Built::default();
    let made = built.clone();
    let factory: AgentOrchestratorFactory = Rc::new(move |options| {
        let orchestrator = Orchestrator::new(options).map_err(|e| e.into_app_error())?;
        let weak = Rc::downgrade(&orchestrator);
        let held: Rc<dyn AgentOrchestrator> = Rc::new(orchestrator);
        made.borrow_mut().push((Rc::downgrade(&held), weak));
        Ok(held)
    });
    let runner: TaskRunner = Rc::new(move |agent| {
        let found = built
            .borrow()
            .iter()
            .find(|(held, _)| {
                held.upgrade()
                    .is_some_and(|held| std::ptr::addr_eq(Rc::as_ptr(&held), Rc::as_ptr(&agent)))
            })
            .and_then(|(_, orchestrator)| orchestrator.upgrade());
        // Every agent the manager holds came from this factory.
        Rc::new(HostOrchestrator(found.unwrap_or_else(|| root.clone()))) as Rc<dyn IOrchestrator>
    });
    (factory, runner)
}

/// The reasoning loop. A failure leaves the daemon without it.
#[allow(clippy::too_many_arguments)]
async fn start_agent_core(
    health: sb_providers::agents::providers::provider_health::ProviderHealthRegistry,
    phase: &ProvidersPhase,
    run: &RunDependencies,
    tasks: &TasksPhase,
    heartbeat: &DaemonHeartbeatStageResult,
    logger: &'static Logger,
) -> Result<(), AppError> {
    // The five dynamic imports.
    for _ in 0..5 {
        yield_now().await;
    }
    let config = &phase.config;
    let bus = tasks.runtime.daemon_event_bus.clone();
    let bus = bus.ok_or_else(|| AppError::new("daemon event bus missing"))?;
    let engine = Rc::new(ObservationEngine::new());
    engine.register(Rc::new(TriggerObserver::new(
        heartbeat.trigger_registry.clone(),
        bus,
    )));
    engine.register(Rc::new(UserActivityObserver::new(Some(
        config.daemon.heartbeat.interval_ms * 5.0,
    ))));
    engine.register(Rc::new(GitStateObserver::new(
        config.unity_project_path.clone(),
        None,
        None,
    )));
    // While the guardian repairs the project, a failed build is not work for this loop.
    let guarded = tasks.runtime.real_tree_guardian.is_some();
    engine.register(Rc::new(BuildStateObserver::with_owner(
        Rc::new(|| get_latest_global_build_state(None)),
        Rc::new(move || guarded),
    )));
    engine.start();

    let retriever = phase
        .runtime_state
        .instinct_retriever
        .clone()
        .map(|retriever| retriever as Rc<_>);
    let router = run.intelligence.provider_router.clone();
    let manager = phase.provider_init.manager.clone();
    let core = AgentCore::new(AgentCoreParts {
        observation_engine: engine.clone(),
        priority_scorer: PriorityScorer::new(retriever.clone()),
        provider: manager.get_provider("")?,
        task_manager: tasks.runtime.task_manager.clone(),
        channel: phase.channel.clone(),
        budget_tracker: heartbeat.budget_tracker.clone(),
        instinct_retriever: retriever,
        config: Default::default(),
        provider_manager: router.is_some().then(|| manager.clone() as _),
        provider_router: router,
        health,
    });
    heartbeat.heartbeat_loop.set_agent_core(Rc::new(core));
    let _ = logger.info(
        "Agent Core initialized",
        meta([("observers", Value::from(engine.get_observer_count() as f64))]),
    );
    Ok(())
}

/// Fills the delegation tiers the operator left empty from the live catalogue.
fn derive_tiers(
    phase: &ProvidersPhase,
    run: &RunDependencies,
    agents: &MultiAgentDelegationStageResult,
    logger: &'static Logger,
) {
    let (Some(intelligence), Some(delegation)) = (
        run.intelligence.model_intelligence.clone(),
        agents.delegation_manager.clone(),
    ) else {
        return;
    };
    let config = &phase.config;
    let configured = config.delegation.tiers.clone();
    let catalog = intelligence.get_all_models();
    let available = get_available_provider_names(config);
    let spec: Vec<u16> = config
        .provider_chain
        .as_deref()
        .unwrap_or_default()
        .encode_utf16()
        .collect();
    let chain: Vec<String> = sb_js::jsre::split(&spec, &sb_js::jsre::fixed(r"[>,\s]+", ""), None)
        .into_iter()
        .flatten()
        .filter(|name| !name.is_empty())
        .map(|name| String::from_utf16_lossy(&name))
        .collect();
    let profiles = run.intelligence.dynamic_profiles.clone();
    let observed = |provider: &str, model: &str| {
        let profile = profiles
            .as_ref()?
            .get_blended_profile(provider, Some(model))?;
        let values: Vec<f64> = profile.scores().map(|(_, score)| score).collect();
        (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
    };
    let derived = resolve_tier_map(&ResolveTierMapParams {
        configured: &configured,
        catalog: &catalog,
        available_providers: &available,
        chain: &chain,
        behavioral_score: profiles.is_some().then_some(&observed),
    });
    let only: Vec<_> = derived
        .tiers
        .into_iter()
        .filter(|(tier, _)| {
            !configured
                .iter()
                .any(|(set, spec)| set == tier && !sb_js::trim(spec).is_empty())
        })
        .collect();
    delegation.get_tier_router().apply_derived_tiers(&only);
    for derivation in derived.derivations {
        let unresolved = derivation.source == TierSource::Unresolved;
        // An unresolved tier names no spec: the key is absent from the line, not null.
        let spec = derivation.spec.as_deref().map(|spec| ("spec", text(spec)));
        let line = meta(
            [("tier", text(derivation.tier.as_str()))]
                .into_iter()
                .chain(spec)
                .chain([
                    ("source", text(derivation.source.as_str())),
                    ("reason", text(&derivation.reason)),
                ]),
        );
        let _ = if unresolved {
            logger.warn("Delegation tier unresolved", line)
        } else {
            logger.info("Delegation tier resolved", line)
        };
    }
}

/// Runs when `daemonMode` is on.
#[allow(clippy::too_many_arguments)]
pub async fn compose_daemon(
    channel_type: &str,
    phase: &ProvidersPhase,
    vaults: &VaultsPhase,
    tools: &ToolsPhase,
    run: &RunDependencies,
    agents_phase: &OrchestratorPhase,
    tasks: &TasksPhase,
    host: &Rc<BootHost>,
    disposables: &Rc<BootstrapDisposables>,
    late_heartbeat: LateHeartbeat,
    framework: LateGenerator,
    logger: &'static Logger,
) -> Result<DaemonPhase, AppError> {
    let config = &phase.config;
    let daemon = Rc::new(config.daemon.clone());
    let orchestrator = agents_phase.orchestrator.clone();
    let channel = phase.channel.clone();
    let memory = phase.memory.as_ref().map(|memory| memory.manager.clone());
    let learning_storage = phase.learning.storage.clone().map(Rc::new);

    if daemon
        .budget
        .daily_budget_usd
        .is_none_or(|cap| cap == 0.0 || cap.is_nan())
    {
        let _ = logger.info(
            "Daemon budget: sharing the system budget (no dedicated cap set)",
            None,
        );
    }
    let bus = tasks
        .runtime
        .daemon_event_bus
        .clone()
        .ok_or_else(|| AppError::new("daemon event bus missing"))?;
    let heartbeat = initialize_daemon_heartbeat_stage(
        DaemonHeartbeatParams {
            config: config.clone(),
            logger,
            tool_registry: phase.tool_registry.clone(),
            background_executor: tasks.runtime.background_executor.clone(),
            task_manager: tasks.runtime.task_manager.clone(),
            command_handler: tasks.runtime.command_handler.clone(),
            daemon_event_bus: bus.clone(),
            identity_manager: phase.runtime_state.identity_manager.clone(),
            was_crash: tools
                .goals
                .crash_context
                .as_ref()
                .is_some_and(|crash| crash.was_crash),
            daemon_storage: Some(tasks.daemon_storage.clone()),
            unified_budget_manager: Some(tasks.budget.clone()),
            file_watch: Rc::new(NativeFileWatchBackend),
            db: host.db.clone(),
            env: (*host.env).clone(),
            module_dir: host.module_dir.clone(),
            provider_health: host.provider_health.clone(),
        },
        &Default::default(),
    )?;
    let loop_ = heartbeat.heartbeat_loop.clone();
    *late_heartbeat.borrow_mut() = Some(loop_.clone());
    heartbeat
        .approval_queue
        .set_project_history_recorder(Some(tasks.project_history.clone()));
    let stopping = loop_.clone();
    disposables.push(
        "heartbeatLoop",
        Box::new(move || {
            start(async move {
                (*stopping)
                    .clone()
                    .shutdown()
                    .await
                    .map_err(|e| e.to_string())
            })
        }),
    );

    if let Err(error) = start_agent_core(
        host.provider_health.clone(),
        phase,
        run,
        tasks,
        &heartbeat,
        logger,
    )
    .await
    {
        let _ = logger.warn(
            "Agent Core initialization failed (non-fatal)",
            meta([("error", text(&error.message))]),
        );
    }

    let notification_router = NotificationRouter::new(NotificationRouterDeps {
        config: config.notification.clone(),
        quiet_hours_config: config.quiet_hours.clone(),
        event_bus: bus.clone(),
        storage: heartbeat.daemon_storage.clone(),
        channel_sender: Some(channel.clone()),
        channel_name: Some(channel.name().to_owned()),
        chat_id: None,
    })
    .map_err(failed)?;
    notification_router.start();
    let router = notification_router.clone();
    disposables.push(
        "notificationRouter",
        Box::new(move || {
            router.stop();
            resolved(Ok(()))
        }),
    );

    let metrics = phase.metrics_storage.clone();
    let lessons = learning_storage.clone();
    let spend = heartbeat.budget_tracker.clone();
    let digest_reporter = DigestReporter::new(DigestReporterDeps {
        config: config.digest.clone(),
        daemon_timezone: daemon.timezone.clone(),
        storage: heartbeat.daemon_storage.clone(),
        channel_sender: Some(channel.clone()),
        chat_id: None,
        channel_type: Some(channel_type.to_owned()),
        event_bus: Rc::new(bus.clone()) as Rc<dyn Emit<_>>,
        metrics_storage: metrics.map(|storage| {
            Rc::new(move || {
                let all = storage
                    .get_aggregation(&Default::default())
                    .map_err(failed)?;
                Ok(DigestAggregation {
                    success_count: all.success_count,
                    failure_count: all.failure_count,
                })
            }) as _
        }),
        learning_storage: lessons.map(|storage| {
            Rc::new(move || {
                let stats = storage.get_stats().map_err(failed)?;
                Ok(DigestLearningStats {
                    instinct_count: stats.instinct_count,
                    active_instinct_count: stats.active_instinct_count,
                })
            }) as _
        }),
        budget_tracker: Some(Rc::new(move || {
            let usage = spend.get_usage()?;
            Ok(DigestBudgetUsage {
                used_usd: usage.used_usd,
                limit_usd: usage.limit_usd,
            })
        })),
        dashboard_port: Some(config.dashboard.port),
        logger: Rc::new(DigestLog(logger)),
    });
    digest_reporter.start().map_err(failed)?;
    let digest = digest_reporter.clone();
    disposables.push(
        "digestReporter",
        Box::new(move || {
            digest.stop();
            resolved(Ok(()))
        }),
    );

    let context = Rc::new(RefCell::new(DaemonContext {
        heartbeat_loop: loop_.clone(),
        registry: heartbeat.trigger_registry.clone(),
        budget_tracker: heartbeat.budget_tracker.clone(),
        approval_queue: heartbeat.approval_queue.clone(),
        storage: heartbeat.daemon_storage.clone(),
        config: daemon.clone(),
        digest_reporter: Some(Rc::new(digest_reporter.clone())),
        notification_router: Some(Rc::new(notification_router.clone())),
        memory_manager: memory.clone(),
        learning_storage: learning_storage.clone(),
        chain_resilience_config: Some(config.tool_chain.resilience.clone()),
        agent_manager: None,
        agent_budget_tracker: None,
        delegation_manager: None,
        delegation_log: None,
        tier_router: None,
        consolidation_engine: None,
        deployment_executor: None,
        readiness_checker: None,
        deploy_trigger: None,
    }));

    let (create_agent_orchestrator, task_runner) = agent_factories(orchestrator.clone());
    let generator = framework.clone();
    let bus_of_lessons = phase.learning.event_bus.clone();
    let embedder = phase
        .cached_embedding_provider
        .clone()
        .map(|provider| provider as Rc<dyn BootEmbedder>);
    let params = MultiAgentDelegationParams {
        config: config.clone(),
        logger,
        framework_prompt_generator: Some(Rc::new(move || {
            let slot = generator.borrow().clone()?;
            let held = slot.borrow().clone()?;
            Some(held as _)
        })),
        daemon_storage: heartbeat.daemon_storage.clone(),
        daemon_context: context.clone(),
        task_manager: tasks.runtime.task_manager.clone(),
        orchestrator: orchestrator.clone(),
        task_runner,
        learning_event_bus: Rc::new(
            bus_of_lessons
                .clone()
                .unwrap_or_else(sb_contracts::core::event_bus::typed_event_bus),
        ),
        provider_manager: phase.provider_init.manager.clone(),
        tool_registry: phase.tool_registry.clone(),
        channel: channel.clone(),
        rag_pipeline: phase.rag_pipeline.clone(),
        goal_decomposer: tools.goals.goal_decomposer.clone(),
        identity_manager: phase.runtime_state.identity_manager.clone(),
        cached_embedding_provider: embedder.clone(),
        soul_loader: run.session.soul_loader.clone(),
        dm_policy: run.session.dm_policy.clone(),
        user_profile_store: run.session.user_profile_store.clone(),
        provider_router: run.intelligence.provider_router.clone(),
        dashboard: phase.dashboard.clone(),
        strada_deps: (*phase.strada_deps).clone(),
        supervisor_brain: run
            .supervisor
            .supervisor_brain
            .clone()
            .map(|brain| brain as _),
        goal_storage: tools.goals.goal_storage.clone(),
        vault_registry: Some(vaults.vault_registry.clone()),
        vault_write_hook_budget_ms: Some(config.vault.write_hook_budget_ms),
        shared_orchestrator_deps: run.shared.clone(),
        task_checkpoint_store: tasks.checkpoint_store.clone(),
        code_index: phase
            .rag_pipeline
            .clone()
            .map(|pipeline| Rc::new(LeaseIndex(pipeline)) as _),
        chat_work: agents_phase.chat_work.clone(),
        env: (*host.env).clone(),
        provider_health: host.provider_health.clone(),
        memory_db: host.db.clone(),
        provider_db: host.db.clone(),
        provider_deps: host.provider_deps.providers.clone(),
        create_agent_orchestrator,
        create_delegated_orchestrator: orchestrator_factory(),
    };
    let agents = started(async move {
        initialize_multi_agent_delegation_stage(params, &Default::default()).await
    })
    .await?;
    let budget = heartbeat.unified_budget_manager.clone();
    if let Some(manager) = &agents.agent_manager {
        manager.set_unified_budget_manager(budget.clone());
    }
    orchestrator.set_unified_budget_manager(budget.clone());
    tasks
        .runtime
        .command_handler
        .set_unified_budget_manager(budget.clone());
    if let Some(delegation) = &agents.delegation_manager {
        delegation.set_unified_budget_manager(budget.clone());
    }
    let manager = agents.agent_manager.clone();
    disposables.push(
        "agentManager",
        Box::new(move || {
            start(async move {
                match manager {
                    Some(manager) => manager.shutdown().await.map_err(|e| e.message),
                    None => Ok(()),
                }
            })
        }),
    );
    let delegation = agents.delegation_manager.clone();
    disposables.push(
        "delegationManager",
        Box::new(move || {
            start(async move {
                match delegation {
                    Some(delegation) => delegation
                        .shutdown(None)
                        .await
                        .map_err(|e| e.to_string())
                        .map(drop),
                    None => Ok(()),
                }
            })
        }),
    );
    if let (Some(delegation), Some(intelligence)) = (
        &agents.delegation_manager,
        &run.intelligence.model_intelligence,
    ) {
        delegation.set_model_intelligence(Some(intelligence.clone() as _));
    }
    if run.intelligence.model_intelligence.is_some() && agents.delegation_manager.is_some() {
        // The two dynamic imports of the derivation.
        yield_now().await;
        yield_now().await;
    }
    derive_tiers(phase, run, &agents, logger);

    let tier_router = agents
        .delegation_manager
        .as_ref()
        .map(|delegation| delegation.get_tier_router());
    let degraded = phase.startup_notices.clone();
    let params = MemoryConsolidationParams {
        config: config.clone(),
        logger,
        memory_manager: phase
            .memory
            .clone()
            .map(|memory| memory as Rc<dyn ConsolidationMemory>),
        db: host.db.clone(),
        cached_embedding_provider: embedder,
        provider_manager: phase.provider_init.manager.clone(),
        learning_event_bus: bus_of_lessons.map(|bus| Rc::new(bus) as _),
        heartbeat_loop: loop_.clone(),
        daemon_context: context.clone(),
        tier_router,
        on_degraded: Some(Rc::new(move |notice: &str| {
            degraded.borrow_mut().push(notice.to_owned());
        })),
        env: (*host.env).clone(),
    };
    started(async move {
        Ok::<_, AppError>(initialize_memory_consolidation_stage(params, &Default::default()).await)
    })
    .await?;
    let params = DeploymentParams {
        config: config.clone(),
        logger,
        daemon_storage: heartbeat.daemon_storage.clone(),
        approval_queue: heartbeat.approval_queue.clone(),
        trigger_registry: heartbeat.trigger_registry.clone(),
        heartbeat_loop: loop_.clone(),
        daemon_event_bus: bus,
        task_manager: tasks.runtime.task_manager.clone(),
        daemon_context: context.clone(),
        host: (host.machine)().host,
        // `process.env` as it stands at each run, what the skills set included.
        env: {
            let machine = (host.machine)().host;
            Rc::new(move || machine.env().into_iter().collect())
        },
    };
    started(async move {
        Ok::<_, AppError>(initialize_deployment_stage(params, &Default::default()).await)
    })
    .await?;

    Ok(DaemonPhase {
        heartbeat,
        notification_router,
        digest_reporter,
        context,
        agents,
    })
}
