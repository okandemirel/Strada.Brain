//! `bootstrap.ts` 906-1193: the vault registry, the vaults and the dev-knowledge writer.

use std::rc::Rc;

use sb_contracts::core::bootstrap_disposables::BootstrapDisposables as _;
use sb_contracts::vault::vault_interface::{DevKnowledgeNoteWriter, IVault, VaultKind};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::Value;
use sb_log::Meta;
use sb_log::logger::Logger;
use sb_retrieval::rag::embeddings::embedding_cache::{
    CachedEmbeddingProvider, CachedEmbeddingProviderOptions,
};
use sb_retrieval::rag::embeddings::hash_embeddings::HashEmbeddingProvider;
use sb_retrieval::vault::dev_knowledge_vault::DevKnowledgeVault;
use sb_retrieval::vault::dev_knowledge_writer::DevKnowledgeNoteWriterImpl;
use sb_retrieval::vault::embedding_adapter::EmbeddingProvider;
use sb_retrieval::vault::framework_vault_targets::framework_vault_targets;
use sb_retrieval::vault::unity_project_vault::{UnityProjectVault, UnityVaultDeps};
use sb_retrieval::vault::vault_registry::{VaultFactory, VaultRegistry};
use sb_rt::{start, yield_now};
use sb_security::vault::path_policy::canonical_vault_path;
use sb_web::dashboard::server_vault_routes::VaultFactory as RouteVaultFactory;
use sha1::{Digest, Sha1};

use super::host::BootHost;
use super::placeholder_store::create_vault_vector_store;
use super::providers::ProvidersPhase;
use crate::core::bootstrap_stages::stage_knowledge::{
    InitFrameworkVaultsInput, InitObsidianVaultInput, InitSelfVaultInput, InitVaultsInput,
    VaultSystem, build_obsidian_vault, build_self_vault, build_unity_vault, index_in_background,
    init_framework_vaults_from_bootstrap, init_obsidian_vault_from_bootstrap,
    init_self_vault_from_bootstrap, init_vaults_from_bootstrap, watch_after_init,
};
use crate::core::bootstrap_wiring::BootstrapDisposables;
use crate::core::promise::started;

fn meta<const N: usize>(pairs: [(&str, Value); N]) -> Option<Meta> {
    Some(pairs.into_iter().collect())
}

fn text(value: &str) -> Value {
    Value::from(value)
}

fn count(value: usize) -> Value {
    Value::Number(value as f64)
}

fn short_hash(path: &str) -> String {
    Sha1::digest(path.as_bytes())
        .iter()
        .take(4)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The cached provider as the vaults see it.
struct VaultEmbedding(Rc<CachedEmbeddingProvider>);

impl EmbeddingProvider for VaultEmbedding {
    fn model(&self) -> String {
        "cached".to_owned()
    }
    fn dim(&self) -> f64 {
        use sb_contracts::rag::traits::IEmbeddingProvider as _;
        self.0.dimensions()
    }
    fn embed(&self, texts: Vec<JsString>) -> LocalFuture<'static, Result<Vec<Vec<f32>>, AppError>> {
        use sb_contracts::rag::traits::IEmbeddingProvider as _;
        let provider = self.0.clone();
        Box::pin(async move {
            let result = start(async move { provider.embed(texts).await }).await?;
            Ok(result
                .embeddings
                .into_iter()
                .map(|vector| vector.into_iter().map(|x| x as f32).collect())
                .collect())
        })
    }
}

/// Makes the vaults asked for at runtime.
struct RuntimeVaults {
    embedding: Rc<dyn EmbeddingProvider>,
    system: VaultSystem,
    debounce_ms: f64,
    allowed_roots: Vec<String>,
}

impl RuntimeVaults {
    fn build(&self, id: String, root_path: String) -> Result<Rc<dyn IVault>, AppError> {
        Ok(Rc::new(UnityProjectVault::new(UnityVaultDeps {
            id,
            root_path,
            embedding: self.embedding.clone(),
            vector_store: create_vault_vector_store(),
            include_path: None,
            state_dir: None,
            db: self.system.db.clone(),
            watch_backend: self.system.watch_backend.clone(),
        })?))
    }
}

struct Registry(Rc<RuntimeVaults>);

impl VaultFactory for Registry {
    fn create_vault(
        &self,
        root_path: String,
    ) -> LocalFuture<'static, Result<Rc<dyn IVault>, AppError>> {
        let vault = self
            .0
            .build(format!("generic:{}", short_hash(&root_path)), root_path);
        Box::pin(async move { vault })
    }
    fn allowed_root_paths(&self) -> Option<Vec<String>> {
        Some(self.0.allowed_roots.clone())
    }
}

struct Routes(Rc<RuntimeVaults>);

impl RouteVaultFactory for Routes {
    fn create(
        &self,
        id: String,
        root_path: String,
        _kind: &'static str,
    ) -> LocalFuture<'static, Result<Rc<dyn IVault>, AppError>> {
        let vault = self.0.build(id, root_path);
        Box::pin(async move { vault })
    }
    fn watch_debounce_ms(&self) -> Option<f64> {
        Some(self.0.debounce_ms)
    }
}

pub struct VaultsPhase {
    pub vault_registry: VaultRegistry,
    pub note_writer: Option<Rc<dyn DevKnowledgeNoteWriter>>,
}

pub async fn compose_vaults(
    phase: &ProvidersPhase,
    host: &Rc<BootHost>,
    disposables: &Rc<BootstrapDisposables>,
    logger: &'static Logger,
) -> VaultsPhase {
    let config = &phase.config;
    yield_now().await;
    let registry = VaultRegistry::new();
    {
        let registry = registry.clone();
        disposables.push(
            "vaultRegistry",
            Box::new(move || {
                start(async move {
                    registry.dispose_all().await;
                    Ok(())
                })
            }),
        );
    }
    let mut knowledge_registered = false;

    let mut embedding = phase.cached_embedding_provider.clone();
    if embedding.is_none() {
        yield_now().await;
        let fallback = Rc::new(CachedEmbeddingProvider::new(
            Rc::new(HashEmbeddingProvider::new(Default::default())),
            CachedEmbeddingProviderOptions {
                persist_path: Some(sb_js::path::join(&[
                    &config.memory.db_path,
                    "vault-hash-cache",
                ])),
                ..Default::default()
            },
        ));
        let initialized = {
            let fallback = fallback.clone();
            start(async move { fallback.initialize().await }).await
        };
        match initialized {
            Ok(()) => {
                embedding = Some(fallback);
                let _ = logger.warn(
                    "[vault] no embedding provider configured — building vault with a hash \
                     fallback (lexical BM25 + hash vectors; semantic quality degraded). Add \
                     GEMINI_API_KEY / OPENAI_API_KEY or run local Ollama for semantic search.",
                    None,
                );
            }
            Err(error) => {
                let _ = logger.warn(
                    "[vault] hash fallback embedding init failed",
                    meta([("err", error_value(&error))]),
                );
            }
        }
    }

    if let Some(provider) = embedding {
        let vaults = build_vaults(
            phase,
            host,
            &registry,
            Rc::new(VaultEmbedding(provider)),
            &mut knowledge_registered,
            logger,
        );
        if let Err(error) = started_borrowed(vaults).await {
            let _ = logger.warn(
                "[vault] bootstrap initialization failed",
                meta([("err", error_value(&error))]),
            );
        }
    } else {
        let _ = logger.warn(
            "[vault] skipping vault bootstrap: embedding fallback unavailable (hash init failed)",
            None,
        );
    }

    if let Some(dashboard) = &phase.dashboard {
        match dashboard.register_vault_registry(registry.clone()) {
            Ok(()) => {
                let _ = logger.info(
                    "[vault] VaultRegistry installed on dashboard",
                    meta([("vaultCount", count(registry.registered_ids().len()))]),
                );
            }
            Err(error) => {
                let _ = logger.warn(error.message.as_str(), None);
            }
        }
    }

    let mut note_writer: Option<Rc<dyn DevKnowledgeNoteWriter>> = None;
    if knowledge_registered {
        yield_now().await;
        let debug: sb_retrieval::vault::write_hook::DebugLog = Rc::new(move |message, meta| {
            let _ = logger.debug(message, Some(meta));
        });
        let writer: Rc<dyn DevKnowledgeNoteWriter> = Rc::new(DevKnowledgeNoteWriterImpl::new(
            registry.clone(),
            Some(debug),
        ));
        if let Some(pipeline) = &phase.learning.pipeline {
            pipeline.set_note_writer(Some(writer.clone()));
        }
        note_writer = Some(writer);
        let _ = logger.info(
            "[vault] dev-knowledge note-writer wired into learning pipeline",
            None,
        );
    }

    VaultsPhase {
        vault_registry: registry,
        note_writer,
    }
}

/// An `await` of an async function that borrows: its body runs as far as its first wait at the
/// call, and this adds the one turn the caller takes to hear of its end.
async fn started_borrowed<T>(future: impl Future<Output = T>) -> T {
    let answer = future.await;
    yield_now().await;
    answer
}

/// `{ err }` of a log line.
fn error_value(error: &AppError) -> Value {
    let mut object = sb_js::json::Object::new();
    object.insert("name", text(&error.name));
    object.insert("message", text(&error.message));
    Value::Object(object)
}

async fn build_vaults(
    phase: &ProvidersPhase,
    host: &Rc<BootHost>,
    registry: &VaultRegistry,
    embedding: Rc<dyn EmbeddingProvider>,
    knowledge_registered: &mut bool,
    logger: &'static Logger,
) -> Result<(), AppError> {
    let config = &phase.config;
    let project = config.unity_project_path.clone();
    let debounce_ms = config.vault.debounce_ms;
    let system = VaultSystem {
        db: host.db.clone(),
        watch_backend: None,
    };
    let _ = logger.info(
        "[vault] initializing vault subsystem",
        meta([
            ("hasUnityProjectPath", Value::Bool(!project.is_empty())),
            ("vaultConfigEnabled", Value::Bool(config.vault.enabled)),
        ]),
    );
    // `await import("../vault/unity-project-vault.js")`
    yield_now().await;
    let mut allowed_roots = vec![host.deps_host.cwd.clone()];
    if !project.is_empty() {
        allowed_roots.push(project.clone());
    }
    let runtime = Rc::new(RuntimeVaults {
        embedding: embedding.clone(),
        system: system.clone(),
        debounce_ms,
        allowed_roots,
    });
    registry.set_factory(Rc::new(Registry(runtime.clone())));

    if config.vault.enabled {
        yield_now().await;
        let found = started(init_vaults_from_bootstrap(InitVaultsInput {
            enabled: true,
            debounce_ms: Some(debounce_ms),
            unity_project_path: Some(project.clone()),
            vault_registry: registry.clone(),
            embedding: embedding.clone(),
            vector_store: create_vault_vector_store(),
            system: system.clone(),
            build: build_unity_vault(),
        }))
        .await;
        if let Err(error) = found {
            let _ = logger.warn(
                "[vault] Unity auto-discovery failed",
                meta([("err", error_value(&error))]),
            );
        }
    }

    // The import of the stage, then of the runtime paths.
    yield_now().await;
    yield_now().await;
    let own = init_self_vault_from_bootstrap(InitSelfVaultInput {
        self_enabled: Some(config.vault.self_vault.enabled),
        debounce_ms: Some(debounce_ms),
        vault_registry: registry.clone(),
        embedding: embedding.clone(),
        vector_store: create_vault_vector_store(),
        repo_root: host.deps_host.install_root.clone(),
        system: system.clone(),
        build: build_self_vault(),
    });
    yield_now().await;
    if let Err(error) = own {
        let _ = logger.warn(
            "[vault] SelfVault initialization failed",
            meta([("err", error_value(&error))]),
        );
    }

    yield_now().await;
    let obsidian = init_obsidian_vault_from_bootstrap(InitObsidianVaultInput {
        obsidian: Some(config.obsidian.clone()),
        vault_registry: registry.clone(),
        embedding: embedding.clone(),
        vector_store: create_vault_vector_store(),
        db: host.db.clone(),
        transport: host.obsidian_transport.clone(),
        build: build_obsidian_vault(),
    });
    yield_now().await;
    if let Err(error) = obsidian {
        let _ = logger.warn(
            "[vault] ObsidianVault initialization failed",
            meta([("err", error_value(&error))]),
        );
    }

    yield_now().await;
    let registered = register_project(&runtime, registry, &project, debounce_ms, logger).await;
    if let Err(error) = registered {
        let _ = logger.warn(
            "[vault] generic auto-register failed",
            meta([("err", error_value(&error))]),
        );
    }

    // The imports of the targets, the stage and the runtime paths.
    yield_now().await;
    yield_now().await;
    yield_now().await;
    let self_active = config.vault.self_vault.enabled
        && registry
            .registered_ids()
            .iter()
            .any(|id| id.as_str().starts_with("self:"));
    let targets =
        framework_vault_targets(Some(&phase.strada_deps), Some(&host.deps_host.install_root))
            .into_iter()
            .filter(|target| target.name != "Strada.Brain" || !self_active)
            .collect();
    let frameworks = init_framework_vaults_from_bootstrap(InitFrameworkVaultsInput {
        targets,
        vault_registry: registry.clone(),
        embedding: embedding.clone(),
        create_vector_store: Box::new(create_vault_vector_store),
        debounce_ms: Some(debounce_ms),
        state_root: sb_rt::common::strada_home_entry::resolve_strada_home_entry(&[
            "vaults",
            "framework",
        ]),
        system: system.clone(),
        build: build_unity_vault(),
    });
    yield_now().await;
    if let Err(error) = frameworks {
        let _ = logger.warn(
            "[vault] framework vault registration failed",
            meta([("error", text(&error.message))]),
        );
    }

    let knowledge = register_knowledge(
        registry,
        embedding,
        &system,
        &project,
        debounce_ms,
        knowledge_registered,
        logger,
    )
    .await;
    if let Err(error) = knowledge {
        let _ = logger.warn(
            "[vault] dev-knowledge vault registration failed",
            meta([("err", error_value(&error))]),
        );
    }

    let vaults = registry.registered();
    let semantic = vaults
        .iter()
        .filter(|vault| matches!(vault.retrieval_is_semantic(), Some(Ok(true))))
        .count();
    let mode = if vaults.is_empty() {
        "no vault registered"
    } else if semantic == 0 {
        "lexical only (FTS/BM25 + wikilinks + symbol graph); no embeddings are queried"
    } else if semantic == vaults.len() {
        "semantic (vectors fused with FTS/BM25)"
    } else {
        "mixed: some vaults query vectors, some are lexical only"
    };
    let _ = logger.info(
        "[vault] retrieval mode",
        meta([
            ("vaults", count(vaults.len())),
            ("semantic", count(semantic)),
            ("mode", text(mode)),
        ]),
    );

    if let Some(dashboard) = &phase.dashboard {
        let _ = logger.info("[vault] installing VaultFactory on dashboard", None);
        dashboard.register_vault_factory(Rc::new(Routes(runtime)));
        let _ = logger.info(
            "[vault] VaultFactory installed — POST /api/vaults ready",
            None,
        );
    } else {
        let _ = logger.warn(
            "[vault] dashboard unavailable at factory-install time — POST /api/vaults will return 503",
            None,
        );
    }
    Ok(())
}

/// A plain codebase vault for a configured project that no vault indexes yet.
async fn register_project(
    runtime: &RuntimeVaults,
    registry: &VaultRegistry,
    project: &str,
    debounce_ms: f64,
    logger: &'static Logger,
) -> Result<(), AppError> {
    let configured = (!project.is_empty()).then_some(project);
    let owner = configured.and_then(|root| registry.vault_for_path(root, None));
    let indexed = match (configured, &owner) {
        (Some(root), Some(owner)) => {
            owner.kind() == VaultKind::UnityProject
                || canonical_vault_path(&owner.root_path()) == canonical_vault_path(root)
        }
        _ => false,
    };
    match configured {
        Some(root) if !indexed => {
            yield_now().await;
            let id = format!("generic:{}", short_hash(root));
            let vault = runtime.build(id, root.to_owned());
            yield_now().await;
            let vault = vault?;
            yield_now().await;
            let after = watch_after_init(vault.clone(), debounce_ms);
            index_in_background(registry, vault.clone(), "Project vault", Some(after), None)?;
            let _ = logger.info(
                "[vault] auto-registered generic vault from setup config",
                meta([
                    ("id", text(vault.id().as_str())),
                    ("name", text(sb_js::path::basename(root))),
                    ("rootPath", text(root)),
                ]),
            );
        }
        None => {
            let _ = logger.info(
                "[vault] skipping auto-register: no unityProjectPath configured",
                None,
            );
        }
        Some(_) => {
            let _ = logger.info(
                "[vault] skipping auto-register: project already indexed",
                meta([(
                    "vault",
                    owner.map_or(Value::Null, |owner| text(owner.id().as_str())),
                )]),
            );
        }
    }
    Ok(())
}

/// The vault under `<project>/.strada/knowledge/`, where development knowledge accumulates.
async fn register_knowledge(
    registry: &VaultRegistry,
    embedding: Rc<dyn EmbeddingProvider>,
    system: &VaultSystem,
    project: &str,
    debounce_ms: f64,
    registered: &mut bool,
    logger: &'static Logger,
) -> Result<(), AppError> {
    if project.is_empty() {
        let _ = logger.info(
            "[vault] skipping dev-knowledge vault: no unityProjectPath configured",
            None,
        );
        return Ok(());
    }
    // `node:path`, then `node:fs/promises`.
    yield_now().await;
    yield_now().await;
    let root = sb_js::path::join(&[project, ".strada", "knowledge"]);
    std::fs::create_dir_all(&root).map_err(|e| AppError::new(e.to_string()))?;
    yield_now().await;
    yield_now().await;
    let vault: Rc<dyn IVault> = Rc::new(DevKnowledgeVault::new(UnityVaultDeps {
        id: format!("knowledge:{}", short_hash(&root)),
        root_path: root.clone(),
        embedding,
        vector_store: create_vault_vector_store(),
        include_path: None,
        state_dir: None,
        db: system.db.clone(),
        watch_backend: system.watch_backend.clone(),
    })?);
    yield_now().await;
    let after = watch_after_init(vault.clone(), debounce_ms);
    index_in_background(
        registry,
        vault.clone(),
        "Dev-knowledge vault",
        Some(after),
        Some("Dev Knowledge"),
    )?;
    *registered = true;
    let _ = logger.info(
        "[vault] registered dev-knowledge vault",
        meta([("id", text(vault.id().as_str())), ("rootPath", text(&root))]),
    );
    Ok(())
}
