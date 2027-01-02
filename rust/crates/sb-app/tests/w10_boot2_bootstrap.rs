//! `src/core/bootstrap.test.ts`: the cases no W10-BOOT1 test checks in full. The memory boot runs
//! over a recording `MemoryBootDeps`; the provider boot over a given preflight and resolver and a
//! fake `fetch` that never leaves the process. No program is started.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod w10_boot1_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_app::core::bootstrap_memory::{BootAgentDb, BootMemory, MemoryBootDeps, initialize_memory};
use sb_app::core::bootstrap_providers::{
    EmbeddingSource, EmbeddingSourceResult, ProviderBootDeps, initialize_ai_provider,
    is_transient_embedding_verification_error, resolve_and_cache_embeddings,
};
use sb_app::core::bootstrap_stages::bootstrap_stages_types::{
    BootstrapEmbeddingStatus, EmbeddingState,
};
use sb_app::core::response_provider_preflight::{
    Preflight, ResponseProviderPreflightFailure, ResponseProviderPreflightResult,
};
use sb_config::config::config_types::Config;
use sb_config::config::config_types::types::memory::MemoryBackend;
use sb_contracts::AppError;
use sb_contracts::memory::manager::{IMemoryManager, MemoryDecayConfig};
use sb_contracts::memory::unified::unified_memory_interface::{
    MigrationStatus, UnifiedMemoryConfig,
};
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_contracts::rag::types::{EmbeddingBatch, EmbeddingUsage};
use sb_js::JsString;
use sb_js::json::Value;
use sb_log::Level;
use sb_log::logger::create_logger;
use sb_memory::memory::file_memory_manager::FileMemoryManager;
use sb_memory::memory::unified::agentdb_vector::ReEmbedResult;
use sb_net::net::{Fetch, RequestInit, Response, Thrown};
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_providers::common::cli_process::{SpawnSync, SyncOptions, SyncResult};
use sb_replay::TempDir;
use sb_rt::{Task, start};
use w10_boot1_support::{Log, base_config, resolved, strings};

fn done<T: Clone + 'static>(value: T) -> Task<T> {
    start(async move { value })
}

// ── initializeMemory ────────────────────────────────────────────────────────

#[derive(Default)]
struct World {
    created: RefCell<Vec<UnifiedMemoryConfig>>,
    init_error: Cell<bool>,
    migrated_from: RefCell<Vec<String>>,
    migration_error: Cell<bool>,
    files_opened: Cell<usize>,
    file_error: Cell<bool>,
}

struct Agent(Rc<World>, Rc<dyn IMemoryManager>);

impl BootAgentDb for Agent {
    fn initialize(&self) -> Task<Result<(), AppError>> {
        done(if self.0.init_error.get() {
            Err(AppError::new("init failed"))
        } else {
            Ok(())
        })
    }
    fn shutdown(&self) -> Task<Result<(), AppError>> {
        done(Ok(()))
    }
    fn start_auto_tiering(&self, _: f64, _: f64, _: f64) -> Result<(), AppError> {
        Ok(())
    }
    fn set_decay_config(&self, _: MemoryDecayConfig) {}
    fn start_decay(&self, _: f64) {}
    fn re_embed_hash_entries(&self) -> Option<Task<Result<ReEmbedResult, AppError>>> {
        None
    }
    fn run_migration(&self, from: String) -> Task<Result<Option<MigrationStatus>, AppError>> {
        self.0.migrated_from.borrow_mut().push(from);
        done(if self.0.migration_error.get() {
            Err(AppError::new("migration exploded"))
        } else {
            Ok(None)
        })
    }
    fn boot_memory(&self) -> BootMemory {
        BootMemory {
            manager: self.1.clone(),
            agentdb: None,
        }
    }
}

struct Booted {
    world: Rc<World>,
    log: Log,
    /// What stands for the AgentDB adapter and for the file memory.
    adapter: Rc<dyn IMemoryManager>,
    file: Rc<dyn IMemoryManager>,
    _folder: TempDir,
}

impl Booted {
    fn new(world: World) -> Self {
        let folder = TempDir::new().unwrap();
        let manager = |name: &str| {
            let path = format!("{}/{name}", folder.path());
            Rc::new(FileMemoryManager::new(&path, None)) as Rc<dyn IMemoryManager>
        };
        Self {
            world: Rc::new(world),
            log: Log::new(),
            adapter: manager("adapter"),
            file: manager("file"),
            _folder: folder,
        }
    }

    fn initialize(&self, config: Config) -> Option<Rc<dyn IMemoryManager>> {
        let (create, open) = (self.world.clone(), self.world.clone());
        let (adapter, file) = (self.adapter.clone(), self.file.clone());
        let deps = Rc::new(MemoryBootDeps {
            create_agentdb: Box::new(move |config| {
                create.created.borrow_mut().push(config);
                Rc::new(Agent(create.clone(), adapter.clone())) as Rc<dyn BootAgentDb>
            }),
            open_file_memory: Box::new(move |_| {
                open.files_opened.set(open.files_opened.get() + 1);
                done(if open.file_error.get() {
                    Err(AppError::new("file init failed"))
                } else {
                    Ok(file.clone())
                })
            }),
            hnsw_available: Box::new(|| true),
        });
        let logger = self.log.logger;
        let out = Rc::new(RefCell::new(None));
        let into = out.clone();
        sb_rt::run(async move {
            let memory = initialize_memory(Rc::new(config), logger, None, deps).await;
            *into.borrow_mut() = memory.map(|m| m.manager);
        })
        .unwrap();
        out.take()
    }

    fn is(&self, got: &Option<Rc<dyn IMemoryManager>>, wanted: &Rc<dyn IMemoryManager>) -> bool {
        got.as_ref()
            .is_some_and(|got| std::ptr::addr_eq(Rc::as_ptr(got), Rc::as_ptr(wanted)))
    }

    fn warned(&self, part: &str) -> bool {
        self.log
            .messages(Level::Warn)
            .iter()
            .any(|m| m.contains(part))
    }
}

/// `createTestConfig()` of the original.
fn memory_config() -> (TempDir, Config) {
    let folder = TempDir::new().unwrap();
    let mut config = base_config(&resolved(&folder));
    config.memory.enabled = true;
    config.memory.backend = MemoryBackend::Agentdb;
    config.memory.db_path = "/tmp/test-memory".to_owned();
    config.memory.unified.dimensions = 768.0;
    config.memory.unified.auto_tiering = false;
    config.memory.unified.tier_limits.working = 50.0;
    config.memory.unified.tier_limits.ephemeral = 500.0;
    config.memory.unified.tier_limits.persistent = 5000.0;
    config.memory.unified.ephemeral_ttl_hours = 24.0;
    (folder, config)
}

#[test]
fn passes_the_configured_values_to_the_agent_db_it_builds() {
    let (_folder, config) = memory_config();
    let booted = Booted::new(World::default());
    booted.initialize(config);

    let created = booted.world.created.borrow();
    assert_eq!(created.len(), 1);
    let agentdb = &created[0];
    assert_eq!(
        agentdb.db_path,
        sb_js::path::join(&["/tmp/test-memory", "agentdb"])
    );
    assert_eq!(agentdb.dimensions, 768.0);
    assert!(!agentdb.enable_auto_tiering);
    assert_eq!(agentdb.max_entries_per_tier.working, 50.0);
    assert_eq!(agentdb.max_entries_per_tier.ephemeral, 500.0);
    assert_eq!(agentdb.max_entries_per_tier.persistent, 5000.0);
    assert_eq!(agentdb.ephemeral_ttl_ms, 86_400_000.0);
}

#[test]
fn a_file_memory_that_cannot_initialize_leaves_the_boot_without_memory() {
    let (_folder, mut config) = memory_config();
    config.memory.backend = MemoryBackend::File;
    let world = World::default();
    world.file_error.set(true);
    let booted = Booted::new(world);

    assert!(booted.initialize(config).is_none());
    assert!(booted.warned("FileMemoryManager initialization failed"));
}

#[test]
fn migrates_the_legacy_memory_from_the_memory_path_after_agent_db_starts() {
    let (_folder, config) = memory_config();
    let booted = Booted::new(World::default());
    booted.initialize(config);
    assert_eq!(*booted.world.migrated_from.borrow(), ["/tmp/test-memory"]);
}

#[test]
fn a_migration_with_nothing_to_move_is_not_reported() {
    let (_folder, config) = memory_config();
    let booted = Booted::new(World::default());
    let memory = booted.initialize(config);

    assert!(booted.is(&memory, &booted.adapter));
    assert_eq!(booted.world.migrated_from.borrow().len(), 1);
    assert!(
        !booted
            .log
            .messages(Level::Info)
            .iter()
            .any(|m| m.contains("Legacy memory migration completed"))
    );
}

#[test]
fn a_failed_migration_does_not_block_the_memory_boot() {
    let (_folder, config) = memory_config();
    let world = World::default();
    world.migration_error.set(true);
    let booted = Booted::new(world);
    let memory = booted.initialize(config);

    assert!(booted.is(&memory, &booted.adapter));
    let warned = booted.log.lines(
        Level::Warn,
        "Legacy memory migration failed, continuing with empty AgentDB",
    );
    assert_eq!(
        warned[0].get("error"),
        Some(&Value::from("migration exploded"))
    );
}

#[test]
fn the_file_backend_migrates_nothing() {
    let (_folder, mut config) = memory_config();
    config.memory.backend = MemoryBackend::File;
    let booted = Booted::new(World::default());
    let memory = booted.initialize(config);

    assert!(booted.is(&memory, &booted.file));
    assert!(booted.world.migrated_from.borrow().is_empty());
}

#[test]
fn a_fallback_to_the_file_memory_migrates_nothing() {
    let (_folder, config) = memory_config();
    let world = World::default();
    world.init_error.set(true);
    let booted = Booted::new(world);
    let memory = booted.initialize(config);

    assert!(booted.is(&memory, &booted.file));
    assert!(booted.world.migrated_from.borrow().is_empty());
}

// ── isTransientEmbeddingVerificationError ───────────────────────────────────

#[test]
fn the_original_s_network_messages_are_transient() {
    for message in [
        "fetch failed",
        "Gemini API error 503: upstream unavailable",
        "request timed out",
    ] {
        assert!(
            is_transient_embedding_verification_error(message),
            "{message}"
        );
    }
}

#[test]
fn the_original_s_auth_and_model_messages_are_not_transient() {
    for message in [
        "OpenAI API error 401: invalid_api_key",
        "OpenAI API error 403: permission denied",
        "OpenAI API error 404: model not found",
    ] {
        assert!(
            !is_transient_embedding_verification_error(message),
            "{message}"
        );
    }
}

// ── resolveAndCacheEmbeddings and initializeAIProvider ──────────────────────

fn settled<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

struct Offline;

impl Fetch for Offline {
    fn fetch(&self, url: &str, _: RequestInit) -> Task<Result<Response, Thrown>> {
        // Ollama's probe: nothing listens.
        let _ = url;
        settled(Err(Thrown::type_error("not reachable")))
    }
}

struct NoPrograms;

impl SpawnSync for NoPrograms {
    fn spawn_sync(
        &self,
        _command: &str,
        _args: &[&str],
        _options: SyncOptions,
    ) -> Result<SyncResult, AppError> {
        Ok(SyncResult {
            status: Some(1),
            ..SyncResult::default()
        })
    }
}

struct Providers {
    folder: TempDir,
    config: Config,
    log: Log,
}

impl Providers {
    fn new() -> Self {
        // The providers and the embedding cache ask for the process's logger.
        static LOGS: std::sync::OnceLock<TempDir> = std::sync::OnceLock::new();
        let logs = LOGS.get_or_init(|| TempDir::new().unwrap());
        create_logger("error", &format!("{}/log.txt", logs.path())).unwrap();
        let folder = TempDir::new().unwrap();
        let config = base_config(&resolved(&folder));
        Self {
            folder,
            config,
            log: Log::new(),
        }
    }

    fn embeddings(&self, source: EmbeddingSource) -> (bool, BootstrapEmbeddingStatus) {
        let (config, logger) = (self.config.clone(), self.log.logger);
        let http: Rc<dyn Fetch> = Rc::new(Offline);
        sb_rt::run(async move {
            let result = resolve_and_cache_embeddings(&config, &source, &http, logger).await;
            (result.cached_provider.is_some(), result.status)
        })
        .unwrap()
    }

    /// The boot's error code, or its notices; and the names each preflight was asked about.
    fn boot(
        &self,
        answers: Vec<(&[&str], &[&str])>,
    ) -> (Result<Vec<String>, AppError>, Vec<Vec<String>>) {
        let answers: Vec<ResponseProviderPreflightResult> = answers
            .into_iter()
            .map(|(passed, failed)| ResponseProviderPreflightResult {
                passed_provider_ids: passed.iter().map(|p| (*p).to_owned()).collect(),
                failures: failed
                    .iter()
                    .map(|id| ResponseProviderPreflightFailure {
                        provider_id: (*id).to_owned(),
                        provider_name: (*id).to_owned(),
                        detail: "health check failed".to_owned(),
                    })
                    .collect(),
            })
            .collect();
        let asked: Rc<RefCell<Vec<Vec<String>>>> = Rc::default();
        let calls = asked.clone();
        let preflight: Preflight = Rc::new(move |names, _, _, _| {
            let at = calls.borrow().len();
            calls.borrow_mut().push(names);
            let next = answers[at.min(answers.len() - 1)].clone();
            Box::pin(async move { Ok(next) })
        });
        let env = sb_log::runtime_paths::Env::from([("HOME".to_owned(), resolved(&self.folder))]);
        let deps = ProviderBootDeps {
            providers: ProviderDeps {
                http: Rc::new(Offline),
                env: env.clone().into(),
                spawn_sync: Rc::new(NoPrograms),
            },
            health: ProviderHealthRegistry::new(PartialHealthConfig::default(), env),
            db: sb_sqlite::Db::spawn().unwrap(),
            preflight,
        };
        let (config, logger) = (self.config.clone(), self.log.logger);
        let result = sb_rt::run(async move {
            let result = initialize_ai_provider(&config, &deps, logger).await?;
            if let Some(served) = &result.served {
                served.catalog.stop_auto_refresh();
            }
            Ok(result.notices.clone())
        })
        .unwrap();
        let asked = asked.borrow().clone();
        (result, asked)
    }
}

struct Embedder;

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Embedder {
    fn name(&self) -> String {
        "Gemini:gemini-embedding-2-preview".to_owned()
    }
    fn dimensions(&self) -> f64 {
        3072.0
    }
    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        Ok(EmbeddingBatch {
            embeddings: texts.iter().map(|_| vec![0.1; 3072]).collect(),
            usage: EmbeddingUsage {
                total_tokens: 1.0,
                prompt_tokens: None,
            },
            model: None,
            dimensions: Some(3072.0),
        })
    }
}

#[test]
fn keeps_embeddings_active_for_memory_when_rag_is_disabled() {
    let mut providers = Providers::new();
    providers.config.memory.enabled = true;
    providers.config.rag.enabled = false;
    providers.config.gemini_api_key = Some("gemini-key".to_owned());
    providers.config.provider_chain = Some("kimi".to_owned());
    let resolved_times = Rc::new(Cell::new(0));
    let times = resolved_times.clone();

    let (cached, status) = providers.embeddings(Rc::new(move |_| {
        times.set(times.get() + 1);
        Ok(Some(EmbeddingSourceResult {
            provider: Rc::new(Embedder),
            source: "auto-fallback:gemini".to_owned(),
        }))
    }));

    assert_eq!(resolved_times.get(), 1);
    assert!(cached);
    assert_eq!(status.state, EmbeddingState::Active);
    assert!(!status.rag_enabled);
    assert_eq!(status.configured_provider, "auto");
    assert_eq!(
        status.resolved_provider_name.as_deref(),
        Some("Gemini:gemini-embedding-2-preview")
    );
    assert_eq!(
        status.resolution_source.as_deref(),
        Some("auto-fallback:gemini")
    );
    assert_eq!(status.active_dimensions, Some(3072.0));
    assert!(!status.using_hash_fallback);
}

#[test]
fn disables_embeddings_only_when_both_rag_and_memory_are_disabled() {
    let mut providers = Providers::new();
    providers.config.memory.enabled = false;
    providers.config.rag.enabled = false;

    let (cached, status) = providers.embeddings(Rc::new(|_| panic!("nothing is resolved")));

    assert!(!cached);
    assert_eq!(status.state, EmbeddingState::Disabled);
    assert!(!status.rag_enabled);
    assert!(status.using_hash_fallback);
    assert_eq!(
        status.notice.as_deref(),
        Some("RAG and semantic memory are disabled by configuration")
    );
}

/// The notice of a boot with memory and RAG on and no embedding provider resolved.
fn unresolved(chain: &str) -> String {
    let mut providers = Providers::new();
    providers.config.memory.enabled = true;
    providers.config.rag.enabled = true;
    providers.config.provider_chain = Some(chain.to_owned());
    let (cached, status) = providers.embeddings(Rc::new(|_| Ok(None)));
    assert!(!cached);
    assert!(status.using_hash_fallback);
    status.notice.unwrap()
}

#[test]
fn says_what_to_configure_when_the_chain_has_no_embedding_provider() {
    let notice = unresolved("kimi");
    for part in [
        "PROVIDER_CHAIN only contains non-embedding providers (kimi)",
        "Configure an embedding-capable provider such as Gemini",
    ] {
        assert!(notice.contains(part), "{notice}");
    }
}

#[test]
fn names_the_missing_credential_of_an_embedding_provider_in_the_chain() {
    let notice = unresolved("gemini,kimi");
    for part in [
        "embedding-capable providers in PROVIDER_CHAIN are missing credentials (gemini)",
        "GEMINI_API_KEY",
    ] {
        assert!(notice.contains(part), "{notice}");
    }
}

#[test]
fn rejects_a_chain_with_a_member_that_has_no_credential() {
    let mut providers = Providers::new();
    providers.config.provider_chain = Some("kimi,gemini".to_owned());
    providers.config.gemini_api_key = Some("gem-key".to_owned());

    let (result, _) = providers.boot(vec![(&["gemini"], &[])]);

    assert_eq!(result.unwrap_err().code.as_deref(), Some("NO_AI_PROVIDER"));
}

#[test]
fn rejects_a_chain_that_fails_preflight_instead_of_falling_back_silently() {
    let mut providers = Providers::new();
    providers.config.provider_chain = Some("kimi".to_owned());
    providers.config.kimi_api_key = Some("kimi-key".to_owned());
    providers.config.gemini_api_key = Some("gem-key".to_owned());

    let (result, _) = providers.boot(vec![(&[], &["kimi"])]);

    assert_eq!(
        result.unwrap_err().code.as_deref(),
        Some("NO_HEALTHY_AI_PROVIDER")
    );
    // No chain was built.
    assert!(
        providers
            .log
            .lines(Level::Info, "AI provider chain initialized")
            .is_empty()
    );
}

#[test]
fn appends_the_other_keyed_providers_as_fallbacks() {
    let mut providers = Providers::new();
    providers.config.provider_chain = Some("kimi".to_owned());
    providers.config.kimi_api_key = Some("kimi-key".to_owned());
    providers.config.deepseek_api_key = Some("ds-key".to_owned());
    providers.config.gemini_api_key = Some("gem-key".to_owned());

    let (result, asked) = providers.boot(vec![(&["kimi"], &[]), (&["deepseek", "gemini"], &[])]);

    assert_eq!(asked.len(), 2);
    assert!(asked[1].iter().any(|n| n == "deepseek"));
    assert!(asked[1].iter().any(|n| n == "gemini"));
    let first = providers
        .log
        .lines(Level::Info, "AI provider chain initialized");
    assert_eq!(first.len(), 1);
    let last = providers
        .log
        .lines(Level::Warn, "AI provider chain with auto-fallbacks");
    assert_eq!(
        last[0].get("chain"),
        Some(&strings(&["kimi", "deepseek", "gemini"]))
    );
    assert!(
        result
            .unwrap()
            .iter()
            .any(|n| n == "Auto-appended fallback providers: deepseek, gemini")
    );
}
