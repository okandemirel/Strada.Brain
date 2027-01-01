//! `src/core/bootstrap-memory.test.ts`, all but "logs the weak identity once", which has its own
//! binary (`w10_boot1_bootstrap_memory_weak_identity.rs`).

#![allow(clippy::unwrap_used, clippy::type_complexity, clippy::clone_on_copy)]

mod w10_boot1b_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_app::core::bootstrap_memory::{
    BootAgentDb, BootEmbedder, BootMemory, EmbeddingIdentitySource, MemoryBootDeps,
    embedding_model_id, embedding_provider_identity, initialize_file_memory, initialize_memory,
    trigger_legacy_migration,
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
use sb_log::logger::{Level, Logger};
use sb_memory::memory::file_memory_manager::FileMemoryManager;
use sb_memory::memory::unified::agentdb_vector::ReEmbedResult;
use sb_rt::{Task, start};
use w10_boot1b_support::{TempDir, config, lines, logger, metas, number, run, text};

fn same<T: ?Sized>(a: &Rc<T>, b: &Rc<T>) -> bool {
    std::ptr::addr_eq(Rc::as_ptr(a), Rc::as_ptr(b))
}

fn done<T: Clone + 'static>(value: T) -> Task<T> {
    start(async move { value })
}

/// What the AgentDB instances and the file memory do, and what was asked of them.
struct World {
    created: RefCell<Vec<UnifiedMemoryConfig>>,
    initialized: Cell<usize>,
    init_failures: RefCell<Vec<Option<&'static str>>>,
    shutdowns: Cell<usize>,
    auto_tiering: RefCell<Vec<(f64, f64, f64)>>,
    auto_tiering_fails: Cell<bool>,
    decay_config: RefCell<Vec<MemoryDecayConfig>>,
    decay: RefCell<Vec<f64>>,
    re_embed: RefCell<Option<ReEmbedResult>>,
    re_embedded: Cell<usize>,
    migration: RefCell<Result<Option<(f64, f64, Vec<String>)>, &'static str>>,
    file_opened: RefCell<Vec<String>>,
    file_error: Cell<Option<&'static str>>,
    hnsw: Cell<bool>,
    /// What stands for the AgentDB adapter and for the file memory.
    adapter: Rc<dyn IMemoryManager>,
    file: Rc<dyn IMemoryManager>,
    _dir: TempDir,
}

impl World {
    fn new() -> Rc<Self> {
        let dir = TempDir::new().unwrap();
        let manager = |name: &str| {
            Rc::new(FileMemoryManager::new(&dir.join(name), None)) as Rc<dyn IMemoryManager>
        };
        Rc::new(Self {
            created: RefCell::default(),
            initialized: Cell::default(),
            init_failures: RefCell::default(),
            shutdowns: Cell::default(),
            auto_tiering: RefCell::default(),
            auto_tiering_fails: Cell::default(),
            decay_config: RefCell::default(),
            decay: RefCell::default(),
            re_embed: RefCell::default(),
            re_embedded: Cell::default(),
            migration: RefCell::new(Ok(None)),
            file_opened: RefCell::default(),
            file_error: Cell::default(),
            hnsw: Cell::new(true),
            adapter: manager("adapter"),
            file: manager("file"),
            _dir: dir,
        })
    }

    fn deps(self: &Rc<Self>) -> Rc<MemoryBootDeps> {
        let create = self.clone();
        let open = self.clone();
        let hnsw = self.clone();
        Rc::new(MemoryBootDeps {
            create_agentdb: Box::new(move |config| {
                create.created.borrow_mut().push(config);
                Rc::new(Agent(create.clone())) as Rc<dyn BootAgentDb>
            }),
            open_file_memory: Box::new(move |path| {
                open.file_opened.borrow_mut().push(path);
                done(match open.file_error.get() {
                    Some(message) => Err(AppError::new(message)),
                    None => Ok(open.file.clone()),
                })
            }),
            hnsw_available: Box::new(move || hnsw.hnsw.get()),
        })
    }

    fn agentdb(self: &Rc<Self>) -> Rc<dyn BootAgentDb> {
        Rc::new(Agent(self.clone()))
    }

    fn is_file(&self, memory: &Option<BootMemory>) -> bool {
        memory
            .as_ref()
            .is_some_and(|m| same(&m.manager, &self.file))
    }

    fn is_adapter(&self, memory: &Option<BootMemory>) -> bool {
        memory
            .as_ref()
            .is_some_and(|m| same(&m.manager, &self.adapter))
    }
}

struct Agent(Rc<World>);

impl BootAgentDb for Agent {
    fn initialize(&self) -> Task<Result<(), AppError>> {
        let at = self.0.initialized.get();
        self.0.initialized.set(at + 1);
        let failure = self.0.init_failures.borrow().get(at).copied().flatten();
        done(failure.map_or(Ok(()), |message| Err(AppError::new(message))))
    }
    fn shutdown(&self) -> Task<Result<(), AppError>> {
        self.0.shutdowns.set(self.0.shutdowns.get() + 1);
        done(Ok(()))
    }
    fn start_auto_tiering(&self, a: f64, b: f64, c: f64) -> Result<(), AppError> {
        if self.0.auto_tiering_fails.get() {
            return Err(AppError::new("timer setup failed"));
        }
        self.0.auto_tiering.borrow_mut().push((a, b, c));
        Ok(())
    }
    fn set_decay_config(&self, config: MemoryDecayConfig) {
        self.0.decay_config.borrow_mut().push(config);
    }
    fn start_decay(&self, interval_ms: f64) {
        self.0.decay.borrow_mut().push(interval_ms);
    }
    fn re_embed_hash_entries(&self) -> Option<Task<Result<ReEmbedResult, AppError>>> {
        let result = self.0.re_embed.borrow().clone()?;
        self.0.re_embedded.set(self.0.re_embedded.get() + 1);
        Some(done(Ok(result)))
    }
    fn run_migration(&self, _: String) -> Task<Result<Option<MigrationStatus>, AppError>> {
        done(match self.0.migration.borrow().clone() {
            Ok(status) => Ok(status.map(|(migrated, failed, errors)| MigrationStatus {
                version: 1.0,
                is_complete: true,
                source_system: "file".to_owned(),
                entries_migrated: migrated,
                entries_failed: failed,
                started_at: 0.0,
                completed_at: None,
                errors: errors.iter().map(|e| JsString::from(e.as_str())).collect(),
            })),
            Err(message) => Err(AppError::new(message)),
        })
    }
    fn boot_memory(&self) -> BootMemory {
        BootMemory {
            manager: self.0.adapter.clone(),
            agentdb: None,
        }
    }
}

/// `makeMemoryConfig` of the original, over the loaded defaults.
fn memory_config() -> Config {
    let mut c = config(&[]);
    c.memory.enabled = true;
    c.memory.db_path = "/tmp/test-memory".to_owned();
    c.memory.backend = MemoryBackend::Agentdb;
    c.memory.unified.dimensions = 768.0;
    c.memory.unified.auto_tiering = false;
    c.memory.unified.auto_tiering_interval_ms = 60_000.0;
    c.memory.unified.promotion_threshold = 0.75;
    c.memory.unified.demotion_timeout_days = 30.0;
    c.memory.decay.enabled = false;
    c.memory.decay.lambdas.working = 0.01;
    c.memory.decay.lambdas.ephemeral = 0.005;
    c.memory.decay.lambdas.persistent = 0.001;
    c.memory.decay.exempt_domains = Vec::new();
    c.memory.decay.timeout_ms = 5000.0;
    c
}

async fn boot(
    world: &Rc<World>,
    config: Config,
    logger: &'static Logger,
    provider: Option<Rc<dyn BootEmbedder>>,
) -> Option<BootMemory> {
    initialize_memory(Rc::new(config), logger, provider, world.deps()).await
}

#[derive(Default)]
struct Source {
    name: Option<&'static str>,
    dimensions: f64,
    describe: Option<&'static str>,
    model_id: Option<&'static str>,
    model: Option<&'static str>,
    inner: Option<Box<Source>>,
    embedded: RefCell<Vec<Vec<String>>>,
}

impl EmbeddingIdentitySource for Source {
    fn identity_name(&self) -> Option<String> {
        self.name.map(str::to_owned)
    }
    fn identity_dimensions(&self) -> f64 {
        self.dimensions
    }
    fn describe_identity(&self) -> Option<String> {
        self.describe.map(str::to_owned)
    }
    fn model_id(&self) -> Option<String> {
        self.model_id.map(str::to_owned)
    }
    fn model(&self) -> Option<String> {
        self.model.map(str::to_owned)
    }
    fn wrapped(&self) -> Option<&dyn EmbeddingIdentitySource> {
        self.inner
            .as_deref()
            .map(|inner| inner as &dyn EmbeddingIdentitySource)
    }
}

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Source {
    fn name(&self) -> String {
        self.name.unwrap_or_default().to_owned()
    }
    fn dimensions(&self) -> f64 {
        self.dimensions
    }
    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        self.embedded
            .borrow_mut()
            .push(texts.iter().map(JsString::to_string_lossy).collect());
        Ok(EmbeddingBatch {
            embeddings: texts.iter().map(|_| vec![0.1, 0.2]).collect(),
            usage: EmbeddingUsage {
                total_tokens: texts.len() as f64,
                prompt_tokens: None,
            },
            model: None,
            dimensions: None,
        })
    }
}

fn provider(name: &'static str, dimensions: f64, model: Option<&'static str>) -> Source {
    Source {
        name: Some(name),
        dimensions,
        model,
        ..Source::default()
    }
}

#[test]
fn initialize_memory_returns_undefined_when_memory_is_disabled() {
    run(async {
        let world = World::new();
        let mut c = memory_config();
        c.memory.enabled = false;
        assert!(boot(&world, c, logger(), None).await.is_none());
    });
}

#[test]
fn initialize_memory_uses_file_memory_manager_directly_when_backend_is_file() {
    run(async {
        let world = World::new();
        let mut c = memory_config();
        c.memory.backend = MemoryBackend::File;
        let result = boot(&world, c, logger(), None).await;
        assert!(world.is_file(&result));
        assert_eq!(world.file_opened.borrow().len(), 1);
        assert!(world.created.borrow().is_empty());
    });
}

#[test]
fn initialize_memory_initializes_agent_db_successfully_on_first_attempt() {
    run(async {
        let world = World::new();
        let log = logger();
        let result = boot(&world, memory_config(), log, None).await;
        assert!(world.is_adapter(&result));
        assert_eq!(world.initialized.get(), 1);
        let meta = metas(log, Level::Info, "AgentDB memory initialized");
        assert_eq!(meta.len(), 1);
        let agentdb = sb_js::path::join(&["/tmp/test-memory", "agentdb"]);
        assert_eq!(text(&meta[0], "dbPath"), agentdb);
    });
}

#[test]
fn initialize_memory_enables_auto_tiering_when_configured() {
    run(async {
        let world = World::new();
        let mut c = memory_config();
        c.memory.unified.auto_tiering = true;
        c.memory.unified.auto_tiering_interval_ms = 30_000.0;
        c.memory.unified.promotion_threshold = 0.8;
        c.memory.unified.demotion_timeout_days = 14.0;
        boot(&world, c, logger(), None).await;
        assert_eq!(*world.auto_tiering.borrow(), [(30_000.0, 0.8, 14.0)]);
    });
}

#[test]
fn initialize_memory_sets_decay_config_on_agent_db() {
    run(async {
        let world = World::new();
        boot(&world, memory_config(), logger(), None).await;
        let set = world.decay_config.borrow();
        assert_eq!(set.len(), 1);
        let decay = &set[0];
        assert!(!decay.enabled);
        assert_eq!(decay.lambdas.working, 0.01);
        assert_eq!(decay.lambdas.ephemeral, 0.005);
        assert_eq!(decay.lambdas.persistent, 0.001);
        assert!(decay.exempt_domains.is_empty());
        assert_eq!(decay.timeout_ms, 5000.0);
    });
}

#[test]
fn initialize_memory_runs_decay_on_its_own_timer_when_decay_is_on_and_auto_tiering_is_off_the_defaults()
 {
    run(async {
        let world = World::new();
        let mut c = memory_config();
        c.memory.decay.enabled = true;
        boot(&world, c, logger(), None).await;
        assert_eq!(*world.decay.borrow(), [60_000.0]);
        assert!(world.auto_tiering.borrow().is_empty());
    });
}

#[test]
fn initialize_memory_leaves_decay_to_the_auto_tiering_sweep_when_auto_tiering_is_on_and_starts_none_when_decay_is_off()
 {
    run(async {
        let world = World::new();
        let mut c = memory_config();
        c.memory.decay.enabled = true;
        c.memory.unified.auto_tiering = true;
        boot(&world, c, logger(), None).await;
        boot(&world, memory_config(), logger(), None).await;
        assert_eq!(world.auto_tiering.borrow().len(), 1);
        assert!(world.decay.borrow().is_empty());
    });
}

#[test]
fn initialize_memory_warns_when_no_embedding_provider_is_available() {
    run(async {
        let world = World::new();
        let log = logger();
        boot(&world, memory_config(), log, None).await;
        assert!(
            lines(log, Level::Warn)
                .iter()
                .any(|l| l.contains("hash-based fallback embeddings"))
        );
    });
}

#[test]
fn embedding_provider_identity_codex_round_6_17_passes_a_stable_id_built_from_name_model_and_dimensions_into_the_agent_db_config()
 {
    run(async {
        let world = World::new();
        let embedder = Rc::new(provider("openai:text-embedding-3-small", 1536.0, None));
        boot(&world, memory_config(), logger(), Some(embedder)).await;
        let created = world.created.borrow();
        assert_eq!(
            created[0].embedding_provider_id.as_deref(),
            Some("openai:text-embedding-3-small:1536d")
        );
        assert_eq!(created[0].dimensions, 1536.0);
    });
}

#[test]
fn embedding_provider_identity_codex_round_6_17_two_models_never_share_an_id_the_same_model_always_gets_the_same_id()
 {
    let id = |p: Source| embedding_provider_identity(&p, None);
    let a = id(provider("openai:text-embedding-3-small", 1536.0, None));
    let b = id(provider("ollama:nomic-embed-text", 768.0, None));
    let other_dims = id(provider("openai:text-embedding-3-small", 256.0, None));
    assert_ne!(a, b);
    assert_ne!(a, other_dims);
    assert_eq!(
        id(provider("openai:text-embedding-3-small", 1536.0, None)),
        a
    );
    // A public model field is folded in only when the name does not already carry it.
    assert_eq!(
        id(provider("custom", 8.0, Some("my-model"))),
        "custom:my-model:8d"
    );
    assert_eq!(
        id(provider("custom:my-model", 8.0, Some("my-model"))),
        "custom:my-model:8d"
    );
}

#[test]
fn embedding_provider_identity_codex_round_6_17_leaves_embedding_provider_id_unset_without_a_provider_histogram_index()
 {
    run(async {
        let world = World::new();
        boot(&world, memory_config(), logger(), None).await;
        assert!(world.created.borrow()[0].embedding_provider_id.is_none());
    });
}

#[test]
fn embedding_provider_identity_codex_round_6_17_reports_unknown_provenance_and_foreign_provider_vectors_the_re_embed_pass_repaired()
 {
    run(async {
        let world = World::new();
        *world.re_embed.borrow_mut() = Some(ReEmbedResult {
            migrated: 3.0,
            total: 10.0,
            skipped: 7.0,
            hash_detected: 1.0,
            unknown_detected: 1.0,
            foreign_detected: 1.0,
            stopped: false,
        });
        let log = logger();
        let embedder = Rc::new(provider("openai:text-embedding-3-small", 1536.0, None));
        boot(&world, memory_config(), log, Some(embedder)).await;
        let wanted = "Re-embedded 3/3 stale entries (1 hash, 1 unknown provenance, 1 other provider) out of 10 scanned";
        w10_boot1b_support::until("the re-embed report", || {
            lines(log, Level::Info).iter().any(|l| l.contains(wanted))
        })
        .await;
        assert_eq!(world.re_embedded.get(), 1);
    });
}

#[test]
fn initialize_memory_says_at_boot_that_agent_db_searches_exactly_when_hnswlib_node_is_missing_x_6()
{
    run(async {
        let world = World::new();
        world.hnsw.set(false);
        let log = logger();
        let result = boot(&world, memory_config(), log, None).await;
        assert!(world.is_adapter(&result));
        assert!(
            lines(log, Level::Warn)
                .iter()
                .any(|l| l.contains("hnswlib-node is not installed"))
        );
    });
}

const FELL_BACK: &str = "AgentDB initialization failed, falling back to FileMemoryManager";

#[test]
fn initialize_memory_falls_back_to_file_memory_manager_after_agent_db_init_failure() {
    run(async {
        let world = World::new();
        *world.init_failures.borrow_mut() = vec![Some("corrupt database")];
        let log = logger();
        let result = boot(&world, memory_config(), log, None).await;
        assert!(world.is_file(&result));
        let meta = metas(log, Level::Warn, FELL_BACK);
        assert_eq!(meta.len(), 1);
        assert_eq!(text(&meta[0], "error"), "corrupt database");
    });
}

#[test]
fn initialize_memory_does_not_re_run_an_identical_agent_db_init_after_a_failure_x_3() {
    run(async {
        let world = World::new();
        // Only the first initialization would fail.
        *world.init_failures.borrow_mut() = vec![Some("corrupt"), None];
        let result = boot(&world, memory_config(), logger(), None).await;
        assert_eq!(world.created.borrow().len(), 1);
        assert_eq!(world.initialized.get(), 1);
        assert!(world.is_file(&result));
    });
}

#[test]
fn initialize_memory_shuts_down_an_agent_db_instance_whose_post_init_setup_failed_x_3() {
    run(async {
        let world = World::new();
        world.auto_tiering_fails.set(true);
        let mut c = memory_config();
        c.memory.unified.auto_tiering = true;
        let result = boot(&world, c, logger(), None).await;
        assert_eq!(world.shutdowns.get(), 1);
        assert!(world.is_file(&result));
    });
}

#[test]
fn initialize_memory_handles_agent_db_returning_err_result() {
    run(async {
        let world = World::new();
        // `initialize` answers an error either way here: a throw and an `err` result are one.
        *world.init_failures.borrow_mut() = vec![Some("schema mismatch")];
        let log = logger();
        let result = boot(&world, memory_config(), log, None).await;
        assert!(world.is_file(&result));
        let meta = metas(log, Level::Warn, FELL_BACK);
        assert_eq!(meta.len(), 1);
        assert_eq!(text(&meta[0], "error"), "schema mismatch");
    });
}

const MIGRATED: &str = "Legacy memory migration completed";

#[test]
fn trigger_legacy_migration_logs_migration_results_when_migration_succeeds() {
    run(async {
        let world = World::new();
        *world.migration.borrow_mut() = Ok(Some((10.0, 1.0, vec!["minor issue".to_owned()])));
        let log = logger();
        trigger_legacy_migration(Rc::new(memory_config()), world.agentdb(), log).await;
        let meta = metas(log, Level::Info, MIGRATED);
        assert_eq!(meta.len(), 1);
        assert_eq!(number(&meta[0], "migrated"), 10.0);
        assert_eq!(number(&meta[0], "failed"), 1.0);
        assert_eq!(number(&meta[0], "errors"), 1.0);
    });
}

#[test]
fn trigger_legacy_migration_does_not_log_when_migration_returns_null_undefined() {
    run(async {
        let world = World::new();
        let log = logger();
        trigger_legacy_migration(Rc::new(memory_config()), world.agentdb(), log).await;
        assert!(metas(log, Level::Info, MIGRATED).is_empty());
    });
}

#[test]
fn trigger_legacy_migration_warns_but_does_not_throw_when_migration_fails() {
    run(async {
        let world = World::new();
        *world.migration.borrow_mut() = Err("disk full");
        let log = logger();
        trigger_legacy_migration(Rc::new(memory_config()), world.agentdb(), log).await;
        let meta = metas(
            log,
            Level::Warn,
            "Legacy memory migration failed, continuing with empty AgentDB",
        );
        assert_eq!(meta.len(), 1);
        assert_eq!(text(&meta[0], "error"), "disk full");
    });
}

#[test]
fn initialize_file_memory_initializes_and_returns_file_memory_manager() {
    run(async {
        let world = World::new();
        let log = logger();
        let result = initialize_file_memory(Rc::new(memory_config()), log, world.deps()).await;
        assert!(world.is_file(&result));
        let meta = metas(log, Level::Info, "FileMemoryManager initialized");
        assert_eq!(meta.len(), 1);
        assert_eq!(text(&meta[0], "dbPath"), "/tmp/test-memory");
    });
}

#[test]
fn initialize_file_memory_returns_undefined_when_initialization_fails() {
    run(async {
        let world = World::new();
        world.file_error.set(Some("permission denied"));
        let log = logger();
        let result = initialize_file_memory(Rc::new(memory_config()), log, world.deps()).await;
        assert!(result.is_none());
        let meta = metas(log, Level::Warn, "FileMemoryManager initialization failed");
        assert_eq!(meta.len(), 1);
        assert_eq!(text(&meta[0], "error"), "permission denied");
    });
}

const ROUND_7: &str = "custom";

#[test]
fn embedding_provider_identity_uses_the_model_id_codex_round_7_20_uses_model_id_when_present_so_two_same_name_same_dimension_models_get_different_ids()
 {
    let id = |model_id| {
        embedding_provider_identity(
            &Source {
                name: Some(ROUND_7),
                dimensions: 8.0,
                model_id: Some(model_id),
                ..Source::default()
            },
            None,
        )
    };
    let (a, b) = (id("model-a"), id("model-b"));
    assert_eq!(a, "custom:model-a:8d");
    assert_eq!(b, "custom:model-b:8d");
    assert_ne!(a, b);
    // The same model always gets the same id.
    assert_eq!(id("model-a"), a);
}

#[test]
fn embedding_provider_identity_uses_the_model_id_codex_round_7_20_describe_identity_wins_over_model_id_model_a_describer_that_throws_is_ignored()
 {
    let id = |source: Source| embedding_model_id(Some(&source));
    assert_eq!(
        id(Source {
            describe: Some("described-1"),
            model_id: Some("m"),
            model: Some("n"),
            ..Source::default()
        })
        .as_deref(),
        Some("described-1")
    );
    // A describer that throws answers `None` through this trait.
    assert_eq!(
        id(Source {
            model_id: Some("m"),
            ..Source::default()
        })
        .as_deref(),
        Some("m")
    );
    assert_eq!(
        id(Source {
            model: Some("plain-model"),
            ..Source::default()
        })
        .as_deref(),
        Some("plain-model")
    );
    assert_eq!(
        id(Source {
            name: Some("x"),
            ..Source::default()
        }),
        None
    );
}

#[test]
fn embedding_provider_identity_uses_the_model_id_codex_round_7_20_a_wrapper_delegates_to_its_inner_provider_s_model_id_cache_wrapper_case()
 {
    let wrapper = |model_id| Source {
        name: Some(ROUND_7),
        dimensions: 8.0,
        inner: Some(Box::new(Source {
            name: Some(ROUND_7),
            dimensions: 8.0,
            model_id: Some(model_id),
            ..Source::default()
        })),
        ..Source::default()
    };
    assert_eq!(
        embedding_provider_identity(&wrapper("model-a"), None),
        "custom:model-a:8d"
    );
    assert_eq!(
        embedding_provider_identity(&wrapper("model-b"), None),
        "custom:model-b:8d"
    );
    // Nested wrappers.
    let deep = Source {
        inner: Some(Box::new(Source {
            inner: Some(Box::new(Source {
                model_id: Some("deep"),
                ..Source::default()
            })),
            ..Source::default()
        })),
        ..Source::default()
    };
    assert_eq!(embedding_model_id(Some(&deep)).as_deref(), Some("deep"));
}

#[test]
fn embedding_provider_identity_uses_the_model_id_codex_round_7_20_initialize_memory_wires_the_batch_embedder_round_7_21_and_the_model_aware_id_into_the_agent_db_config()
 {
    run(async {
        let world = World::new();
        let embedder = Rc::new(Source {
            name: Some(ROUND_7),
            dimensions: 2.0,
            model_id: Some("model-z"),
            ..Source::default()
        });
        boot(&world, memory_config(), logger(), Some(embedder.clone())).await;
        let batch = {
            let created = world.created.borrow();
            assert_eq!(
                created[0].embedding_provider_id.as_deref(),
                Some("custom:model-z:2d")
            );
            created[0].embedding_provider_batch.clone().unwrap()
        };
        let texts = ["a", "b", "c"].map(JsString::from).to_vec();
        let vectors = batch(texts).await.unwrap();
        assert_eq!(vectors, vec![vec![0.1, 0.2]; 3]);
        assert_eq!(*embedder.embedded.borrow(), [["a", "b", "c"]]);
    });
}
