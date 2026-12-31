//! `initializeRuntimeStateStage` and `initializeSessionRuntimeStage` (`stage-runtime.ts`).

use std::cell::RefCell;
use std::rc::Rc;

use sb_config::config::config_types::Config;
use sb_contracts::AppError;
use sb_js::json::Value;
use sb_js::number::number_to_string;
use sb_learning::agents::instinct_retriever::{
    InstinctRetriever, InstinctRetrieverOptions, OutcomeHook,
};
use sb_learning::agents::trajectory_replay_retriever::TrajectoryReplayRetriever;
use sb_learning::learning::matching::pattern_matcher::ScopeContext;
use sb_learning::learning::runtime_artifact_manager::RuntimeArtifactManager;
use sb_log::Meta;
use sb_log::logger::Logger;
use sb_log::runtime_paths::{Env, RuntimePathOptions, resolve_runtime_paths};
use sb_prompt::agents::soul::soul_loader::{SoulLoader, SoulLoaderOptions};
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_records::identity::identity_state::IdentityStateManager;
use sb_records::metrics::metrics_recorder::MetricsRecorder;
use sb_records::metrics::metrics_storage::MetricsStorage;
use sb_rt::date_now;
use sb_security::security::dm_policy::DMPolicy;
use sb_sqlite::Db;
use sb_turn::agents::providers::selection::chosen_provider::{BootProviders, chosen_provider};

use crate::core::bootstrap_memory::BootMemory;
use crate::core::bootstrap_stages::bootstrap_stages_types::{
    LearningResult, RuntimeStateStageDeps, RuntimeStateStageResult, SessionRuntimeStageDeps,
    SessionRuntimeStageResult, SharedIdentity,
};
use sb_memory::memory::unified::session_summarizer::SessionSummarizer;
use sb_memory::memory::unified::task_execution_store::TaskExecutionStore;
use sb_memory::memory::unified::user_profile_store::UserProfileStore;

fn meta<const N: usize>(pairs: [(&str, Value); N]) -> Option<Meta> {
    Some(pairs.into_iter().collect())
}

pub struct RuntimeStateParams<'a> {
    pub config: &'a Config,
    pub logger: &'static Logger,
    pub learning_result: &'a LearningResult,
    pub metrics_storage: Option<Rc<MetricsStorage>>,
    pub metrics_recorder: Option<Rc<MetricsRecorder>>,
    /// The database thread of the metrics and identity stores.
    pub db: Db,
}

pub fn initialize_runtime_state_stage(
    params: RuntimeStateParams<'_>,
    deps: &RuntimeStateStageDeps,
) -> RuntimeStateStageResult {
    let logger = params.logger;
    let config = params.config;
    let db_path = |name: &str| sb_js::path::join(&[config.memory.db_path.as_str(), name]);
    let mut metrics_storage = params.metrics_storage;
    let mut metrics_recorder = params.metrics_recorder;

    if metrics_storage.is_none() {
        let path = db_path("learning.db");
        let storage = match &deps.create_metrics_storage {
            Some(create) => create(&path),
            None => Rc::new(MetricsStorage::new(params.db.clone(), path.as_str())),
        };
        match storage.initialize() {
            Ok(()) => {
                metrics_storage = Some(storage.clone());
                metrics_recorder = Some(match &deps.create_metrics_recorder {
                    Some(create) => create(storage),
                    None => Rc::new(MetricsRecorder::new(storage)),
                });
                let _ = logger.info(
                    "Metrics storage initialized",
                    meta([("dbPath", path.as_str().into())]),
                );
            }
            Err(error) => {
                let _ = logger.warn(
                    "Metrics storage initialization failed",
                    meta([("error", error.to_string().as_str().into())]),
                );
            }
        }
    }

    let path = db_path("identity.db");
    let identity: SharedIdentity = match &deps.create_identity_manager {
        Some(create) => create(&path, &config.agent_name),
        None => Rc::new(RefCell::new(IdentityStateManager::new(
            params.db.clone(),
            path.as_str(),
            Some(config.agent_name.clone()),
        ))),
    };
    let mut uptime_interval = None;
    let identified = (|| {
        let mut manager = identity.borrow_mut();
        manager.initialize()?;
        manager.record_boot()?;
        manager.set_project_context(config.unity_project_path.as_str());
        Ok::<_, sb_sqlite::DbError>(())
    })();
    match identified {
        Ok(()) => {
            let shared = identity.clone();
            let mut last_flush_time = date_now();
            uptime_interval = Some(sb_rt::set_interval(60_000.0, move || {
                let now = date_now();
                let flushed = {
                    let mut manager = shared.borrow_mut();
                    manager.update_uptime(now - last_flush_time);
                    manager.flush()
                };
                match flushed {
                    Ok(()) => last_flush_time = now,
                    // A throw out of a timer callback.
                    Err(error) => sb_rt::uncaught(sb_rt::Thrown(error.to_string())),
                }
            }));
            let manager = identity.borrow();
            let _ = logger.info(
                "Identity initialized",
                meta([
                    ("bootNumber", manager.get_state().boot_count.into()),
                    ("wasCrash", manager.was_crash().into()),
                ]),
            );
        }
        Err(error) => {
            let _ = logger.warn(
                "Identity initialization failed",
                meta([("error", error.to_string().as_str().into())]),
            );
        }
    }
    // The original keeps the manager it made even when starting it failed.
    let identity_manager = Some(identity);

    let learning = params.learning_result;
    let runtime_artifact_manager =
        match &learning.pipeline {
            Some(pipeline) => Some(Rc::new(pipeline.get_runtime_artifact_manager().shared())),
            None => learning.storage.clone().map(|storage| {
                match &deps.create_runtime_artifact_manager {
                    Some(create) => create(storage),
                    None => Rc::new(RuntimeArtifactManager::new(storage)),
                }
            }),
        };

    let instinct_retriever = learning.pattern_matcher.clone().map(|matcher| {
        let boot_count = identity_manager
            .as_ref()
            .map(|identity| identity.borrow().get_state().boot_count);
        let cross = &config.cross_session;
        let scope_context = ScopeContext {
            project_path: config.unity_project_path.clone(),
            scope_filter: cross.scope_filter,
            user_id: None,
            max_age_days: Some(cross.max_age_days),
            recency_boost: cross.recency_boost,
            scope_boost: cross.scope_boost,
            current_boot_count: boot_count,
            current_session_id: Some(format!(
                "boot-{}",
                number_to_string(boot_count.unwrap_or(0.0))
            )),
        };
        // Task outcomes reach the stored confidence through the pipeline's evidence path.
        let on_outcome: Option<OutcomeHook> = learning.pipeline.clone().map(|pipeline| {
            let hook: OutcomeHook = Rc::new(move |instinct_id: &str, success| {
                pipeline
                    .record_instinct_outcome_evidence(instinct_id, success)
                    .map_err(|error| AppError::new(error.to_string()))
            });
            hook
        });
        match &deps.create_instinct_retriever {
            Some(create) => create(
                matcher,
                scope_context,
                learning.storage.clone(),
                metrics_recorder.clone(),
                on_outcome,
            ),
            None => Rc::new(InstinctRetriever::new(
                (*matcher).clone(),
                InstinctRetrieverOptions {
                    scope_context: Some(scope_context),
                    storage: learning.storage.clone(),
                    metrics_recorder: metrics_recorder.clone(),
                    on_outcome,
                },
            )),
        }
    });

    let trajectory_replay_retriever =
        learning
            .storage
            .clone()
            .map(|storage| match &deps.create_trajectory_replay_retriever {
                Some(create) => create(storage),
                None => Rc::new(TrajectoryReplayRetriever::new(storage, None)),
            });

    if let Some(pipeline) = &learning.pipeline {
        pipeline.set_project_path(&config.unity_project_path);
        pipeline.set_promotion_threshold(config.cross_session.promotion_threshold);
        // Boot evolution pass, after the project scope is set.
        pipeline.tick_evolution();
    }

    RuntimeStateStageResult {
        metrics_storage,
        metrics_recorder,
        identity_manager,
        uptime_interval,
        runtime_artifact_manager,
        instinct_retriever,
        trajectory_replay_retriever,
    }
}

/// `getUserProfileStore()` and `getTaskExecutionStore()` of a memory that is an
/// `AgentDBAdapter`.
pub type AgentDbStores = (Option<Rc<UserProfileStore>>, Option<Rc<TaskExecutionStore>>);

/// A memory manager as the session stage asks it.
pub trait SessionMemory {
    /// `None` for a memory that is not an `AgentDBAdapter`.
    fn agent_db_stores(&self) -> Option<AgentDbStores>;
}

impl SessionMemory for BootMemory {
    fn agent_db_stores(&self) -> Option<AgentDbStores> {
        self.agentdb
            .as_ref()
            .map(|db| (db.get_user_profile_store(), db.get_task_execution_store()))
    }
}

pub struct SessionRuntimeParams {
    pub config: Rc<Config>,
    pub logger: &'static Logger,
    pub memory_manager: Option<Rc<dyn SessionMemory>>,
    pub providers: Rc<dyn BootProviders>,
    pub env: Env,
    /// Where the original's module lies (`import.meta.url`), for the runtime paths.
    pub module_dir: String,
}

pub async fn initialize_session_runtime_stage(
    params: SessionRuntimeParams,
    deps: &SessionRuntimeStageDeps,
) -> Result<SessionRuntimeStageResult, AppError> {
    let runtime_paths = resolve_runtime_paths(&RuntimePathOptions {
        env: Some(params.env.clone()),
        module_dir: Some(params.module_dir.clone()),
        ..RuntimePathOptions::default()
    });
    let mut channel_overrides = Vec::new();
    for channel in ["telegram", "discord", "slack", "web"] {
        let key = format!("SOUL_FILE_{}", channel.to_ascii_uppercase());
        if let Some(value) = params.env.get(&key).filter(|v| !v.is_empty()) {
            channel_overrides.push((channel.to_owned(), value.clone()));
        }
    }
    let base_path = runtime_paths.config_root;
    let options = SoulLoaderOptions {
        soul_file: Some(
            params
                .env
                .get("SOUL_FILE")
                .cloned()
                .unwrap_or_else(|| "soul.md".to_owned()),
        ),
        channel_overrides,
        watch_interval_ms: None,
    };
    let soul_loader = match &deps.create_soul_loader {
        Some(create) => create(&base_path, options),
        None => SoulLoader::new(&base_path, options),
    };
    soul_loader
        .clone()
        .initialize()
        .await
        .map_err(|error| AppError::new(error.to_string()))?;

    let mut session_summarizer = None;
    let mut user_profile_store = None;
    let mut task_execution_store = None;
    let stores = params
        .memory_manager
        .as_ref()
        .and_then(|memory| memory.agent_db_stores());
    if let Some((profile_store, execution_store)) = stores {
        user_profile_store = profile_store;
        if let Some(execution_store) = execution_store {
            task_execution_store = Some(execution_store.clone());
            match chosen_provider(params.providers.clone(), WorkloadType::Analysis) {
                Ok(provider) => {
                    session_summarizer = Some(match &deps.create_session_summarizer {
                        Some(create) => create(provider, execution_store),
                        None => Rc::new(SessionSummarizer::new(provider, execution_store)),
                    });
                    let _ = params.logger.info(
                        "SessionSummarizer wired for session-end summarization",
                        None,
                    );
                }
                Err(_) => {
                    let _ = params
                        .logger
                        .debug("SessionSummarizer wiring skipped", None);
                }
            }
        }
    }

    Ok(SessionRuntimeStageResult {
        soul_loader,
        session_summarizer,
        user_profile_store,
        task_execution_store,
        dm_policy: match &deps.create_dm_policy {
            Some(create) => create(),
            None => Rc::new(DMPolicy::new()),
        },
    })
}
