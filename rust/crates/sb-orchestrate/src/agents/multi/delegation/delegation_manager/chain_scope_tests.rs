//! `delegation-chain-scope.test.ts`: a strict chain governs sub-agents too. Where the original
//! stubs private methods, the real manager is configured so that the real methods answer the same.
#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::AppError;
use sb_contracts::agents::multi::delegation::delegation_types::{
    DelegationConfig, DelegationTypeConfig, ModelTier,
};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::config::subsystem_config_types::DelegationVerbosity;
use sb_contracts::core::event_bus::LearningEvent;
use sb_js::JsString;
use sb_log::runtime_paths::Env;
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_manager::{
    ProviderManager, ProviderManagerDeps, ProviderManagerOptions,
};
use sb_providers::agents::providers::provider_registry::ProviderCredential;
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_rt::Emit;

use super::{DelegationManager, DelegationManagerOptions, orchestrator_factory};
use crate::agents::multi::agent_budget_tracker::AgentBudgetTracker;
use crate::agents::multi::delegation::delegation_log::DelegationLog;
use crate::agents::multi::delegation::tier_router::TierRouter;

struct NoEvents;

impl Emit<LearningEvent> for NoEvents {
    fn emit(&self, _: &LearningEvent) {}
}

struct TierProvider;

#[async_trait::async_trait(?Send)]
impl IAIProvider for TierProvider {
    fn name(&self) -> String {
        "opencode".to_owned()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            vision: false,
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
        Err(AppError::new("no test here chats"))
    }
}

fn keys(names: &[&str]) -> Vec<(String, ProviderCredential)> {
    names
        .iter()
        .zip(["a", "b", "c"])
        .map(|(name, key)| {
            (
                (*name).to_owned(),
                ProviderCredential {
                    api_key: Some(["sink-", key].concat()),
                    ..ProviderCredential::default()
                },
            )
        })
        .collect()
}

const THREE: [&str; 3] = ["opencode", "opencode2", "openai"];

pub(super) struct Given {
    /// The network of the sub-agent's providers.
    pub(super) http: Option<Rc<dyn sb_net::net::Fetch>>,
    pub(super) types: Vec<DelegationTypeConfig>,
    pub(super) credentials: Vec<(String, ProviderCredential)>,
    pub(super) chain: &'static [&'static str],
    pub(super) exhaustive: bool,
    pub(super) tier_spec: &'static str,
    pub(super) preferences_db_path: Option<String>,
}

impl Default for Given {
    fn default() -> Self {
        Given {
            http: None,
            types: Vec::new(),
            credentials: keys(&THREE),
            chain: &[],
            exhaustive: false,
            tier_spec: "auto",
            preferences_db_path: None,
        }
    }
}

pub(super) struct Harness {
    pub(super) manager: Rc<DelegationManager>,
    db: sb_sqlite::Db,
    health: ProviderHealthRegistry,
    deps: ProviderDeps,
    _dir: tempfile::TempDir,
}

pub(super) fn harness(given: Given) -> Harness {
    let dir = tempfile::TempDir::new().unwrap();
    let scratch = dir.path().to_string_lossy().into_owned();
    let db = sb_sqlite::Db::spawn().unwrap();
    let storage = Rc::new(
        DaemonStorage::new(db.clone(), format!("{scratch}/daemon.db"))
            .with_strada_home(format!("{scratch}/home")),
    );
    storage.initialize().unwrap();
    let tracker = Rc::new(AgentBudgetTracker::new(storage.clone()));
    let handle = storage.get_database().unwrap();
    let log = DelegationLog::new(db.clone(), handle.clone()).unwrap();
    let tiers: Vec<(ModelTier, String)> = [
        ModelTier::Local,
        ModelTier::Cheap,
        ModelTier::Standard,
        ModelTier::Premium,
    ]
    .into_iter()
    .map(|tier| (tier, given.tier_spec.to_owned()))
    .collect();
    let env = Env::default();
    let health = ProviderHealthRegistry::new(Default::default(), env.clone());
    let mut deps = ProviderDeps {
        env: env.clone().into(),
        ..ProviderDeps::default()
    };
    if let Some(http) = given.http {
        deps.http = http;
    }
    let manager = DelegationManager::new(DelegationManagerOptions {
        authorized_paths_store: None,
        framework_prompt_generator: None,
        config: DelegationConfig {
            enabled: true,
            max_depth: 2.0,
            max_concurrent_per_parent: 3.0,
            tiers: tiers.clone(),
            types: given.types,
            verbosity: DelegationVerbosity::Quiet,
        },
        tier_router: Rc::new(TierRouter::new(&tiers, Some((db.clone(), handle))).unwrap()),
        delegation_log: log,
        event_bus: Rc::new(NoEvents),
        budget_tracker: tracker,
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
        provider_credentials: Some(given.credentials),
        provider_base_urls: None,
        provider_models: None,
        provider_response_timeout_ms: None,
        preferences_db_path: given.preferences_db_path,
        verified_local_providers: Vec::new(),
        provider_chain: given.chain.iter().map(|n| (*n).to_owned()).collect(),
        chain_is_exhaustive: given.exhaustive,
        workspace_lease_manager: None,
        provider_router: None,
        vault_registry: None,
        vault_write_hook_budget_ms: None,
        rag_pipeline: None,
        model_intelligence: None,
        get_agent_budget_cap: None,
        env,
        provider_deps: deps.clone(),
        provider_db: db.clone(),
        provider_health: health.clone(),
        create_orchestrator: orchestrator_factory(),
    });
    Harness {
        manager,
        db,
        health,
        deps,
        _dir: dir,
    }
}

/// The original's quiet logger: a real `ProviderManager` cannot build a provider without one.
pub(super) fn quiet_logger() {
    static LOGGER: std::sync::Once = std::sync::Once::new();
    LOGGER.call_once(|| {
        if sb_log::logger::get_logger().is_err() {
            let file = std::env::temp_dir().join(format!("chain-scope-{}.log", std::process::id()));
            // One logger per process, made by whichever test comes first: at "info", as the
            // agent manager's cases read info lines.
            sb_log::logger::create_logger_with_console(
                "info",
                &file.to_string_lossy(),
                Box::new(std::io::sink()),
            )
            .unwrap();
        }
    });
}

fn run(test: impl FnOnce() + 'static) {
    quiet_logger();
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        test();
    })
    .unwrap();
}

// describe: a strict chain governs sub-agents too

fn candidates(chain: &'static [&'static str], exhaustive: bool) -> Vec<String> {
    let h = harness(Given {
        chain,
        exhaustive,
        ..Given::default()
    });
    let mut names = h.manager.delegation_candidate_names();
    names.sort();
    names
}

fn every_provider() -> Vec<&'static str> {
    let mut all = THREE.to_vec();
    all.sort_unstable();
    all
}

#[test]
fn keeps_a_provider_outside_the_strict_chain_out_of_the_pool() {
    run(|| {
        assert_eq!(
            candidates(&["opencode", "opencode2"], true),
            ["opencode", "opencode2"]
        );
    });
}

#[test]
fn leaves_an_unpinned_deployment_exactly_as_it_was() {
    run(|| {
        assert_eq!(candidates(&[], false), every_provider());
        assert_eq!(candidates(&["opencode"], false), every_provider());
    });
}

#[test]
fn the_tier_map_does_not_outrank_the_chain_either_measured_live_2026_09_12_02_13() {
    run(|| {
        let h = harness(Given {
            credentials: keys(&["opencode", "openai"]),
            chain: &["opencode"],
            exhaustive: true,
            tier_spec: "openai:gpt-x",
            ..Given::default()
        });
        let type_config = DelegationTypeConfig {
            name: "code_review".to_owned(),
            tier: ModelTier::Standard,
            timeout_ms: 60_000.0,
            max_iterations: 6.0,
            system_prompt: None,
        };
        let resolved = h
            .manager
            .resolve_delegation_provider_config(ModelTier::Standard, &type_config)
            .unwrap();
        assert_eq!(resolved.name, "opencode");
    });
}

// describe: a delegated sub-agent's own ProviderManager obeys the strict chain

fn sub_agent_manager(
    prefs: &str,
    chain: &'static [&'static str],
    exhaustive: bool,
    tier_provider: &Rc<dyn IAIProvider>,
) -> (Harness, Rc<ProviderManager>) {
    let h = harness(Given {
        chain,
        exhaustive,
        preferences_db_path: Some(prefs.to_owned()),
        ..Given::default()
    });
    let built = h
        .manager
        .build_sub_agent_provider_manager(tier_provider.clone(), "opencode")
        .unwrap();
    (h, built)
}

/// Someone picked OpenAI in a chat; `set_preference` mirrors it to the brain-wide default.
fn pick_openai_elsewhere(
    h: &Harness,
    prefs: &str,
    tier_provider: &Rc<dyn IAIProvider>,
) -> Rc<ProviderManager> {
    let main = ProviderManager::new(
        ProviderManagerOptions {
            default_provider: tier_provider.clone(),
            credentials: keys(&THREE),
            model_overrides: Some(Vec::new()),
            preferences_db_path: Some(prefs.to_owned()),
            default_provider_order: vec!["opencode".to_owned(), "opencode2".to_owned()],
            ollama_base_url: None,
            base_url_overrides: None,
            provider_response_timeout_ms: None,
            chain_is_exhaustive: true,
        },
        ProviderManagerDeps {
            db: h.db.clone(),
            providers: h.deps.clone(),
            health: h.health.clone(),
        },
    )
    .unwrap();
    main.set_preference("web-chat-1", "openai", None, None)
        .unwrap();
    main
}

fn delegate_under(
    chain: &'static [&'static str],
    exhaustive: bool,
    check: impl FnOnce(&Rc<ProviderManager>, &Rc<dyn IAIProvider>) + 'static,
) {
    run(move || {
        let prefs_dir = tempfile::TempDir::new().unwrap();
        let prefs = prefs_dir.path().to_string_lossy().into_owned();
        let tier_provider: Rc<dyn IAIProvider> = Rc::new(TierProvider);
        let main_side = harness(Given::default());
        let main = pick_openai_elsewhere(&main_side, &prefs, &tier_provider);
        let (_h, pm) = sub_agent_manager(&prefs, chain, exhaustive, &tier_provider);
        check(&pm, &tier_provider);
        pm.shutdown();
        main.shutdown();
    });
}

#[test]
fn routes_the_delegate_s_chat_on_the_chain_not_on_a_brain_wide_default_outside_it() {
    delegate_under(&["opencode", "opencode2"], true, |pm, tier_provider| {
        let routed = pm.get_provider("delegation-sub-1").unwrap();
        assert!(
            Rc::ptr_eq(&routed, tier_provider),
            "routed on {}",
            routed.name()
        );
        assert!(!pm.allows_provider("openai"));
        assert!(pm.allows_provider("opencode2"));
    });
}

#[test]
fn leaves_a_deployment_without_a_strict_chain_exactly_as_it_was() {
    delegate_under(&["opencode"], false, |pm, tier_provider| {
        let routed = pm.get_provider("delegation-sub-1").unwrap();
        assert!(!Rc::ptr_eq(&routed, tier_provider));
        assert!(pm.allows_provider("openai"));
    });
}
