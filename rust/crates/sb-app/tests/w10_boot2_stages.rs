//! The cases of `src/core/bootstrap-stages.test.ts` for the stages up to the session runtime
//! that no other file ports. A real collaborator stands where the original's case had a fake,
//! and the case reads off it what the original read off the fake.

#![allow(clippy::unwrap_used, clippy::disallowed_methods, clippy::float_cmp)]

#[path = "w10_boot3_support/providers.rs"]
mod providers;
#[path = "w10_boot3_support/stage.rs"]
mod stage;
mod w10_boot3_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_app::core::bootstrap_providers::is_transient_embedding_verification_error;
use sb_app::core::bootstrap_stages::bootstrap_stages_types::{
    BootstrapEmbeddingStatus, EmbeddingState, GoalContextStageDeps, KnowledgeStageDeps,
    LearningResult, RagResult, RuntimeStateStageDeps, SessionRuntimeStageDeps,
};
use sb_app::core::bootstrap_stages::stage_finalization::{
    BeforeConnect, ChannelStartupParams, finalize_channel_startup_stage,
};
use sb_app::core::bootstrap_stages::stage_goals::{
    GoalContextParams, initialize_goal_context_stage,
};
use sb_app::core::bootstrap_stages::stage_knowledge::initialize_knowledge_stage;
use sb_app::core::bootstrap_stages::stage_providers::verify_embedding_provider_connection;
use sb_app::core::bootstrap_stages::stage_runtime::runtime_state::{
    AgentDbStores, RuntimeStateParams, SessionMemory, SessionRuntimeParams,
    initialize_runtime_state_stage, initialize_session_runtime_stage,
};
use sb_config::config::config_types::Config;
use sb_config::config::strada_deps::{
    StradaDepInstallSource, StradaDepsStatus, StradaFrameworkCheckout,
};
use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{
    IChannelCore, IChannelReceiver, IChannelSender, MessageHandler, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::{Channel, IChannelAdapter};
use sb_contracts::learning::types::{DEFAULT_LEARNING_CONFIG, RuntimeArtifactState};
use sb_contracts::memory::unified::unified_memory_interface::{
    QuantizationType, default_memory_config,
};
use sb_contracts::rag::traits::{IEmbeddingProvider, IRAGPipeline, IndexProjectOptions};
use sb_contracts::rag::types::{
    ContextBudget, EmbeddingBatch, EmbeddingUsage, IndexingStats, SearchOptions, SearchResult,
};
use sb_js::JsString;
use sb_log::Level;
use sb_log::logger::Logger;
use sb_log::runtime_paths::Env;
use sb_memory::memory::unified::agentdb_memory::AgentDbMemory;
use sb_retrieval::rag::embeddings::embedding_cache::CachedEmbeddingProvider;
use sb_toolset::core::tool_registry::StradaMcpLoadFailure;
use sb_values::common::capability_contract::{BootReport, CapabilityStatus};
use w10_boot3_support::{TempDir, resolved, run};

/// The level, text and fields of every line `logger` holds.
fn lines(logger: &Logger) -> Vec<(Level, String, String)> {
    logger
        .ring_buffer()
        .into_iter()
        .map(|line| {
            let fields =
                sb_js::json::stringify(&sb_js::json::Value::Object(line.meta.unwrap_or_default()))
                    .unwrap();
            (line.level, line.message.to_string_lossy(), fields)
        })
        .collect()
}

fn logged(logger: &Logger, level: Level, message: &str) -> Vec<String> {
    lines(logger)
        .into_iter()
        .filter(|(at, text, _)| *at == level && text == message)
        .map(|(_, _, fields)| fields)
        .collect()
}

// ── embedding verification ─────────────────────────────────────────────────

/// An embedder declaring 16 dimensions: it fails as told, or answers vectors of 32.
struct Embedder(Result<(), &'static str>);

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Embedder {
    fn name(&self) -> String {
        "ollama:qwen3-embedding".to_owned()
    }
    fn dimensions(&self) -> f64 {
        16.0
    }
    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        self.0.map_err(AppError::new)?;
        Ok(EmbeddingBatch {
            embeddings: texts.iter().map(|_| vec![0.1; 32]).collect(),
            usage: EmbeddingUsage {
                total_tokens: 1.0,
                prompt_tokens: None,
            },
            model: None,
            dimensions: None,
        })
    }
}

fn embedding(provider: &str) -> BootstrapEmbeddingStatus {
    BootstrapEmbeddingStatus {
        state: EmbeddingState::Active,
        rag_enabled: true,
        configured_provider: provider.to_owned(),
        configured_model: None,
        configured_dimensions: None,
        resolved_provider_name: None,
        resolution_source: None,
        active_dimensions: None,
        verified: false,
        using_hash_fallback: false,
        notice: None,
    }
}

/// Verifies an [`Embedder`] behind the cache the boot puts in front of one.
fn verified(
    answer: Result<(), &'static str>,
    check: impl FnOnce(
        &Rc<CachedEmbeddingProvider>,
        Option<Rc<CachedEmbeddingProvider>>,
        BootstrapEmbeddingStatus,
    ) + 'static,
) {
    run(async move {
        let dir = TempDir::new().unwrap();
        let logger = stage::logger(&resolved(&dir));
        let provider = Rc::new(CachedEmbeddingProvider::new(
            Rc::new(Embedder(answer)),
            Default::default(),
        ));
        let result = verify_embedding_provider_connection(
            Some(provider.clone()),
            embedding("auto"),
            logger,
            is_transient_embedding_verification_error,
        )
        .await;
        check(
            &provider,
            result.cached_embedding_provider,
            result.embedding_status,
        );
    });
}

#[test]
fn a_transient_verification_failure_keeps_live_embeddings() {
    verified(Err("fetch failed"), |provider, kept, status| {
        assert!(Rc::ptr_eq(&kept.unwrap(), provider));
        assert!(matches!(status.state, EmbeddingState::Active));
        assert!(!status.verified);
        assert!(!status.using_hash_fallback);
        assert!(status.notice.unwrap().contains("retrying on demand"));
    });
}

#[test]
fn the_size_the_vectors_really_have_is_adopted_and_said() {
    verified(Ok(()), |provider, kept, status| {
        assert!(Rc::ptr_eq(&kept.unwrap(), provider));
        assert_eq!(provider.dimensions(), 32.0);
        assert!(status.verified);
        assert_eq!(status.active_dimensions, Some(32.0));
        let notice = status.notice.unwrap();
        assert!(
            notice.find("16").unwrap() < notice.find("32").unwrap(),
            "{notice}"
        );
    });
}

#[test]
fn a_refused_key_falls_back_to_hash_embeddings() {
    verified(
        Err("OpenAI API error 401: invalid_api_key"),
        |_, kept, status| {
            assert!(kept.is_none());
            assert!(matches!(status.state, EmbeddingState::Degraded));
            assert!(!status.verified);
            assert!(status.using_hash_fallback);
            assert!(
                status
                    .notice
                    .unwrap()
                    .contains("falling back to hash embeddings")
            );
        },
    );
}

// ── the knowledge stage ────────────────────────────────────────────────────

struct Rag;

#[async_trait::async_trait(?Send)]
impl IRAGPipeline for Rag {
    async fn initialize(&self) -> Result<(), AppError> {
        unreachable!("the stage takes a built pipeline")
    }
    async fn shutdown(&self) -> Result<(), AppError> {
        unreachable!("the stage takes a built pipeline")
    }
    async fn index_file(&self, _: &str, _: &str) -> Result<f64, AppError> {
        unreachable!("the stage takes a built pipeline")
    }
    async fn remove_file(&self, _: &str) -> Result<(), AppError> {
        unreachable!("the stage takes a built pipeline")
    }
    async fn index_project(
        &self,
        _: &str,
        _: Option<IndexProjectOptions>,
    ) -> Result<IndexingStats, AppError> {
        unreachable!("the stage takes a built pipeline")
    }
    async fn search(
        &self,
        _: &JsString,
        _: Option<SearchOptions>,
    ) -> Result<Vec<SearchResult>, AppError> {
        unreachable!("the stage takes a built pipeline")
    }
    fn format_context(
        &self,
        _: &[SearchResult],
        _: Option<&ContextBudget>,
    ) -> Result<JsString, AppError> {
        unreachable!("the stage takes a built pipeline")
    }
    fn get_stats(&self) -> Result<IndexingStats, AppError> {
        unreachable!("the stage takes a built pipeline")
    }
}

#[test]
fn the_knowledge_stage_gathers_the_rag_and_learning_notices() {
    run(async {
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        let storage = learning_storage(&root);
        let learning = Rc::new(learning_pipeline(&storage));
        let rag: Rc<dyn IRAGPipeline> = Rc::new(Rag);
        let (handed_rag, handed_learning) = (rag.clone(), learning.clone());
        let deps: KnowledgeStageDeps<Embedder> = KnowledgeStageDeps {
            initialize_rag: Box::new(move |_, _| {
                let pipeline = Some(handed_rag.clone());
                Box::pin(async move {
                    Ok(RagResult {
                        pipeline,
                        cached_provider: None,
                        notice: Some("rag notice".to_owned()),
                    })
                })
            }),
            initialize_learning: Box::new(move |_, _, _| {
                let pipeline = Some(handed_learning.clone());
                Box::pin(async move {
                    Ok(LearningResult {
                        pipeline,
                        notices: vec!["learning notice".to_owned()],
                        ..LearningResult::default()
                    })
                })
            }),
        };
        let result = initialize_knowledge_stage(
            Rc::new(stage::config(&root, &[])),
            None,
            vec!["provider notice".to_owned()],
            None,
            Rc::new(deps),
        )
        .await
        .unwrap();
        assert!(Rc::ptr_eq(&result.rag_pipeline.unwrap(), &rag));
        assert!(Rc::ptr_eq(
            &result.learning_result.pipeline.unwrap(),
            &learning
        ));
        assert_eq!(
            result.startup_notices,
            ["provider notice", "rag notice", "learning notice"]
        );
    });
}

// ── the channel's start ────────────────────────────────────────────────────

/// A channel that keeps the order of what happened.
struct Line(Rc<RefCell<Vec<&'static str>>>);

#[async_trait::async_trait(?Send)]
impl IChannelCore for Line {
    fn name(&self) -> String {
        "web".to_owned()
    }
    async fn connect(&self) -> Result<(), AppError> {
        self.0.borrow_mut().push("connect");
        Ok(())
    }
    async fn disconnect(&self) -> Result<(), AppError> {
        Ok(())
    }
    fn is_healthy(&self) -> bool {
        true
    }
}

impl IChannelReceiver for Line {
    fn on_message(&self, _: MessageHandler) {}
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Line {
    async fn send_text(&self, _: &str, _: &JsString) -> Result<(), AppError> {
        unreachable!("nothing is sent at the start")
    }
    async fn send_markdown(
        &self,
        _: &str,
        _: &JsString,
        _: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        unreachable!("nothing is sent at the start")
    }
}

impl Channel for Line {}
impl IChannelAdapter for Line {}

/// The original's parameters of a case, with `change` made to them.
fn started(
    change: impl FnOnce(&mut ChannelStartupParams, &mut Config, Rc<RefCell<Vec<&'static str>>>)
    + 'static,
    check: impl FnOnce(BootReport, Vec<(Level, String, String)>, Vec<&'static str>) + 'static,
) {
    run(async move {
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        let module_dir = format!("{root}/install/dist/core");
        std::fs::create_dir_all(&module_dir).unwrap();
        std::fs::write(format!("{root}/install/package.json"), "{}").unwrap();
        let logger = stage::logger(&root);
        let order: Rc<RefCell<Vec<&'static str>>> = Rc::default();
        let mut config = stage::config(&root, &[]);
        let env: Env = [("HOME", root.clone()), ("TMPDIR", root.clone())]
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect();
        let mut status = embedding("auto");
        status.verified = true;
        let mut params = ChannelStartupParams {
            before_channel_connect: None,
            channel: Rc::new(Line(order.clone())),
            logger,
            config: Rc::new(config.clone()),
            channel_type: "web".to_owned(),
            daemon_mode: false,
            provider_healthy: Some(true),
            embedding_status: status,
            deployment_wired: false,
            alerting_wired: false,
            backup_wired: false,
            strada_mcp_runtime: None,
            strada_mcp_load_failure: None,
            strada_deps: None,
            primary_provider_supports_streaming: None,
            supervisor_wired: None,
            multi_agent_wired: false,
            delegation_wired: false,
            vault_retrieval: None,
            startup_notices: Rc::default(),
            env,
            module_dir,
        };
        change(&mut params, &mut config, order.clone());
        params.config = Rc::new(config);
        let report = finalize_channel_startup_stage(params).await.unwrap();
        let order = order.borrow().clone();
        check(report, lines(logger), order);
    });
}

fn warned(lines: &[(Level, String, String)], start: &str) -> bool {
    lines
        .iter()
        .any(|(level, text, _)| *level == Level::Warn && text.starts_with(start))
}

#[test]
fn the_handoff_runs_before_the_connect_and_the_boot_report_is_logged() {
    started(
        |params, _, order| {
            params.before_channel_connect = Some(Box::new(move || {
                Box::pin(async move {
                    order.borrow_mut().push("handoff");
                    Ok(())
                }) as sb_contracts::LocalFuture<'static, Result<(), AppError>>
            }) as BeforeConnect);
            params
                .startup_notices
                .borrow_mut()
                .push("provider warning".to_owned());
        },
        |report, lines, order| {
            assert_eq!(order, ["handoff", "connect"]);
            assert_eq!(report.channel_type, "web");
            assert!(
                lines
                    .iter()
                    .any(|(level, text, fields)| *level == Level::Info
                        && text == "Boot report"
                        && fields.contains("\"summary\":\""))
            );
            assert!(lines.iter().any(|(level, text, _)| *level == Level::Warn
                && text == "Startup notice: provider warning"));
        },
    );
}

#[test]
fn a_refused_strada_mcp_and_the_modules_state_are_in_the_boot_report() {
    started(
        |params, _, _| {
            params.strada_mcp_load_failure = Some(StradaMcpLoadFailure {
                refused: true,
                detail: "inside the Unity project; set STRADA_MCP_ALLOW_PROJECT_LOCAL=true".into(),
            });
            params.strada_deps = Some(StradaDepsStatus {
                core_installed: true,
                core_path: Some("/games/test/Packages/Submodules/Strada.Core".into()),
                modules_checkout: Some(StradaFrameworkCheckout {
                    path: "/work/Strada.Modules".to_owned(),
                    source: StradaDepInstallSource::SiblingCheckout,
                    version: "1.0.0".into(),
                    commit: Some("abc1234".to_owned()),
                }),
                mcp_installed: true,
                mcp_path: Some("/games/test/Packages/Submodules/Strada.MCP".to_owned()),
                mcp_version: "1.0.0".into(),
                ..StradaDepsStatus::default()
            });
        },
        |report, _, _| {
            let capability = |id: &str| report.capabilities.iter().find(|c| c.id == id).unwrap();
            let mcp = capability("strada-mcp-runtime");
            assert_eq!(mcp.status, CapabilityStatus::Degraded);
            assert!(
                mcp.detail.to_lowercase().contains("refused"),
                "{}",
                mcp.detail
            );
            let modules = &capability("strada-modules").detail;
            assert!(
                modules.contains("available (sibling abc1234), not installed in the project"),
                "{modules}"
            );
        },
    );
}

#[test]
fn bootstrap_hands_the_boot_report_the_load_failure_and_the_scan() {
    let source: String = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/core/bootstrap/compose/runtime.rs"
    ))
    .unwrap()
    .split_whitespace()
    .collect();
    // The call alone: a mention elsewhere would pass while the report received neither.
    let (call, _) = source
        .split_once("=ChannelStartupParams{")
        .and_then(|(_, after)| after.split_once("finalize_channel_startup_stage(params)"))
        .expect("bootstrap never finalizes the boot report");
    assert!(call.contains("strada_mcp_load_failure:"), "{call}");
    assert!(call.contains("get_strada_mcp_load_failure()"), "{call}");
    assert!(call.contains("strada_deps"), "{call}");
}

#[test]
fn a_daemon_off_boot_says_multi_agent_was_skipped() {
    started(
        |_, config, _| config.agent.enabled = true,
        |report, lines, _| {
            let multi = report
                .capabilities
                .iter()
                .find(|c| c.id == "multi-agent")
                .unwrap();
            assert_eq!(multi.status, CapabilityStatus::Inactive);
            assert!(
                lines.iter().any(|(level, text, _)| *level == Level::Warn
                    && text.starts_with("Startup notice: Multi-agent ")
                    && text.contains("STRADA_DAEMON_ENABLED=false")),
                "{lines:?}"
            );
        },
    );
}

#[test]
fn each_retired_setting_still_set_is_named() {
    started(
        |params, config, _| {
            params.daemon_mode = true;
            config.retired_settings = Some(vec!["GOAL_MAX_PARALLEL".to_owned()]);
        },
        |report, lines, _| {
            let named = "GOAL_MAX_PARALLEL is set but no longer read";
            assert!(warned(&lines, &format!("Startup notice: {named}: ")));
            assert!(
                lines
                    .iter()
                    .any(|(_, text, _)| text.contains("SUPERVISOR_MAX_PARALLEL_NODES"))
            );
            assert!(report.startup_notices.iter().any(|n| n.starts_with(named)));
        },
    );
}

// ── the runtime state ──────────────────────────────────────────────────────

use sb_learning::learning::pipeline::learning_pipeline::{LearningPipeline, NewInstinct};
use sb_learning::learning::storage::learning_storage::{ArtifactFilter, LearningStorage};

fn learning_storage(root: &str) -> LearningStorage {
    let storage = LearningStorage::new(sb_sqlite::Db::spawn().unwrap(), format!("{root}/learn.db"));
    storage.initialize().unwrap();
    storage
}

fn learning_pipeline(storage: &LearningStorage) -> LearningPipeline {
    LearningPipeline::new(
        storage.clone(),
        DEFAULT_LEARNING_CONFIG.clone(),
        None,
        None,
        None,
    )
    .unwrap()
}

#[test]
fn the_runtime_state_stage_records_the_boot_and_scopes_the_pipeline_before_it_evolves() {
    run(async {
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        let mut config = stage::config(&root, &[]);
        config.cross_session.promotion_threshold = 0.75;
        std::fs::create_dir_all(&config.memory.db_path).unwrap();
        let storage = learning_storage(&root);
        let pipeline = Rc::new(learning_pipeline(&storage));
        // A permanent rule with a long clean record and nothing materialized for it: the
        // boot's evolution pass owes it an artifact.
        let mut ready = pipeline
            .create_instinct(NewInstinct {
                name: "ready".into(),
                r#type: "tool_usage".into(),
                status: "permanent".into(),
                confidence: 0.99,
                trigger_pattern: "trigger for ready".into(),
                action: "read error -> inspect files -> dotnet build".into(),
                context_conditions: Vec::new(),
                scope_type: None,
                user_id: None,
            })
            .unwrap();
        ready.stats.times_suggested = 30.0;
        ready.stats.times_applied = 30.0;
        ready.stats.success_rate = 1.0;
        storage.update_instinct(&ready).unwrap();
        storage.flush().unwrap();
        let matcher = Rc::new(sb_learning::learning::PatternMatcher::new(
            storage.clone(),
            Default::default(),
        ));
        let logger = stage::logger(&root);
        let result = initialize_runtime_state_stage(
            RuntimeStateParams {
                config: &config,
                logger,
                learning_result: &LearningResult {
                    pipeline: Some(pipeline.clone()),
                    storage: Some(storage.clone()),
                    pattern_matcher: Some(matcher),
                    ..LearningResult::default()
                },
                metrics_storage: None,
                metrics_recorder: None,
                db: sb_sqlite::Db::spawn().unwrap(),
            },
            &RuntimeStateStageDeps::default(),
        );
        assert!(result.metrics_storage.is_some());
        assert!(result.metrics_recorder.is_some());
        assert!(result.runtime_artifact_manager.is_some());
        assert!(result.instinct_retriever.is_some());
        assert!(result.trajectory_replay_retriever.is_some());
        let identity = result.identity_manager.unwrap();
        let state = identity.borrow().get_state();
        assert_eq!(state.boot_count, 1.0);
        assert_eq!(state.project_context.to_string_lossy(), root);

        // The boot's evolution pass ran, once, with the project already set.
        let made = storage
            .get_runtime_artifacts(&ArtifactFilter {
                states: Some(vec![RuntimeArtifactState::Shadow]),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(made.len(), 1);
        assert!(made[0].project_world_fingerprint.is_some());
        // Seen in one project, a new rule is universal at once under the configured 0.75, and
        // would not be under the pipeline's own 3.
        let created = pipeline
            .create_instinct(NewInstinct {
                name: "new rule".into(),
                r#type: "error_fix".into(),
                status: "proposed".into(),
                confidence: 0.5,
                trigger_pattern: "CS0246".into(),
                action: "Add using directive".into(),
                context_conditions: Vec::new(),
                scope_type: None,
                user_id: None,
            })
            .unwrap();
        let scopes = storage.get_instinct_scopes(&created.id).unwrap();
        assert!(
            scopes.iter().any(|scope| scope.project_path == "*"),
            "{scopes:?}"
        );
        if let Some(interval) = result.uptime_interval {
            interval.clear();
        }
    });
}

// ── the goal context ───────────────────────────────────────────────────────

use sb_app::core::bootstrap_stages::bootstrap_stages_types::SharedIdentity;
use sb_contracts::goals::types::GoalTree;
use sb_records::identity::crash_recovery::CrashRecoveryContext;
use sb_records::identity::identity_state::IdentityStateManager;

/// The identity of a boot that follows one that never shut down.
fn after_a_crash(root: &str) -> SharedIdentity {
    let path = format!("{root}/identity.db");
    let boot = || {
        let mut manager = IdentityStateManager::new(
            sb_sqlite::Db::spawn().unwrap(),
            path.as_str(),
            Some("invented".to_owned()),
        );
        manager.initialize().unwrap();
        manager.record_boot().unwrap();
        manager
    };
    boot().flush().unwrap();
    Rc::new(RefCell::new(boot()))
}

fn goal_params(
    root: &str,
    config: Config,
    logger: &'static Logger,
    providers: &providers::Providers,
    identity: Option<SharedIdentity>,
) -> GoalContextParams {
    std::fs::create_dir_all(&config.memory.db_path).unwrap();
    let _ = root;
    GoalContextParams {
        config: Rc::new(config),
        logger,
        providers: providers.manager.clone(),
        identity_manager: identity,
        db: sb_sqlite::Db::spawn().unwrap(),
        health: providers.health.clone(),
        env: Default::default(),
    }
}

#[test]
fn the_goal_context_is_built_from_the_shared_inputs() {
    run(async {
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        let providers = providers::providers(&root, &["kimi"]);
        let logger = stage::logger(&root);
        let identity = after_a_crash(&root);
        let tree = GoalTree {
            root_id: "tree-1".into(),
            session_id: "s".to_owned(),
            task_description: "invented".into(),
            nodes: Default::default(),
            created_at: 1.0,
            plan_summary: None,
        };
        let detected = tree.clone();
        let asked: Rc<Cell<bool>> = Rc::default();
        let seen = asked.clone();
        let deps = GoalContextStageDeps {
            detect_interrupted_trees: Some(Box::new(move |_| Ok(vec![detected.clone()]))),
            build_crash_recovery_context: Some(Box::new(move |was_crash, state, trees| {
                assert!(was_crash);
                assert_eq!(state.boot_count, 2.0);
                seen.set(true);
                Some(CrashRecoveryContext {
                    was_crash,
                    downtime_ms: 1234.0,
                    last_activity_ts: 0.0,
                    boot_count: 9.0,
                    interrupted_trees: trees.unwrap(),
                    interrupted_trees_measured: true,
                })
            })),
            ..GoalContextStageDeps::default()
        };
        let config = stage::config(&root, &[]);
        let db_path = config.memory.db_path.clone();
        let result = initialize_goal_context_stage(
            goal_params(&root, config, logger, &providers, Some(identity)),
            &deps,
        )
        .unwrap();
        assert!(asked.get());
        // The store was opened: its file is there, and it answers.
        let storage = result.goal_storage.unwrap();
        assert!(std::path::Path::new(&format!("{db_path}/goals.db")).exists());
        assert!(storage.get_interrupted_trees().unwrap().is_empty());
        assert!(result.goal_decomposer.is_some());
        assert_eq!(result.interrupted_goal_trees, std::slice::from_ref(&tree));
        let crash = result.crash_context.unwrap();
        assert_eq!(crash.boot_count, 9.0);
        assert_eq!(crash.downtime_ms, 1234.0);
        assert_eq!(crash.interrupted_trees, [tree]);
        let warned = logged(logger, Level::Warn, "Unclean shutdown detected");
        assert!(warned[0].contains("\"bootCount\":9"), "{warned:?}");
        providers.manager.shutdown();
    });
}

#[test]
fn a_failed_goal_tree_detection_reaches_the_crash_context_as_unmeasured() {
    run(async {
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        let providers = providers::providers(&root, &["kimi"]);
        let logger = stage::logger(&root);
        let identity = after_a_crash(&root);
        let asked: Rc<Cell<bool>> = Rc::default();
        let seen = asked.clone();
        let deps = GoalContextStageDeps {
            detect_interrupted_trees: Some(Box::new(|_| Err("database is locked".to_owned()))),
            build_crash_recovery_context: Some(Box::new(move |was_crash, state, trees| {
                assert!(was_crash);
                assert_eq!(state.boot_count, 2.0);
                assert!(trees.is_none(), "{trees:?}");
                seen.set(true);
                None
            })),
            ..GoalContextStageDeps::default()
        };
        initialize_goal_context_stage(
            goal_params(
                &root,
                stage::config(&root, &[]),
                logger,
                &providers,
                Some(identity),
            ),
            &deps,
        )
        .unwrap();
        assert!(asked.get());
        let warned = logged(
            logger,
            Level::Warn,
            "Interrupted goal-tree detection failed",
        );
        assert!(
            warned[0].contains("\"error\":\"database is locked\""),
            "{warned:?}"
        );
        providers.manager.shutdown();
    });
}

/// The bodies of the requests one decomposition sent, with streaming set as told.
fn decomposition_requests(streaming: bool) -> Vec<String> {
    run(async move {
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        let providers = providers::providers(&root, &["kimi"]);
        let mut config = stage::config(&root, &[]);
        config.streaming_enabled = streaming;
        let result = initialize_goal_context_stage(
            goal_params(&root, config, stage::logger(&root), &providers, None),
            &GoalContextStageDeps::default(),
        )
        .unwrap();
        // The invented reply is no plan; only how it was asked for matters.
        let _ = result
            .goal_decomposer
            .unwrap()
            .decompose_proactive(
                "s".to_owned(),
                "Build the thing in one well-defined step, please".into(),
                Default::default(),
            )
            .await;
        providers.manager.shutdown();
        providers.wire.bodies.borrow().clone()
    })
}

#[test]
fn the_decomposer_the_stage_builds_does_not_stream_when_streaming_is_off() {
    let streams = |body: &String| body.contains("\"stream\":true");
    let off = decomposition_requests(false);
    assert!(!off.is_empty());
    assert!(!off.iter().any(streams), "{off:?}");
    // The control: the same question streams while streaming is on.
    let on = decomposition_requests(true);
    assert!(on.iter().any(streams), "{on:?}");
}

// ── the session runtime ────────────────────────────────────────────────────

/// A memory that is an `AgentDBAdapter`, over the stores of a real one.
struct Stores(AgentDbStores);

impl SessionMemory for Stores {
    fn agent_db_stores(&self) -> Option<AgentDbStores> {
        Some((self.0.0.clone(), self.0.1.clone()))
    }
}

#[test]
fn the_session_runtime_is_built_around_an_agentdb_backed_memory() {
    run(async {
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        let mut memory_config = default_memory_config();
        memory_config.db_path = format!("{root}/agentdb");
        memory_config.dimensions = 8.0;
        memory_config.quantization_type = QuantizationType::None;
        memory_config.enable_auto_tiering = false;
        let memory = AgentDbMemory::new(memory_config, sb_sqlite::Db::spawn().unwrap());
        memory.initialize().await.unwrap();
        let profiles = memory.get_user_profile_store().unwrap();
        let executions = memory.get_task_execution_store().unwrap();
        std::fs::write(format!("{root}/soul.md"), "invented soul").unwrap();
        let providers = providers::providers(&root, &["kimi"]);
        let logger = stage::logger(&root);
        let env: Env = [("HOME", root.clone()), ("STRADA_HOME", root.clone())]
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect();
        let result = initialize_session_runtime_stage(
            SessionRuntimeParams {
                config: Rc::new(stage::config(&root, &[])),
                logger,
                memory_manager: Some(Rc::new(Stores((
                    Some(profiles.clone()),
                    Some(executions.clone()),
                )))),
                providers: providers.manager.clone(),
                env,
                module_dir: format!("{root}/dist/core"),
            },
            &SessionRuntimeStageDeps::default(),
        )
        .await
        .unwrap();
        // The loader was initialized: it holds the file's text.
        assert_eq!(result.soul_loader.get_content(None), "invented soul");
        assert!(Rc::ptr_eq(&result.user_profile_store.unwrap(), &profiles));
        assert!(Rc::ptr_eq(
            &result.task_execution_store.unwrap(),
            &executions
        ));
        assert!(result.session_summarizer.is_some());
        assert_eq!(
            logged(
                logger,
                Level::Info,
                "SessionSummarizer wired for session-end summarization"
            )
            .len(),
            1
        );
        providers.manager.shutdown();
        memory.shutdown().await.unwrap();
    });
}
