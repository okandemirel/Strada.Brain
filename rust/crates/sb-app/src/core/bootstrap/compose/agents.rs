//! `bootstrap.ts` 1563-1700: the orchestrator, its framework prompt and the tool chains.

use std::cell::RefCell;
use std::rc::Rc;

use sb_agent::agents::orchestrator::{Orchestrator, OrchestratorOptions, WorkerToolMetadata};
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::core::bootstrap_disposables::BootstrapDisposables as _;
use sb_contracts::core::tool_registry_types::ToolMetadata;
use sb_contracts::learning::chains::chain_types::CompositeMetadata;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::Object;
use sb_learning::learning::chains::chain_manager::{AddToolMetadata, ChainToolHost};
use sb_learning::learning::chains::tool::ToolRegistry as ChainToolRegistry;
use sb_log::logger::Logger;
use sb_records::tasks::chat_work_store::chat_work_store;
use sb_toolset::core::tool_registry::{PartialToolMetadata, ToolRegistry};
use sb_turn::agents::orchestrator_write_gate::ChatWork;

use super::host::BootHost;
use super::intelligence::{LateGenerator, RunDependencies};
use super::providers::ProvidersPhase;
use super::tools::ToolsPhase;
use super::vaults::VaultsPhase;
use crate::core::bootstrap::framework_sync::wire_framework_prompt_generator;
use crate::core::bootstrap_stages::stage_goals::{ToolChainParams, initialize_tool_chain_stage};
use crate::core::bootstrap_stages::stage_runtime::task_runtime::CommandChannel;
use crate::core::bootstrap_wiring::BootstrapDisposables;
use crate::core::promise::{resolved, started};

/// The tool registry as the chain tools register in it and run their steps.
struct ChainRegistry(Rc<ToolRegistry>);

impl ChainToolRegistry for ChainRegistry {
    fn has(&self, name: &JsString) -> bool {
        self.0.has(&name.to_string_lossy())
    }

    fn get(&self, name: &JsString) -> Option<Rc<dyn ITool>> {
        self.0.get(&name.to_string_lossy())
    }

    fn get_metadata(&self, name: &JsString) -> Option<ToolMetadata> {
        self.0.get_metadata(&name.to_string_lossy())
    }

    fn register_or_update(
        &self,
        tool: Rc<dyn ITool>,
        metadata: CompositeMetadata,
    ) -> Result<(), AppError> {
        self.0
            .register_or_update(
                tool,
                Some(PartialToolMetadata {
                    name: None,
                    description: None,
                    category: Some(metadata.category),
                    dangerous: Some(metadata.dangerous),
                    requires_confirmation: Some(metadata.requires_confirmation),
                    read_only: Some(metadata.read_only),
                    read_only_inferred: None,
                    dependencies: None,
                    control_plane_only: Some(metadata.control_plane_only),
                    requires_bridge: Some(metadata.requires_bridge),
                    installed: None,
                    available: None,
                    availability_reason: None,
                }),
            )
            .map_err(|e| AppError::new(e.to_string()))
    }

    fn unregister(&self, name: &JsString) -> bool {
        self.0.unregister(&name.to_string_lossy())
    }

    fn execute(
        &self,
        name: &JsString,
        input: Object,
        context: ToolContext,
    ) -> LocalFuture<'static, Result<ToolExecutionResult, AppError>> {
        let registry = self.0.clone();
        let name = name.to_string_lossy();
        Box::pin(async move { registry.execute(&name, input, context).await })
    }
}

/// The orchestrator as the chain manager adds its composite tools to it.
struct ChainHost(Rc<Orchestrator>);

impl ChainToolHost for ChainHost {
    fn add_tool(
        &self,
        tool: Rc<dyn ITool>,
        metadata: Option<AddToolMetadata>,
    ) -> Result<(), AppError> {
        let metadata = metadata.map(|metadata| WorkerToolMetadata {
            read_only: Some(metadata.read_only),
            control_plane_only: metadata.control_plane_only,
            requires_bridge: metadata.requires_bridge,
            available: None,
            availability_reason: None,
        });
        self.0
            .add_tool(tool, metadata)
            .map_err(|error| error.into_app_error())
    }

    fn remove_tool(&self, name: &JsString) -> Result<(), AppError> {
        self.0.remove_tool(&name.to_string_lossy());
        Ok(())
    }
}

pub struct OrchestratorPhase {
    pub chain_manager: Option<Rc<sb_learning::learning::chains::chain_manager::ChainManager>>,
    pub orchestrator: Rc<Orchestrator>,
    pub chat_work: ChatWork,
}

/// Runs from the orchestrator to the tool chain stage.
#[allow(clippy::too_many_arguments)]
pub async fn compose_orchestrator(
    phase: &ProvidersPhase,
    vaults: &VaultsPhase,
    tools: &ToolsPhase,
    run: &RunDependencies,
    live_metadata: Rc<RefCell<hashlink::LinkedHashMap<String, WorkerToolMetadata>>>,
    host: &Rc<BootHost>,
    disposables: &Rc<BootstrapDisposables>,
    framework: LateGenerator,
    logger: &'static Logger,
) -> Result<OrchestratorPhase, AppError> {
    let config = &phase.config;
    let db = host.db.clone();
    let chat_work: ChatWork =
        Rc::new(move || chat_work_store(&db).map_err(|e| AppError::new(e.to_string())));

    let mut options = OrchestratorOptions::new(
        phase.provider_init.manager.clone(),
        phase.tool_registry.get_all_tools(),
        Rc::new(CommandChannel(phase.channel.clone())),
        config.unity_project_path.clone(),
        host.provider_health.clone(),
    );
    run.shared.apply(&mut options);
    options.read_only = config.security.read_only_mode;
    options.require_confirmation = config.security.require_edit_confirmation;
    options.memory_manager = phase.memory.as_ref().map(|memory| memory.manager.clone());
    options.rag_pipeline = phase.rag_pipeline.clone();
    options.default_language = Some(config.language.as_str().to_owned());
    options.stream_initial_timeout_ms = Some(config.llm_stream_initial_timeout_ms);
    options.stream_stall_timeout_ms = Some(config.llm_stream_stall_timeout_ms);
    options.streaming_enabled = Some(config.streaming_enabled);
    options.strada_deps = Some((*phase.strada_deps).clone());
    options.strada_config = Some(config.strada.clone());
    options.goal_decomposer = tools.goals.goal_decomposer.clone();
    options.interrupted_goal_trees = tools.goals.interrupted_goal_trees.clone();
    options.get_identity_state = phase
        .runtime_state
        .identity_manager
        .clone()
        .map(|identity| Rc::new(move || identity.borrow().get_state()) as _);
    options.crash_recovery_context = tools.goals.crash_context.clone();
    options.re_retrieval_config = Some(config.re_retrieval.clone());
    options.embedding_provider = phase
        .cached_embedding_provider
        .clone()
        .map(|provider| provider as _);
    options.soul_loader = Some(run.session.soul_loader.clone());
    options.dm_policy = Some(run.session.dm_policy.clone());
    options.session_summarizer = run.session.session_summarizer.clone();
    options.user_profile_store = run.session.user_profile_store.clone();
    options.task_execution_store = run.session.task_execution_store.clone();
    options.live_tool_metadata = Some(live_metadata);
    options.vault_registry = Some(vaults.vault_registry.clone());
    options.vault_write_hook_budget_ms = Some(config.vault.write_hook_budget_ms);
    options.provider_router = run.intelligence.provider_router.clone();
    options.memory_db_path = Some(config.memory.db_path.clone());
    options.supervisor_brain = run
        .supervisor
        .supervisor_brain
        .clone()
        .map(|brain| brain as _);
    options.env = Some(Rc::new(host.process_env()));
    options.chat_work = Some(chat_work.clone());
    let orchestrator = Orchestrator::new(options).map_err(|error| error.into_app_error())?;

    let wired = orchestrator.clone();
    let slot = wire_framework_prompt_generator(
        &phase.framework,
        Rc::new(move |generator| {
            wired
                .set_framework_prompt_generator(generator)
                .map_err(|error| error.into_app_error())
        }),
        phase.startup_notices.clone(),
        logger,
    );
    *framework.borrow_mut() = Some(slot);

    let learning = &phase.learning;
    let params = ToolChainParams {
        config: config.clone(),
        logger,
        learning_storage: learning.storage.clone(),
        learning_event_bus: learning.event_bus.clone(),
        learning_queue: learning.learning_queue.as_deref().cloned(),
        learning_pipeline: learning.pipeline.clone(),
        tool_registry: Rc::new(ChainRegistry(phase.tool_registry.clone())),
        provider_manager: phase.provider_init.manager.clone(),
        orchestrator: Rc::new(ChainHost(orchestrator.clone())),
    };
    let chains =
        started(async move { initialize_tool_chain_stage(params, &Default::default()).await })
            .await;
    let chain_manager = chains.chain_manager;
    if let Some(manager) = chain_manager.clone() {
        disposables.push(
            "chainManager",
            Box::new(move || {
                manager.stop();
                resolved(Ok(()))
            }),
        );
    }

    Ok(OrchestratorPhase {
        chain_manager,
        orchestrator,
        chat_work,
    })
}
