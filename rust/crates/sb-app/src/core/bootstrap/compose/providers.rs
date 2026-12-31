//! `bootstrap.ts` 569-905: provider health, framework knowledge, project checks, disposers,
//! memory, RAG.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::core::bootstrap_disposables::BootstrapDisposables as _;
use sb_contracts::rag::docs::doc_rag_interface::PackageRoot;
use sb_contracts::rag::rag_interface::IRAGPipeline;
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_js::json::Value;
use sb_log::Meta;
use sb_log::logger::Logger;
use sb_providers::agents::context_ceilings::{
    CONTEXT_CEILINGS_FILE, configure_context_ceiling_store,
};
use sb_providers::agents::providers::provider_manager::ProviderManager;
use sb_records::dashboard::metrics::MetricsCollector;
use sb_records::metrics::metrics_recorder::MetricsRecorder;
use sb_records::metrics::metrics_storage::MetricsStorage;
use sb_retrieval::rag::docs::composite_rag_pipeline::CompositeRAGPipeline;
use sb_retrieval::rag::docs::doc_rag_pipeline::DocRAGPipeline;
use sb_retrieval::rag::docs::version_tagger::discover_package_roots;
use sb_retrieval::rag::embeddings::embedding_cache::CachedEmbeddingProvider;
use sb_retrieval::rag::vector_store::FileVectorStore;
use sb_rt::{Task, start};
use sb_toolset::core::tool_registry::ToolRegistry;

use super::host::BootHost;
use crate::core::bootstrap::framework_sync::StartupNotices;
use crate::core::bootstrap::framework_sync::{
    FrameworkSync, FrameworkSyncParams, start_framework_sync,
};
use crate::core::bootstrap::initializers::{initialize_auth, initialize_learning, initialize_rag};
use crate::core::bootstrap_channels::{
    initialize_channel, initialize_dashboard, initialize_rate_limiter,
};
use crate::core::bootstrap_docrag::{DocIndexingPipeline, NamedPackage, index_framework_docs};
use crate::core::bootstrap_memory::{BootEmbedder, BootMemory, initialize_memory};
use crate::core::bootstrap_providers::{
    initialize_ai_provider, is_transient_embedding_verification_error, resolve_and_cache_embeddings,
};
use crate::core::bootstrap_stages::bootstrap_stages_types::{
    BootstrapEmbeddingStatus, KnowledgeStageDeps, LearningResult, OpsMonitoringStageDeps,
    ProviderInitResult, ProviderRuntimeStageDeps, StoppableServer,
};
use crate::core::bootstrap_stages::stage_knowledge::{
    OpsMonitoringParams, initialize_knowledge_stage, initialize_ops_monitoring_stage,
};
use crate::core::bootstrap_stages::stage_providers::initialize_provider_runtime_stage;
use crate::core::bootstrap_stages::stage_runtime::runtime_state::{
    RuntimeStateParams, initialize_runtime_state_stage,
};
use crate::core::bootstrap_wiring::BootstrapDisposables;
use crate::core::channel_activity_registry::ChannelActivityRegistry;
use crate::core::promise::{resolved, started};
use crate::core::runtime_unity_project::resolve_runtime_unity_project_path;

fn meta<const N: usize>(pairs: [(&str, Value); N]) -> Option<Meta> {
    Some(pairs.into_iter().collect())
}

fn text(value: &str) -> Value {
    Value::from(value)
}

/// What the later ranges read from this one.
pub struct ProvidersPhase {
    /// The configuration with the project path the running editor has.
    pub config: Rc<sb_config::config::config_types::Config>,
    pub provider_health_path: String,
    pub framework: FrameworkSync,
    pub strada_deps: Rc<sb_config::config::strada_deps::StradaDepsStatus>,
    pub provider_init: ProviderInitResult<ProviderManager>,
    pub memory: Option<Rc<BootMemory>>,
    pub channel: Rc<dyn sb_channels::channels::hub::hub_channel::HubMember>,
    pub cached_embedding_provider: Option<Rc<CachedEmbeddingProvider>>,
    pub embedding_status: BootstrapEmbeddingStatus,
    /// The one list of the boot report; detached work adds to it late.
    pub startup_notices: StartupNotices,
    pub activity_registry: Rc<ChannelActivityRegistry>,
    pub learning: Rc<LearningResult>,
    pub rag_pipeline: Option<Rc<dyn IRAGPipeline>>,
    pub tool_registry: Rc<ToolRegistry>,
    pub metrics: Rc<MetricsCollector>,
    pub dashboard: Option<Rc<sb_web::dashboard::server::DashboardServer>>,
    /// Shared: later ranges add servers that the teardown of this boot stops too.
    pub stoppable_servers: Rc<std::cell::RefCell<Vec<Rc<dyn StoppableServer>>>>,
    pub rate_limiter: Option<Rc<sb_security::security::rate_limiter::RateLimiter>>,
    pub metrics_storage: Option<Rc<MetricsStorage>>,
    pub metrics_recorder: Option<Rc<MetricsRecorder>>,
    pub runtime_state:
        crate::core::bootstrap_stages::bootstrap_stages_types::RuntimeStateStageResult,
}

struct Docs(DocRAGPipeline);

impl DocIndexingPipeline<Root> for Docs {
    fn initialize(&self) -> Task<Result<(), String>> {
        let docs = self.0.clone();
        start(async move { docs.initialize().await.map_err(|e| e.message) })
    }
    fn index_package(&self, package: &Root) -> Task<Result<(), String>> {
        let (docs, package) = (self.0.clone(), package.0.clone());
        start(async move {
            docs.index_package(&package)
                .await
                .map(drop)
                .map_err(|e| e.message)
        })
    }
}

#[derive(Clone)]
struct Root(PackageRoot);

impl NamedPackage for Root {
    fn name(&self) -> &str {
        &self.0.name
    }
}

thread_local! {
    static SANITIZED: RefCell<Option<Rc<MetricsCollector>>> = const { RefCell::new(None) };
}

fn count_sanitized_secrets(metrics: Rc<MetricsCollector>) {
    SANITIZED.set(Some(metrics));
    sb_log::set_sanitization_callback(Some(std::sync::Arc::new(|count| {
        SANITIZED.with_borrow(|metrics| {
            if let Some(metrics) = metrics {
                metrics.record_secret_sanitized(Some(count as f64));
            }
        });
    })));
}

pub async fn compose_providers(
    channel_type: String,
    config: Rc<sb_config::config::config_types::Config>,
    host: Rc<BootHost>,
    disposables: Rc<BootstrapDisposables>,
    logger: &'static Logger,
) -> Result<ProvidersPhase, sb_contracts::AppError> {
    let resolution = resolve_runtime_unity_project_path(&config.unity_project_path, &host.unity);
    let config = if resolution.effective_project_path == config.unity_project_path {
        config
    } else {
        let mut moved = (*config).clone();
        moved.unity_project_path = resolution.effective_project_path.clone();
        Rc::new(moved)
    };

    let _ = logger.info(
        "Bootstrapping Strada Brain",
        meta([
            ("channel", text(&channel_type)),
            ("projectPath", text(&config.unity_project_path)),
            ("readOnly", Value::Bool(config.security.read_only_mode)),
        ]),
    );

    let db_path = config.memory.db_path.clone();
    let provider_health_path = sb_js::path::join(&[&db_path, "provider-health.json"]);
    host.provider_health.load(&provider_health_path);
    configure_context_ceiling_store(Some(&sb_js::path::join(&[&db_path, CONTEXT_CEILINGS_FILE])));
    let unavailable = host
        .provider_health
        .unavailable_providers()
        .map_err(|e| sb_contracts::AppError::new(e.to_string()))?;
    let cwd = host.deps_host.cwd.clone();
    let _ = logger.info(
        "Provider health restored",
        meta([
            (
                "path",
                text(&sb_js::path::resolve(&[&provider_health_path], || cwd)),
            ),
            (
                "fileExists",
                Value::Bool(std::path::Path::new(&provider_health_path).exists()),
            ),
            (
                "unavailable",
                Value::Array(unavailable.iter().map(|name| text(name)).collect()),
            ),
        ]),
    );
    if resolution.notice.is_some() {
        let _ = logger.warn(
            "Runtime Unity project path mismatch detected",
            meta([
                (
                    "configuredProjectPath",
                    text(&resolution.configured_project_path),
                ),
                (
                    "effectiveProjectPath",
                    text(&resolution.effective_project_path),
                ),
                (
                    "detectedProjectPaths",
                    Value::Array(
                        resolution
                            .detected_project_paths
                            .iter()
                            .map(|path| text(path))
                            .collect(),
                    ),
                ),
                ("source", text(resolution.source)),
            ]),
        );
    }

    sb_security::security::auth_hardened::configure_auth_manager(
        sb_security::security::auth_hardened::AuthConfigPatch {
            jwt_secret: config.security.system_auth.jwt_secret.clone(),
            require_mfa: Some(config.security.system_auth.require_mfa),
            ..Default::default()
        },
    );
    sb_net::common::fetch_with_retry::configure_provider_concurrency(
        config.provider_max_concurrent_requests,
    );

    let strada_deps = sb_config::config::strada_deps::check_strada_deps(
        &host.deps_host,
        &config.unity_project_path,
        Some(&sb_config::config::strada_deps::StradaDependencyOverrides::from(&config.strada)),
        None,
    );
    if !strada_deps.core_installed {
        let _ = logger.warn(
            "Strada.Core not found in project Packages/",
            meta([
                ("projectPath", text(&config.unity_project_path)),
                (
                    "searchedNames",
                    Value::Array(
                        ["strada.core", "com.strada.core", "Strada.Core"]
                            .map(text)
                            .to_vec(),
                    ),
                ),
            ]),
        );
    }
    for warning in &strada_deps.warnings {
        let _ = logger.warn(warning.to_string_lossy(), None);
    }
    if strada_deps.mcp_installed {
        let _ = logger.info(
            "Strada.MCP found",
            meta([
                (
                    "path",
                    strada_deps.mcp_path.as_deref().map_or(Value::Null, text),
                ),
                ("version", strada_deps.mcp_version.clone()),
            ]),
        );
    } else {
        let _ = logger.info(
            "Strada.MCP not found (optional — install for MCP server capabilities)",
            None,
        );
    }

    let framework = start_framework_sync(FrameworkSyncParams {
        config: config.clone(),
        strada_deps: strada_deps.clone(),
        db: host.db.clone(),
        default_git_cache_dir: sb_rt::common::strada_home_entry::resolve_strada_home_entry(&[
            "framework-cache",
        ]),
        watch: host.watch.clone(),
        disposables: disposables.clone(),
        logger,
    });
    let strada_deps = Rc::new(strada_deps);

    let deps = provider_stage_deps(host.clone(), logger);
    let stage = started(initialize_provider_runtime_stage(
        channel_type.clone(),
        config.clone(),
        logger,
        Rc::new(deps),
    ))
    .await?;
    let mut runtime_notices = stage.startup_notices;
    if let Some(notice) = &resolution.notice {
        runtime_notices.push(notice.clone());
    }
    let framework_notice =
        sb_unity::agents::tools::strada::module_folders::describe_framework_install(
            Some(&config.unity_project_path),
            &*host.layout_fs,
        )
        .map_err(|e| sb_contracts::AppError::new(e.to_string()))?;
    if let Some(notice) = framework_notice.filter(|notice| !notice.is_empty()) {
        runtime_notices.push(notice);
    }
    let activity_registry = Rc::new(ChannelActivityRegistry::new(None, None, None));
    let memory = stage.memory_manager;
    let channel = stage.channel;
    let cached = stage.cached_embedding_provider;
    let manager = stage.provider_init.manager.clone();

    if let Some(memory) = &memory {
        let memory = memory.manager.clone();
        disposables.push(
            "memoryManager",
            Box::new(move || {
                start(async move { memory.shutdown().await.map(drop).map_err(|e| e.message) })
            }),
        );
    }
    {
        let channel = channel.clone();
        disposables.push(
            "channel",
            Box::new(move || {
                start(async move { channel.disconnect().await.map_err(|e| e.message) })
            }),
        );
    }
    {
        let manager = manager.clone();
        disposables.push(
            "providerManager",
            Box::new(move || {
                manager.shutdown();
                resolved(Ok(()))
            }),
        );
    }
    if let Some(provider) = &cached {
        let provider = provider.clone();
        disposables.push(
            "cachedEmbeddingProvider",
            Box::new(move || {
                start(async move { provider.shutdown().await.map_err(|e| e.message) })
            }),
        );
    }

    // The concrete pipeline is kept for the documentation wrapper.
    let code_pipeline = Rc::new(RefCell::new(None));
    let knowledge = started(initialize_knowledge_stage(
        config.clone(),
        cached.clone(),
        runtime_notices,
        Some(strada_deps.clone()),
        Rc::new(knowledge_stage_deps(
            host.clone(),
            code_pipeline.clone(),
            logger,
        )),
    ))
    .await?;
    let learning = Rc::new(knowledge.learning_result);
    register_learning_disposers(&learning, &disposables, logger);

    let mut rag_pipeline = knowledge.rag_pipeline;
    let code = code_pipeline.borrow().clone();
    if let (Some(code), Some(embedder)) = (code, cached.clone())
        && rag_pipeline.is_some()
    {
        sb_rt::yield_now().await;
        let roots = discover_package_roots(&strada_deps);
        if !roots.is_empty() {
            let path = sb_js::path::join(&[&db_path, "vectors", "hnsw-docs"]);
            let store = Rc::new(FileVectorStore::new(
                &path,
                IEmbeddingProvider::dimensions(&*embedder),
            ));
            let docs = DocRAGPipeline::new(embedder.clone(), store);
            rag_pipeline = Some(Rc::new(CompositeRAGPipeline::new(
                code,
                docs.clone(),
                embedder,
                roots.clone(),
            )));
            let names: Vec<&str> = roots.iter().map(|root| root.name.as_str()).collect();
            let _ = logger.info(
                "DocRAG enabled: composite pipeline wraps code + framework docs",
                meta([("packages", text(&names.join(", ")))]),
            );
            let roots: Vec<Root> = roots.into_iter().map(Root).collect();
            drop(start(async move {
                index_framework_docs(&Docs(docs), &roots, logger).await;
            }));
        }
    }
    if let Some(pipeline) = &rag_pipeline {
        let pipeline = pipeline.clone();
        disposables.push(
            "ragPipeline",
            Box::new(move || {
                start(async move { pipeline.shutdown().await.map_err(|e| e.message) })
            }),
        );
    }

    let plugin_dirs: Vec<&str> = config.plugin_dirs.iter().map(String::as_str).collect();
    let tool_registry = Rc::new(ToolRegistry::new(&plugin_dirs, host.tool_host.clone()));
    {
        let registry = tool_registry.clone();
        disposables.push(
            "toolRegistry",
            Box::new(move || resolved(registry.shutdown().map_err(|e| e.message))),
        );
    }

    let metrics = Rc::new(MetricsCollector::new());
    count_sanitized_secrets(metrics.clone());
    let ops = started(initialize_ops_monitoring_stage(
        OpsMonitoringParams {
            config: config.clone(),
            logger,
            metrics: metrics.clone(),
            memory_manager: memory.clone(),
            db: host.db.clone(),
        },
        Rc::new(ops_stage_deps(host.clone(), metrics.clone(), logger)),
        host.ops_servers.clone(),
    ))
    .await?;
    if let Some(dashboard) = &ops.dashboard {
        let dashboard = dashboard.clone();
        disposables.push(
            "dashboard",
            Box::new(move || start(async move { dashboard.stop().await })),
        );
    }
    let stoppable_servers = Rc::new(std::cell::RefCell::new(ops.stoppable_servers));
    {
        let servers = stoppable_servers.clone();
        disposables.push(
            "stoppableServers",
            Box::new(move || {
                let held = servers.borrow().clone();
                let stopping: Vec<_> = held.into_iter().map(|s| s.stop()).collect();
                start(async move {
                    for server in stopping {
                        server.await?;
                    }
                    Ok(())
                })
            }),
        );
    }
    if let Some(storage) = &ops.metrics_storage {
        let storage = storage.clone();
        disposables.push(
            "metricsStorage",
            Box::new(move || resolved(storage.close().map_err(|e| e.to_string()))),
        );
    }
    let runtime_state = initialize_runtime_state_stage(
        RuntimeStateParams {
            config: &config,
            logger,
            learning_result: &learning,
            metrics_storage: ops.metrics_storage.clone(),
            metrics_recorder: ops.metrics_recorder.clone(),
            db: host.db.clone(),
        },
        &Default::default(),
    );
    if let Some(interval) = runtime_state.uptime_interval.clone() {
        disposables.push(
            "uptimeInterval",
            Box::new(move || {
                interval.clear();
                resolved(Ok(()))
            }),
        );
    }
    if let Some(identity) = runtime_state.identity_manager.clone() {
        disposables.push(
            "identityManager",
            Box::new(move || {
                let mut identity = identity.borrow_mut();
                resolved(
                    identity
                        .record_shutdown()
                        .and_then(|_| identity.close())
                        .map_err(|e| e.to_string()),
                )
            }),
        );
    }

    Ok(ProvidersPhase {
        config,
        provider_health_path,
        framework,
        strada_deps,
        provider_init: stage.provider_init,
        memory,
        channel,
        cached_embedding_provider: cached,
        embedding_status: stage.embedding_status,
        startup_notices: std::rc::Rc::new(std::cell::RefCell::new(knowledge.startup_notices)),
        activity_registry,
        learning,
        rag_pipeline,
        tool_registry,
        metrics,
        dashboard: ops.dashboard,
        stoppable_servers,
        rate_limiter: ops.rate_limiter,
        metrics_storage: ops.metrics_storage,
        metrics_recorder: ops.metrics_recorder,
        runtime_state,
    })
}

fn register_learning_disposers(
    learning: &Rc<LearningResult>,
    disposables: &BootstrapDisposables,
    logger: &'static Logger,
) {
    let kept = learning.clone();
    disposables.push(
        "learningEventBus",
        Box::new(move || {
            start(async move {
                if let Some(bus) = &kept.event_bus {
                    bus.shutdown().await;
                }
                Ok(())
            })
        }),
    );
    let queue = learning.learning_queue.clone();
    disposables.push(
        "learningQueue",
        Box::new(move || {
            start(async move {
                let Some(queue) = queue else { return Ok(()) };
                let report = queue.shutdown(Default::default()).await;
                if report.durable_abandoned > 0.0 {
                    let _ = logger.warn(
                        "Learning queue shutdown left non-droppable work undone",
                        meta([
                            (
                                "abandoned",
                                Value::Array(report.abandoned.iter().map(|a| text(a)).collect()),
                            ),
                            (
                                "abandonedWithoutFallback",
                                Value::Number(report.abandoned_without_fallback),
                            ),
                        ]),
                    );
                }
                Ok(())
            })
        }),
    );
    let pipeline = learning.pipeline.clone();
    disposables.push(
        "learningPipeline",
        Box::new(move || {
            if let Some(pipeline) = pipeline {
                pipeline.stop();
            }
            resolved(Ok(()))
        }),
    );
    let kept = learning.clone();
    disposables.push(
        "learningStorage",
        Box::new(move || {
            resolved(match &kept.storage {
                Some(storage) => storage.close().map_err(|e| e.to_string()),
                None => Ok(()),
            })
        }),
    );
}

type Embedder = CachedEmbeddingProvider;
type Channel = dyn sb_channels::channels::hub::hub_channel::HubMember;

fn provider_stage_deps(
    host: Rc<BootHost>,
    logger: &'static Logger,
) -> ProviderRuntimeStageDeps<ProviderManager, BootMemory, Channel, Embedder> {
    let (embeddings, provider, memory, channels) = (host.clone(), host.clone(), host.clone(), host);
    ProviderRuntimeStageDeps {
        initialize_auth: Box::new(move |config, channel_type| {
            Ok(initialize_auth(config, channel_type, logger))
        }),
        resolve_and_cache_embeddings: Box::new(move |config| {
            let host = embeddings.clone();
            Box::pin(async move {
                Ok(resolve_and_cache_embeddings(
                    &config,
                    &host.embedding_source,
                    &host.http,
                    logger,
                )
                .await)
            })
        }),
        initialize_ai_provider: Box::new(move |config| {
            let host = provider.clone();
            Box::pin(
                async move { initialize_ai_provider(&config, &host.provider_deps, logger).await },
            )
        }),
        initialize_memory: Box::new(move |config, embedder| {
            let host = memory.clone();
            Box::pin(async move {
                let embedder = embedder.map(|e| e as Rc<dyn BootEmbedder>);
                Ok(
                    initialize_memory(config, logger, embedder, host.memory_deps.clone())
                        .await
                        .map(Rc::new),
                )
            })
        }),
        initialize_channel: Box::new(move |channel_type, config, auth| {
            let host = channels.clone();
            Box::pin(async move {
                initialize_channel(&channel_type, &config, &auth, &host.channel_host).await
            })
        }),
        is_transient_embedding_verification_error: Box::new(
            is_transient_embedding_verification_error,
        ),
    }
}

fn knowledge_stage_deps(
    host: Rc<BootHost>,
    code_pipeline: Rc<RefCell<Option<sb_retrieval::rag::rag_pipeline::RAGPipeline>>>,
    logger: &'static Logger,
) -> KnowledgeStageDeps<Embedder> {
    let (rag, learning) = (host.clone(), host);
    KnowledgeStageDeps {
        initialize_rag: Box::new(move |config, cached| {
            let (env, code_pipeline) = (rag.env.clone(), code_pipeline.clone());
            Box::pin(
                async move { Ok(initialize_rag(config, logger, env, cached, code_pipeline).await) },
            )
        }),
        initialize_learning: Box::new(move |config, embedder, strada_deps| {
            let db = learning.db.clone();
            Box::pin(async move {
                Ok(initialize_learning(config, logger, embedder, strada_deps, db).await)
            })
        }),
    }
}

fn ops_stage_deps(
    host: Rc<BootHost>,
    metrics: Rc<MetricsCollector>,
    logger: &'static Logger,
) -> OpsMonitoringStageDeps<BootMemory> {
    OpsMonitoringStageDeps {
        initialize_dashboard: Box::new(move |config, memory| {
            let (host, metrics) = (host.clone(), metrics.clone());
            Box::pin(async move {
                let memory = memory.map(|m| m.manager.clone());
                initialize_dashboard(&config, metrics, memory, &host.dashboard_host, logger).await
            })
        }),
        initialize_rate_limiter: Box::new(move |config| {
            initialize_rate_limiter(config, logger)
                .map_err(|e| sb_contracts::AppError::new(e.to_string()))
        }),
    }
}
