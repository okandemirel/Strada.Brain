//! Boot stages: knowledge (RAG, learning), ops monitoring, and the vaults.

mod vaults;

use std::rc::Rc;

use sb_config::config::config_types::Config;
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::AppError;
use sb_contracts::memory::manager::IMemoryManager;
use sb_js::json::Value;
use sb_log::Meta;
use sb_log::logger::Logger;
use sb_log::runtime_paths::Env;
use sb_records::dashboard::metrics::{MemoryStats as PrometheusMemoryStats, MetricsCollector};
use sb_records::metrics::metrics_recorder::MetricsRecorder;
use sb_records::metrics::metrics_storage::MetricsStorage;
use sb_rt::{Task, all, start, yield_now};
use sb_sqlite::Db;
use sb_web::dashboard::prometheus::{PrometheusMetrics, PrometheusOptions};
use sb_web::dashboard::server::DashboardServer;
use sb_web::dashboard::websocket_server::{
    WebSocketDashboardServer, WebSocketDashboardServerOptions,
};

pub use vaults::*;

use super::bootstrap_stages_types::{
    KnowledgeStageDeps, KnowledgeStageResult, OpsMonitoringStageDeps, OpsMonitoringStageResult,
    StoppableServer,
};
use crate::core::bootstrap_memory::BootMemory;
use crate::core::promise::started;

pub async fn initialize_knowledge_stage<E: 'static>(
    config: Rc<Config>,
    cached_embedding_provider: Option<Rc<E>>,
    mut startup_notices: Vec<String>,
    // What bootstrap found installed; the learning seeds depend on it.
    strada_deps: Option<Rc<StradaDepsStatus>>,
    deps: Rc<KnowledgeStageDeps<E>>,
) -> Result<KnowledgeStageResult, AppError> {
    let rag = started((deps.initialize_rag)(
        config.clone(),
        cached_embedding_provider.clone(),
    ))
    .await?;
    if let Some(notice) = rag.notice.filter(|notice| !notice.is_empty()) {
        startup_notices.push(notice);
    }

    let learning_result = started((deps.initialize_learning)(
        config,
        cached_embedding_provider,
        strada_deps,
    ))
    .await?;
    startup_notices.extend(learning_result.notices.iter().cloned());

    Ok(KnowledgeStageResult {
        rag_pipeline: rag.pipeline,
        learning_result,
        startup_notices,
    })
}

/// A server this stage starts.
pub trait OpsServer: StoppableServer {
    fn start(self: Rc<Self>) -> Task<Result<(), AppError>>;
}

impl StoppableServer for WebSocketDashboardServer {
    fn stop(self: Rc<Self>) -> Task<Result<(), String>> {
        start(async move {
            WebSocketDashboardServer::stop(&self).await;
            Ok(())
        })
    }
}

impl OpsServer for WebSocketDashboardServer {
    fn start(self: Rc<Self>) -> Task<Result<(), AppError>> {
        start(async move {
            WebSocketDashboardServer::start(&self)
                .await
                .map_err(|error| AppError::new(error.to_string()))
        })
    }
}

impl StoppableServer for PrometheusMetrics {
    fn stop(self: Rc<Self>) -> Task<Result<(), String>> {
        start(async move {
            PrometheusMetrics::stop(&self).await;
            Ok(())
        })
    }
}

impl OpsServer for PrometheusMetrics {
    fn start(self: Rc<Self>) -> Task<Result<(), AppError>> {
        start(async move {
            PrometheusMetrics::start(&self)
                .await
                .map_err(|error| AppError::new(error.to_string()))
        })
    }
}

impl StoppableServer for DashboardServer {
    fn stop(self: Rc<Self>) -> Task<Result<(), String>> {
        start(async move {
            DashboardServer::stop(&self).await;
            Ok(())
        })
    }
}

type MakeServer<O> = Box<dyn Fn(O) -> Result<Rc<dyn OpsServer>, AppError>>;

/// How the two listeners are built.
pub struct OpsServers {
    pub web_socket: MakeServer<WebSocketDashboardServerOptions>,
    pub prometheus: MakeServer<PrometheusOptions>,
}

/// The product's listeners.
pub fn default_ops_servers(env: Rc<Env>) -> OpsServers {
    let web_socket_env = env.clone();
    OpsServers {
        web_socket: Box::new(move |options| {
            let server = WebSocketDashboardServer::new(options, &web_socket_env)
                .map_err(|error| AppError::new(error.to_string()))?;
            Ok(Rc::new(server) as Rc<dyn OpsServer>)
        }),
        prometheus: Box::new(move |options| {
            let server = PrometheusMetrics::new(options, &env)
                .map_err(|error| AppError::new(error.to_string()))?;
            Ok(Rc::new(server) as Rc<dyn OpsServer>)
        }),
    }
}

/// The memory whose figures the listeners show.
pub trait StatsMemory {
    fn memory_manager(&self) -> Rc<dyn IMemoryManager>;
}

impl StatsMemory for BootMemory {
    fn memory_manager(&self) -> Rc<dyn IMemoryManager> {
        self.manager.clone()
    }
}

pub struct OpsMonitoringParams<Mem: ?Sized> {
    pub config: Rc<Config>,
    pub logger: &'static Logger,
    pub metrics: Rc<MetricsCollector>,
    pub memory_manager: Option<Rc<Mem>>,
    /// The database thread of the metrics store.
    pub db: Db,
}

fn meta<const N: usize>(pairs: [(&str, Value); N]) -> Option<Meta> {
    Some(pairs.into_iter().collect())
}

pub async fn initialize_ops_monitoring_stage<Mem: StatsMemory + ?Sized + 'static>(
    params: OpsMonitoringParams<Mem>,
    deps: Rc<OpsMonitoringStageDeps<Mem>>,
    servers: Rc<OpsServers>,
) -> Result<OpsMonitoringStageResult, AppError> {
    let OpsMonitoringParams {
        config,
        logger,
        metrics,
        memory_manager,
        db,
    } = params;
    let dashboard = started((deps.initialize_dashboard)(
        config.clone(),
        memory_manager.clone(),
    ))
    .await?;

    let mut stoppable: Vec<Rc<dyn StoppableServer>> = Vec::new();
    let manager = memory_manager.map(|memory| memory.memory_manager());
    let listening: Result<(), AppError> = async {
        if config.websocket_dashboard.enabled {
            // `await import(...)`.
            yield_now().await;
            let stats = manager.clone();
            let server = (servers.web_socket)(WebSocketDashboardServerOptions {
                port: config.websocket_dashboard.port,
                bind_host: Some(config.bind_host.clone()),
                auth_token: config.websocket_dashboard.auth_token.clone(),
                allowed_origins: config.websocket_dashboard.allowed_origins.clone(),
                metrics: metrics.clone(),
                get_memory_stats: Rc::new(move || {
                    let Some(memory) = &stats else {
                        return Ok(None);
                    };
                    Ok(Some(Value::Object(memory.get_stats_view()?)))
                }),
                get_plugins_stats: None,
                allowed_hosts: None,
                max_auth_attempts: None,
                auth_lockout_ms: None,
            })?;
            server.clone().start().await?;
            stoppable.push(server);
            let token = config.websocket_dashboard.auth_token.as_deref();
            if token.is_none_or(str::is_empty) {
                let _ = logger.info(
                    "WebSocket dashboard enabled without static auth token; command mode is read-only",
                    None,
                );
            }
            let _ = logger.info(
                "WebSocket dashboard started",
                meta([("port", config.websocket_dashboard.port.into())]),
            );
        }

        if config.prometheus.enabled {
            yield_now().await;
            let stats = manager.clone();
            let server = (servers.prometheus)(PrometheusOptions {
                port: config.prometheus.port,
                metrics: metrics.clone(),
                get_memory_stats: Rc::new(move || {
                    let Some(stats) = &stats else { return Ok(None) };
                    let stats = stats.get_stats().map_err(|error| error.message)?;
                    Ok(Some(PrometheusMemoryStats {
                        total_entries: stats.total_entries,
                        has_analysis_cache: stats.has_analysis_cache,
                    }))
                }),
                // Owner list W10-31: a plugin count is published and never filled. Nothing
                // but this member belongs to it.
                get_plugins_stats: None,
                bind_host: Some(config.bind_host.clone()),
                allowed_hosts: None,
            })?;
            server.clone().start().await?;
            stoppable.push(server);
            let _ = logger.warn(
                "SECURITY: Prometheus metrics endpoint has no authentication — restrict access at network level",
                None,
            );
            let _ = logger.info(
                "Prometheus metrics started",
                meta([("port", config.prometheus.port.into())]),
            );
        }
        Ok(())
    }
    .await;

    if let Err(error) = listening {
        // A listener that fails to start aborts boot, and the servers started before it are
        // not on the teardown stack yet.
        // `async (server) => server.stop()`: an answer that is a promise itself is taken over in
        // a turn of its own.
        let stop = |server: Rc<dyn StoppableServer>| {
            start(async move {
                let stopping = server.stop();
                yield_now().await;
                stopping.await
            })
        };
        let mut stops: Vec<_> = stoppable.iter().map(|s| stop(s.clone())).collect();
        if let Some(dashboard) = &dashboard {
            stops.push(stop(dashboard.clone()));
        }
        all(stops).await;
        return Err(error);
    }

    let rate_limiter = (deps.initialize_rate_limiter)(&config)?;

    let db_path = sb_js::path::join(&[config.memory.db_path.as_str(), "learning.db"]);
    let storage = Rc::new(MetricsStorage::new(db, db_path.as_str()));
    let mut metrics_recorder = None;
    match storage.initialize() {
        Ok(()) => {
            metrics_recorder = Some(Rc::new(MetricsRecorder::new(storage.clone())));
            let _ = logger.info(
                "Metrics storage initialized",
                meta([("dbPath", db_path.as_str().into())]),
            );
        }
        Err(error) => {
            let _ = logger.warn(
                "Metrics storage initialization failed",
                meta([("error", error.to_string().into())]),
            );
        }
    }

    Ok(OpsMonitoringStageResult {
        dashboard,
        stoppable_servers: stoppable,
        rate_limiter,
        metrics_storage: Some(storage),
        metrics_recorder,
    })
}
