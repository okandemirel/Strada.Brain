//! A real `DelegationManager` over real stores in a directory of the case.

#![allow(dead_code, clippy::unwrap_used)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::agents::multi::delegation::delegation_types::{
    DelegationConfig, DelegationTypeConfig, ModelTier,
};
use sb_contracts::config::subsystem_config_types::DelegationVerbosity;
use sb_contracts::core::event_bus::LearningEvent;
use sb_orchestrate::agents::multi::agent_budget_tracker::AgentBudgetTracker;
use sb_orchestrate::agents::multi::delegation::delegation_log::DelegationLog;
use sb_orchestrate::agents::multi::delegation::delegation_manager::{
    DelegationManager, DelegationManagerOptions, orchestrator_factory,
};
use sb_orchestrate::agents::multi::delegation::tier_router::TierRouter;
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_registry::ProviderCredential;
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_rt::Emit;

use super::w10_boot1b_support::TempDir;

struct NoEvents;

impl Emit<LearningEvent> for NoEvents {
    fn emit(&self, _: &LearningEvent) {}
}

pub fn manager(
    dir: &TempDir,
    credentials: Vec<(String, ProviderCredential)>,
    chain: Vec<String>,
    deps: ProviderDeps,
    health: ProviderHealthRegistry,
) -> Rc<DelegationManager> {
    let scratch = dir.path();
    let db = sb_sqlite::Db::spawn().unwrap();
    let storage = Rc::new(
        DaemonStorage::new(db.clone(), dir.join("daemon.db")).with_strada_home(dir.join("home")),
    );
    storage.initialize().unwrap();
    let handle = storage.get_database().unwrap();
    let log = DelegationLog::new(db.clone(), handle.clone()).unwrap();
    let tiers: Vec<(ModelTier, String)> = Vec::new();
    DelegationManager::new(DelegationManagerOptions {
        authorized_paths_store: None,
        framework_prompt_generator: None,
        config: DelegationConfig {
            enabled: true,
            max_depth: 2.0,
            max_concurrent_per_parent: 3.0,
            tiers: tiers.clone(),
            types: Vec::<DelegationTypeConfig>::new(),
            verbosity: DelegationVerbosity::Quiet,
        },
        tier_router: Rc::new(TierRouter::new(&tiers, Some((db.clone(), handle))).unwrap()),
        delegation_log: log,
        event_bus: Rc::new(NoEvents),
        budget_tracker: Rc::new(AgentBudgetTracker::new(storage.clone())),
        project_path: scratch,
        read_only: false,
        default_language: None,
        stream_initial_timeout_ms: None,
        stream_stall_timeout_ms: None,
        streaming_enabled: None,
        strada_deps: StradaDepsStatus::default(),
        strada_config: None,
        parent_tools: Vec::new(),
        tool_metadata_by_name: Rc::new(RefCell::default()),
        shared_orchestrator_deps: Default::default(),
        api_keys: HashMap::new(),
        provider_credentials: Some(credentials),
        provider_base_urls: None,
        provider_models: None,
        provider_response_timeout_ms: None,
        preferences_db_path: Some(dir.join("sub-prefs")),
        verified_local_providers: Vec::new(),
        provider_chain: chain,
        chain_is_exhaustive: false,
        workspace_lease_manager: None,
        provider_router: None,
        vault_registry: None,
        vault_write_hook_budget_ms: None,
        rag_pipeline: None,
        model_intelligence: None,
        get_agent_budget_cap: None,
        env: Default::default(),
        provider_deps: deps,
        provider_db: db,
        provider_health: health,
        create_orchestrator: orchestrator_factory(),
    })
}
