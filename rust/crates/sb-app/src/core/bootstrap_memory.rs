//! Memory backend boot: AgentDB, the file fallback and the legacy migration.

use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use sb_config::config::config_types::Config;
use sb_config::config::config_types::types::memory::MemoryBackend;
use sb_contracts::AppError;
use sb_contracts::memory::manager::{DecayLambdas, IMemoryManager, MemoryDecayConfig};
use sb_contracts::memory::unified::unified_memory_interface::MigrationStatus;
use sb_contracts::memory::unified::unified_memory_interface::{
    EmbeddingBatchFn, EmbeddingFn, MaxEntriesPerTier, MemoryEmbeddingConfig, UnifiedMemoryConfig,
    default_memory_config,
};
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_js::JsString;
use sb_js::json::Value;
use sb_js::number::number_to_string;
use sb_log::Meta;
use sb_log::logger::Logger;
use sb_memory::memory::file_memory_manager::FileMemoryManager;
use sb_memory::memory::unified::agentdb_adapter::AgentDbAdapter;
use sb_memory::memory::unified::agentdb_memory::AgentDbMemory;
use sb_memory::memory::unified::agentdb_vector::{ReEmbedOptions, ReEmbedResult};
use sb_memory::memory::unified::migration::run_automatic_migration;
use sb_retrieval::rag::embeddings::embedding_cache::CachedEmbeddingProvider;
use sb_retrieval::rag::hnsw::hnsw_vector_store::is_hnsw_available;
use sb_rt::{Task, start};
use sb_sqlite::Db;

/// What an embedding provider may expose about its identity. `describe_identity` is the
/// strongest (the provider names itself), then a model id or model. A wrapper answers with the
/// provider it hides.
pub trait EmbeddingIdentitySource {
    fn identity_name(&self) -> Option<String> {
        None
    }
    fn identity_dimensions(&self) -> f64 {
        f64::NAN
    }
    /// `None` also stands for a describer that throws.
    fn describe_identity(&self) -> Option<String> {
        None
    }
    fn model_id(&self) -> Option<String> {
        None
    }
    fn model(&self) -> Option<String> {
        None
    }
    fn wrapped(&self) -> Option<&dyn EmbeddingIdentitySource> {
        None
    }
}

impl EmbeddingIdentitySource for CachedEmbeddingProvider {
    fn identity_name(&self) -> Option<String> {
        Some(IEmbeddingProvider::name(self))
    }
    fn identity_dimensions(&self) -> f64 {
        IEmbeddingProvider::dimensions(self)
    }
    // The wrapper takes its name from the provider it hides, and every such provider with a
    // model is named `label:model`.
    fn model(&self) -> Option<String> {
        IEmbeddingProvider::name(self)
            .split_once(':')
            .map(|(_, model)| model.to_owned())
    }
}

/// An embedder the memory can be given.
pub trait BootEmbedder: IEmbeddingProvider + EmbeddingIdentitySource {}
impl<T: IEmbeddingProvider + EmbeddingIdentitySource> BootEmbedder for T {}

/// The memory the boot chose, with the adapter when it is AgentDB.
#[derive(Clone)]
pub struct BootMemory {
    pub manager: Rc<dyn IMemoryManager>,
    pub agentdb: Option<Rc<AgentDbAdapter>>,
}

/// What the boot does with an AgentDB instance.
pub trait BootAgentDb {
    fn initialize(&self) -> Task<Result<(), AppError>>;
    fn shutdown(&self) -> Task<Result<(), AppError>>;
    fn start_auto_tiering(
        &self,
        interval_ms: f64,
        promotion_threshold: f64,
        demotion_timeout_days: f64,
    ) -> Result<(), AppError>;
    fn set_decay_config(&self, config: MemoryDecayConfig);
    fn start_decay(&self, interval_ms: f64);
    /// `None` when the instance has no such pass.
    fn re_embed_hash_entries(&self) -> Option<Task<Result<ReEmbedResult, AppError>>>;
    fn run_migration(&self, legacy_path: String)
    -> Task<Result<Option<MigrationStatus>, AppError>>;
    fn boot_memory(&self) -> BootMemory;
}

impl BootAgentDb for AgentDbMemory {
    fn initialize(&self) -> Task<Result<(), AppError>> {
        let memory = self.clone();
        start(async move { AgentDbMemory::initialize(&memory).await })
    }
    fn shutdown(&self) -> Task<Result<(), AppError>> {
        let memory = self.clone();
        start(async move { AgentDbMemory::shutdown(&memory).await })
    }
    fn start_auto_tiering(
        &self,
        interval_ms: f64,
        promotion_threshold: f64,
        demotion_timeout_days: f64,
    ) -> Result<(), AppError> {
        AgentDbMemory::start_auto_tiering(
            self,
            interval_ms,
            promotion_threshold,
            demotion_timeout_days,
        );
        Ok(())
    }
    fn set_decay_config(&self, config: MemoryDecayConfig) {
        AgentDbMemory::set_decay_config(self, config);
    }
    fn start_decay(&self, interval_ms: f64) {
        AgentDbMemory::start_decay(self, interval_ms);
    }
    fn re_embed_hash_entries(&self) -> Option<Task<Result<ReEmbedResult, AppError>>> {
        let memory = self.clone();
        Some(start(async move {
            let options = ReEmbedOptions {
                batch_size: None,
                pause_ms: None,
                should_stop: None,
                quiet: false,
            };
            AgentDbMemory::re_embed_hash_entries(&memory, options).await
        }))
    }
    fn run_migration(
        &self,
        legacy_path: String,
    ) -> Task<Result<Option<MigrationStatus>, AppError>> {
        let target = Rc::new(self.clone());
        start(async move { run_automatic_migration(&legacy_path, target).await })
    }
    fn boot_memory(&self) -> BootMemory {
        let adapter = Rc::new(AgentDbAdapter::new(self.clone()));
        BootMemory {
            manager: adapter.clone(),
            agentdb: Some(adapter),
        }
    }
}

/// The collaborators of the memory boot.
#[allow(clippy::type_complexity)]
pub struct MemoryBootDeps {
    pub create_agentdb: Box<dyn Fn(UnifiedMemoryConfig) -> Rc<dyn BootAgentDb>>,
    /// Builds a `FileMemoryManager` on the path and initializes it.
    pub open_file_memory: Box<dyn Fn(String) -> Task<Result<Rc<dyn IMemoryManager>, AppError>>>,
    pub hnsw_available: Box<dyn Fn() -> bool>,
}

/// The product's collaborators; AgentDB opens its database through `db`.
pub fn default_memory_deps(db: Db) -> MemoryBootDeps {
    MemoryBootDeps {
        create_agentdb: Box::new(move |config| {
            Rc::new(AgentDbMemory::new(config, db.clone())) as Rc<dyn BootAgentDb>
        }),
        open_file_memory: Box::new(|path| {
            start(async move {
                let manager = Rc::new(FileMemoryManager::new(&path, None));
                // The result it answers is not read; only a throw counts.
                let _ = manager.initialize().await?;
                Ok(manager as Rc<dyn IMemoryManager>)
            })
        }),
        hnsw_available: Box::new(is_hnsw_available),
    }
}

/// Logged once per process: the identity fell back to name:dimensions.
static WEAK_IDENTITY_LOGGED: AtomicBool = AtomicBool::new(false);

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|text| !text.is_empty())
}

/// The explicit model id a provider (or the provider it wraps) exposes. Walks at most four
/// wrapper levels.
pub fn embedding_model_id(provider: Option<&dyn EmbeddingIdentitySource>) -> Option<String> {
    let mut current = provider;
    for _ in 0..5 {
        let source = current?;
        if let Some(described) = non_empty(source.describe_identity()) {
            return Some(described);
        }
        if let Some(explicit) = non_empty(source.model_id()).or_else(|| non_empty(source.model())) {
            return Some(explicit);
        }
        current = source.wrapped();
    }
    None
}

/// Stable identity of an embedding provider for vector provenance.
pub fn embedding_provider_identity(
    provider: &dyn EmbeddingIdentitySource,
    logger: Option<&'static Logger>,
) -> String {
    let name = non_empty(provider.identity_name()).unwrap_or_else(|| "provider".to_owned());
    let dimensions = provider.identity_dimensions();
    let model = embedding_model_id(Some(provider));
    let mut parts = vec![name.clone()];
    if let Some(model) = model {
        if !name.contains(&model) {
            parts.push(model);
        }
    } else if !WEAK_IDENTITY_LOGGED.swap(true, Ordering::Relaxed)
        && let Some(logger) = logger
    {
        let _ = logger.warn(
                format!("[Bootstrap] Embedding provider \"{name}\" exposes no model id; vector provenance falls back to name:dimensions, so two models with the same name and dimensions would share one index"),
                None,
            );
    }
    parts.push(format!("{}d", number_to_string(dimensions)));
    parts.join(":")
}

/// The AgentDB embedder fields for a provider. Without one: hash fallback at
/// `fallback_dimensions`.
pub fn agent_db_embedding_config(
    embedding_provider: Option<Rc<dyn BootEmbedder>>,
    fallback_dimensions: f64,
    logger: Option<&'static Logger>,
) -> MemoryEmbeddingConfig {
    let Some(provider) = embedding_provider else {
        return MemoryEmbeddingConfig {
            dimensions: fallback_dimensions,
            embedding_provider: None,
            embedding_provider_batch: None,
            embedding_provider_id: None,
        };
    };
    let dimensions = IEmbeddingProvider::dimensions(&*provider);
    let single = provider.clone();
    let single: EmbeddingFn = Rc::new(move |text: JsString| {
        let provider = single.clone();
        Box::pin(async move {
            let batch = start(async move { provider.embed(vec![text]).await }).await?;
            Ok(batch.embeddings.into_iter().next().unwrap_or_default())
        })
    });
    let many = provider.clone();
    let many: EmbeddingBatchFn = Rc::new(move |texts: Vec<JsString>| {
        let provider = many.clone();
        Box::pin(async move {
            let batch = start(async move { provider.embed(texts).await }).await?;
            Ok(batch.embeddings)
        })
    });
    MemoryEmbeddingConfig {
        dimensions,
        embedding_provider: Some(single),
        embedding_provider_batch: Some(many),
        embedding_provider_id: Some(embedding_provider_identity(&Borrowed(&*provider), logger)),
    }
}

/// The identity of an embedder behind a trait object.
struct Borrowed<'a>(&'a dyn BootEmbedder);

impl EmbeddingIdentitySource for Borrowed<'_> {
    fn identity_name(&self) -> Option<String> {
        self.0.identity_name()
    }
    fn identity_dimensions(&self) -> f64 {
        self.0.identity_dimensions()
    }
    fn describe_identity(&self) -> Option<String> {
        self.0.describe_identity()
    }
    fn model_id(&self) -> Option<String> {
        self.0.model_id()
    }
    fn model(&self) -> Option<String> {
        self.0.model()
    }
    fn wrapped(&self) -> Option<&dyn EmbeddingIdentitySource> {
        self.0.wrapped()
    }
}

/// Memory disabled: nothing. Backend "file": the file memory. Otherwise AgentDB, with the file
/// memory when it fails.
pub async fn initialize_memory(
    config: Rc<Config>,
    logger: &'static Logger,
    embedding_provider: Option<Rc<dyn BootEmbedder>>,
    deps: Rc<MemoryBootDeps>,
) -> Option<BootMemory> {
    if !config.memory.enabled {
        return None;
    }

    if config.memory.backend == MemoryBackend::File {
        return start(initialize_file_memory(config, logger, deps)).await;
    }

    let agentdb_path = sb_js::path::join(&[config.memory.db_path.as_str(), "agentdb"]);
    let unified = &config.memory.unified;
    let embedding =
        agent_db_embedding_config(embedding_provider.clone(), unified.dimensions, Some(logger));
    let mut agentdb_config = default_memory_config();
    agentdb_config.db_path = agentdb_path.clone();
    agentdb_config.dimensions = embedding.dimensions;
    agentdb_config.embedding_provider = embedding.embedding_provider;
    agentdb_config.embedding_provider_batch = embedding.embedding_provider_batch;
    agentdb_config.embedding_provider_id = embedding.embedding_provider_id;
    agentdb_config.max_entries_per_tier = MaxEntriesPerTier {
        working: unified.tier_limits.working,
        ephemeral: unified.tier_limits.ephemeral,
        persistent: unified.tier_limits.persistent,
    };
    agentdb_config.enable_auto_tiering = unified.auto_tiering;
    agentdb_config.ephemeral_ttl_ms = unified.ephemeral_ttl_hours * 3_600_000.0;

    let agentdb = (deps.create_agentdb)(agentdb_config);
    let has_provider = embedding_provider.is_some();
    let outcome: Result<BootMemory, AppError> = async {
        agentdb.initialize().await?;
        let _ = logger.info(
            "AgentDB memory initialized",
            meta([("dbPath", agentdb_path.as_str().into())]),
        );
        if !(deps.hnsw_available)() {
            let _ = logger.warn(
                "hnswlib-node is not installed: AgentDB memory uses exact vector search (fine at the default tier caps, slower as the store grows). For the HNSW index install a C++ toolchain and run: npm install hnswlib-node",
                None,
            );
        }
        start(finalize_agentdb(
            config.clone(),
            logger,
            has_provider,
            agentdb.clone(),
        ))
        .await
    }
    .await;

    match outcome {
        Ok(memory) => Some(memory),
        Err(error) => {
            // A failure after initialize() must shut the instance down before the fallback
            // opens the same directory. Abandoning it anyway: the fallback must still run.
            start(async move { drop(agentdb.shutdown().await) }).await;
            let _ = logger.warn(
                "AgentDB initialization failed, falling back to FileMemoryManager",
                meta([("error", error.message.as_str().into())]),
            );
            start(initialize_file_memory(config, logger, deps)).await
        }
    }
}

/// The steps after a successful `initialize()`.
async fn finalize_agentdb(
    config: Rc<Config>,
    logger: &'static Logger,
    has_provider: bool,
    agentdb: Rc<dyn BootAgentDb>,
) -> Result<BootMemory, AppError> {
    if !has_provider {
        let _ = logger.warn(
            "AgentDB running with hash-based fallback embeddings - semantic search quality is degraded. Configure an embedding provider for better results.",
            None,
        );
    }

    start(trigger_legacy_migration(
        config.clone(),
        agentdb.clone(),
        logger,
    ))
    .await;

    let unified = &config.memory.unified;
    if unified.auto_tiering {
        agentdb.start_auto_tiering(
            unified.auto_tiering_interval_ms,
            unified.promotion_threshold,
            unified.demotion_timeout_days,
        )?;
        let _ = logger.info(
            "Auto-tiering enabled",
            meta([
                ("intervalMs", unified.auto_tiering_interval_ms.into()),
                ("promotionThreshold", unified.promotion_threshold.into()),
                ("demotionTimeoutDays", unified.demotion_timeout_days.into()),
            ]),
        );
    }

    let decay = &config.memory.decay;
    agentdb.set_decay_config(MemoryDecayConfig {
        enabled: decay.enabled,
        lambdas: DecayLambdas {
            working: decay.lambdas.working,
            ephemeral: decay.lambdas.ephemeral,
            persistent: decay.lambdas.persistent,
        },
        exempt_domains: decay.exempt_domains.clone(),
        timeout_ms: decay.timeout_ms,
    });
    // The auto-tiering sweep decays as its first step; with it off nothing else does.
    if decay.enabled && !unified.auto_tiering {
        agentdb.start_decay(unified.auto_tiering_interval_ms);
    }

    // Not waited for: hash embeddings move to real ones.
    if has_provider && let Some(pass) = agentdb.re_embed_hash_entries() {
        drop(start(report_re_embedding(pass, logger)));
    }

    Ok(agentdb.boot_memory())
}

async fn report_re_embedding(pass: Task<Result<ReEmbedResult, AppError>>, logger: &'static Logger) {
    match pass.await {
        Ok(result) => {
            let unknown = result.unknown_detected;
            let foreign = result.foreign_detected;
            let stale = result.hash_detected + unknown + foreign;
            let text = if stale > 0.0 {
                let failed = stale - result.migrated;
                let n = number_to_string;
                let still = if failed > 0.0 {
                    format!(" ({} still stale: provider or persist failure)", n(failed))
                } else {
                    String::new()
                };
                format!(
                    "[Bootstrap] Re-embedded {}/{} stale entries ({} hash, {} unknown provenance, {} other provider) out of {} scanned{still}",
                    n(result.migrated),
                    n(stale),
                    n(result.hash_detected),
                    n(unknown),
                    n(foreign),
                    n(result.total),
                )
            } else {
                format!(
                    "[Bootstrap] Embedding scan: {} entries scanned, 0 stale embeddings found",
                    number_to_string(result.total)
                )
            };
            let _ = logger.info(text, None);
        }
        Err(error) => {
            let _ = logger.warn(
                format!("[Bootstrap] Re-embed migration failed: {}", error.message),
                None,
            );
        }
    }
}

/// The legacy file memory moved into AgentDB, when needed. A failure never stops the boot.
pub async fn trigger_legacy_migration(
    config: Rc<Config>,
    agentdb: Rc<dyn BootAgentDb>,
    logger: &'static Logger,
) {
    // `memory.json` lives in the memory path itself.
    match agentdb.run_migration(config.memory.db_path.clone()).await {
        Ok(Some(status)) => {
            let _ = logger.info(
                "Legacy memory migration completed",
                meta([
                    ("migrated", status.entries_migrated.into()),
                    ("failed", status.entries_failed.into()),
                    ("errors", (status.errors.len() as f64).into()),
                ]),
            );
        }
        Ok(None) => {}
        Err(error) => {
            let _ = logger.warn(
                "Legacy memory migration failed, continuing with empty AgentDB",
                meta([("error", error.message.as_str().into())]),
            );
        }
    }
}

pub async fn initialize_file_memory(
    config: Rc<Config>,
    logger: &'static Logger,
    deps: Rc<MemoryBootDeps>,
) -> Option<BootMemory> {
    let db_path = config.memory.db_path.clone();
    match (deps.open_file_memory)(db_path.clone()).await {
        Ok(manager) => {
            let _ = logger.info(
                "FileMemoryManager initialized",
                meta([("dbPath", db_path.as_str().into())]),
            );
            Some(BootMemory {
                manager,
                agentdb: None,
            })
        }
        Err(error) => {
            let _ = logger.warn(
                "FileMemoryManager initialization failed",
                meta([("error", error.message.as_str().into())]),
            );
            None
        }
    }
}

fn meta<const N: usize>(pairs: [(&str, Value); N]) -> Option<Meta> {
    Some(pairs.into_iter().collect())
}
