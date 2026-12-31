//! `src/core/bootstrap-stages.test.ts`: the runtime state, goal context, tool registry and
//! session stages. A stand-in the original passes as a mock is a factory here; a method the
//! original watches on a concrete collaborator is read off what it leaves.

#![allow(clippy::unwrap_used, clippy::disallowed_methods, clippy::float_cmp)]

#[path = "w10_boot3_support/providers.rs"]
mod providers;
#[path = "w10_boot3_support/stage.rs"]
mod stage;
#[path = "w10_itg1_bootstrap_stages_support/mod.rs"]
mod support;
#[path = "w10_boot3_support/mod.rs"]
mod w10_boot3_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_app::core::bootstrap_stages::bootstrap_stages_types::{
    GoalContextStageDeps, LearningResult, RuntimeStateStageDeps, SessionRuntimeStageDeps,
    SharedIdentity, ToolRegistryStageDeps,
};
use sb_app::core::bootstrap_stages::stage_goals::{
    GoalContextParams, ToolRegistryParams, initialize_goal_context_stage,
    initialize_tool_registry_stage,
};
use sb_app::core::bootstrap_stages::stage_runtime::runtime_state::{
    AgentDbStores, RuntimeStateParams, SessionMemory, SessionRuntimeParams,
    initialize_runtime_state_stage, initialize_session_runtime_stage,
};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, StreamCallback,
    ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, ProviderCallOptions,
};
use sb_contracts::goals::types::{GoalNodeId, GoalNodes, GoalTree};
use sb_contracts::learning::types::DEFAULT_LEARNING_CONFIG;
use sb_goals::goals::decompose::decomposer::{DecomposeOptions, GoalDecomposer};
use sb_goals::goals::goal_storage::GoalStorage;
use sb_js::JsString;
use sb_learning::agents::instinct_retriever::{InstinctRetriever, InstinctRetrieverOptions};
use sb_learning::agents::trajectory_replay_retriever::TrajectoryReplayRetriever;
use sb_learning::learning::matching::pattern_matcher::{PatternMatcher, PatternMatcherOptions};
use sb_learning::learning::pipeline::learning_pipeline::LearningPipeline;
use sb_learning::learning::runtime_artifact_manager::RuntimeArtifactManager;
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_log::Level;
use sb_memory::memory::unified::session_summarizer::SessionSummarizer;
use sb_memory::memory::unified::task_execution_store::TaskExecutionStore;
use sb_memory::memory::unified::user_profile_store::UserProfileStore;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::selection::model_selector::PickedProviders;
use sb_records::identity::crash_recovery::CrashRecoveryContext;
use sb_records::identity::identity_state::IdentityStateManager;
use sb_records::metrics::metrics_recorder::MetricsRecorder;
use sb_records::metrics::metrics_storage::MetricsStorage;
use sb_security::security::dm_policy::DMPolicy;
use sb_sqlite::Db;
use sb_toolset::core::tool_registry::{ToolHost, ToolRegistry};
use sb_turn::agents::providers::selection::chosen_provider::BootProviders;
use support::{global_logger, logged, messages};
use w10_boot3_support::{TempDir, parsed, resolved, run};

fn learning_storage(root: &str) -> LearningStorage {
    let storage = LearningStorage::new(Db::spawn().unwrap(), format!("{root}/learning.db"));
    storage.initialize().unwrap();
    storage
}

fn same<T>(made: &Rc<RefCell<Option<Rc<T>>>>, got: Option<&Rc<T>>) -> bool {
    Rc::ptr_eq(made.borrow().as_ref().unwrap(), got.unwrap())
}

type Made<T> = Rc<RefCell<Option<Rc<T>>>>;

#[test]
fn initializes_runtime_state_and_wires_learning_context() {
    run(async {
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        let logger = stage::logger(&root);
        let storage = learning_storage(&root);
        let pipeline = Rc::new(
            LearningPipeline::new(
                storage.clone(),
                DEFAULT_LEARNING_CONFIG.clone(),
                None,
                None,
                None,
            )
            .unwrap(),
        );
        let matcher = Rc::new(PatternMatcher::new(
            storage.clone(),
            PatternMatcherOptions::default(),
        ));
        let mut config = stage::config(&root, &[]);
        config.memory.db_path = root.clone();
        config.cross_session.max_age_days = 30.0;
        config.cross_session.recency_boost = 0.2;
        config.cross_session.scope_boost = 0.5;
        config.cross_session.promotion_threshold = 0.75;

        let metrics: Made<MetricsStorage> = Rc::default();
        let recorder: Made<MetricsRecorder> = Rc::default();
        let identity: Rc<RefCell<Option<SharedIdentity>>> = Rc::default();
        let artifacts: Made<RuntimeArtifactManager> = Rc::default();
        let instincts: Made<InstinctRetriever> = Rc::default();
        let replays: Made<TrajectoryReplayRetriever> = Rc::default();
        let deps = RuntimeStateStageDeps {
            create_metrics_storage: Some(Box::new({
                let kept = metrics.clone();
                move |path| {
                    let made = Rc::new(MetricsStorage::new(Db::spawn().unwrap(), path));
                    *kept.borrow_mut() = Some(made.clone());
                    made
                }
            })),
            create_metrics_recorder: Some(Box::new({
                let kept = recorder.clone();
                move |storage| {
                    let made = Rc::new(MetricsRecorder::new(storage));
                    *kept.borrow_mut() = Some(made.clone());
                    made
                }
            })),
            create_identity_manager: Some(Box::new({
                let kept = identity.clone();
                move |path, name| {
                    let made: SharedIdentity = Rc::new(RefCell::new(IdentityStateManager::new(
                        Db::spawn().unwrap(),
                        path,
                        Some(name.to_owned()),
                    )));
                    *kept.borrow_mut() = Some(made.clone());
                    made
                }
            })),
            create_runtime_artifact_manager: Some(Box::new({
                let kept = artifacts.clone();
                move |storage| {
                    let made = Rc::new(RuntimeArtifactManager::new(storage));
                    *kept.borrow_mut() = Some(made.clone());
                    made
                }
            })),
            create_instinct_retriever: Some(Box::new({
                let kept = instincts.clone();
                move |matcher, scope, storage, metrics_recorder, on_outcome| {
                    let made = Rc::new(InstinctRetriever::new(
                        (*matcher).clone(),
                        InstinctRetrieverOptions {
                            scope_context: Some(scope),
                            storage,
                            metrics_recorder,
                            on_outcome,
                        },
                    ));
                    *kept.borrow_mut() = Some(made.clone());
                    made
                }
            })),
            create_trajectory_replay_retriever: Some(Box::new({
                let kept = replays.clone();
                move |storage| {
                    let made = Rc::new(TrajectoryReplayRetriever::new(storage, None));
                    *kept.borrow_mut() = Some(made.clone());
                    made
                }
            })),
        };
        let learning = LearningResult {
            pipeline: Some(pipeline.clone()),
            storage: Some(storage.clone()),
            pattern_matcher: Some(matcher),
            ..LearningResult::default()
        };
        let run_stage = |learning: &LearningResult| {
            initialize_runtime_state_stage(
                RuntimeStateParams {
                    config: &config,
                    logger,
                    learning_result: learning,
                    metrics_storage: None,
                    metrics_recorder: None,
                    db: Db::spawn().unwrap(),
                },
                &deps,
            )
        };
        let result = run_stage(&learning);
        if let Some(timer) = &result.uptime_interval {
            timer.clear();
        }

        assert!(same(&metrics, result.metrics_storage.as_ref()));
        assert!(same(&recorder, result.metrics_recorder.as_ref()));
        let manager = result.identity_manager.clone().unwrap();
        assert!(Rc::ptr_eq(identity.borrow().as_ref().unwrap(), &manager));
        assert!(same(&instincts, result.instinct_retriever.as_ref()));
        assert!(same(&replays, result.trajectory_replay_retriever.as_ref()));
        assert!(result.runtime_artifact_manager.is_some());
        let state = manager.borrow().get_state();
        // `recordBoot` and `setProjectContext`.
        assert_eq!(state.boot_count, 1.0);
        assert_eq!(state.project_context, JsString::from(root.as_str()));
        // One boot evolution pass, after the project scope and the threshold were set.
        assert_eq!(
            pipeline.evolution_ticks_for_tests(),
            [(Some(root.clone()), 0.75)]
        );

        // The original's pipeline answers no artifact manager, so the factory's is taken; a
        // real pipeline always has one, so the factory is met without a pipeline.
        let learning = LearningResult {
            storage: Some(storage),
            ..LearningResult::default()
        };
        let result = run_stage(&learning);
        if let Some(timer) = &result.uptime_interval {
            timer.clear();
        }
        assert!(same(&artifacts, result.runtime_artifact_manager.as_ref()));
    });
}

type Provider = Rc<dyn IAIProvider>;

struct Only(Provider);

impl PickedProviders for Only {}

impl BootProviders for Only {
    fn get_provider(&self, _: &str) -> Result<Provider, AppError> {
        Ok(self.0.clone())
    }
}

fn tree(id: &str) -> GoalTree {
    GoalTree {
        root_id: GoalNodeId::from(id.to_owned()),
        session_id: "invented-session".to_owned(),
        task_description: "Build the thing".into(),
        nodes: GoalNodes::new(),
        created_at: 1.0,
        plan_summary: None,
    }
}

/// Counts the calls; a stream is refused.
#[derive(Default)]
struct Chat {
    chats: Cell<usize>,
    streams: Cell<usize>,
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Chat {
    fn name(&self) -> String {
        "mock-provider".to_owned()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            streaming: true,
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
        self.chats.set(self.chats.get() + 1);
        Ok(ProviderResponse {
            text: r#"{"nodes":[{"id":"s1","task":"Do it","dependsOn":[]}]}"#.into(),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: None,
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        Some(self)
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for Chat {
    async fn chat_stream(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: StreamCallback,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.streams.set(self.streams.get() + 1);
        Err(AppError::new(
            "chatStream() must not be called with streaming disabled",
        ))
    }
}

fn goal_params(
    root: &str,
    provider: Provider,
    streaming: bool,
    identity: Option<SharedIdentity>,
) -> GoalContextParams {
    let mut config = stage::config(root, &[]);
    config.memory.db_path = root.to_owned();
    config.goal_max_depth = 3.0;
    config.streaming_enabled = streaming;
    GoalContextParams {
        config: Rc::new(config),
        logger: stage::logger(root),
        providers: Rc::new(Only(provider)),
        identity_manager: identity,
        db: Db::spawn().unwrap(),
        health: ProviderHealthRegistry::new(Default::default(), Default::default()),
        env: Default::default(),
    }
}

/// An identity on its `boots`th boot, none of them shut down cleanly.
fn crashed(root: &str, boots: usize) -> SharedIdentity {
    let path = format!("{root}/identity.db");
    let mut manager = None;
    for _ in 0..boots {
        let mut next = IdentityStateManager::new(Db::spawn().unwrap(), path.as_str(), None)
            .with_strada_home(format!("{root}/strada-home"));
        next.initialize().unwrap();
        next.record_boot().unwrap();
        manager = Some(next);
    }
    Rc::new(RefCell::new(manager.unwrap()))
}

#[test]
fn builds_goal_context_crash_context_and_executor_config_from_shared_inputs() {
    run(async {
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        // A tree finished long ago, which the stage's prune removes.
        let path = format!("{root}/factory-goals.db");
        let old = tree("old-tree");
        {
            let db = Db::spawn().unwrap();
            let mut seeded = GoalStorage::new(db.clone(), path.as_str());
            seeded.initialize().unwrap();
            seeded.upsert_tree(&old, Some("completed")).unwrap();
            seeded.close().unwrap();
            let handle = db.open(&path).unwrap();
            db.with(&handle, |c| {
                Ok(c.execute_batch("UPDATE goal_trees SET updated_at = 1")?)
            })
            .unwrap();
        }
        let crash = CrashRecoveryContext {
            was_crash: true,
            downtime_ms: 1234.0,
            last_activity_ts: 0.0,
            boot_count: 9.0,
            interrupted_trees: vec![tree("tree-1")],
            interrupted_trees_measured: true,
        };
        let asked: Rc<RefCell<Option<*const GoalStorage>>> = Rc::default();
        let decomposer: Made<GoalDecomposer> = Rc::default();
        let deps = GoalContextStageDeps {
            create_goal_storage: Some(Box::new({
                let path = path.clone();
                move |_| Ok(GoalStorage::new(Db::spawn().unwrap(), path.as_str()))
            })),
            create_goal_decomposer: Some(Box::new({
                let kept = decomposer.clone();
                move |provider, max_depth| {
                    let made = GoalDecomposer::new(
                        Some(provider),
                        ProviderHealthRegistry::new(Default::default(), Default::default()),
                        Default::default(),
                        sb_goals::goals::decompose::decomposer::DecomposerSettings {
                            max_depth,
                            ..Default::default()
                        },
                    );
                    *kept.borrow_mut() = Some(made.clone());
                    Ok(made)
                }
            })),
            detect_interrupted_trees: Some(Box::new({
                let kept = asked.clone();
                move |storage| {
                    *kept.borrow_mut() = Some(std::ptr::from_ref(storage));
                    Ok(vec![tree("tree-1")])
                }
            })),
            build_crash_recovery_context: Some(Box::new({
                let crash = crash.clone();
                move |_, _, _| Some(crash.clone())
            })),
        };
        let params = goal_params(
            &root,
            Rc::new(Chat::default()),
            true,
            Some(crashed(&root, 2)),
        );
        let logger = params.logger;
        let result = initialize_goal_context_stage(params, &deps).unwrap();

        // The factory's store, initialized and pruned.
        let storage = result.goal_storage.unwrap();
        assert_eq!(asked.borrow().unwrap(), Rc::as_ptr(&storage));
        assert!(storage.get_tree("old-tree").unwrap().is_none());
        assert!(same(&decomposer, result.goal_decomposer.as_ref()));
        assert_eq!(result.interrupted_goal_trees, [tree("tree-1")]);
        assert_eq!(result.crash_context.unwrap(), crash);
        let warned = logged(logger, Level::Warn);
        assert!(
            warned
                .iter()
                .any(|(m, meta)| m == "Unclean shutdown detected"
                    && meta.contains(r#""bootCount":9"#)),
            "{warned:?}"
        );
    });
}

#[test]
fn hands_a_failed_goal_tree_detection_to_the_crash_context_as_unmeasured_not_as_zero_trees() {
    run(async {
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        type Built = (bool, f64, Option<Vec<GoalTree>>);
        let built: Rc<RefCell<Vec<Built>>> = Rc::default();
        let deps = GoalContextStageDeps {
            detect_interrupted_trees: Some(Box::new(|_| Err("database is locked".to_owned()))),
            build_crash_recovery_context: Some(Box::new({
                let kept = built.clone();
                move |was_crash, state, trees| {
                    kept.borrow_mut().push((was_crash, state.boot_count, trees));
                    None
                }
            })),
            ..GoalContextStageDeps::default()
        };
        let params = goal_params(
            &root,
            Rc::new(Chat::default()),
            true,
            Some(crashed(&root, 3)),
        );
        let logger = params.logger;
        initialize_goal_context_stage(params, &deps).unwrap();

        assert_eq!(*built.borrow(), [(true, 3.0, None)]);
        let warned = logged(logger, Level::Warn);
        assert!(
            warned
                .iter()
                .any(|(m, meta)| m == "Interrupted goal-tree detection failed"
                    && meta.contains(r#""error":"database is locked""#)),
            "{warned:?}"
        );
    });
}

#[test]
fn hands_streaming_enabled_false_to_the_goal_decomposer_it_builds() {
    run(async {
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        let chat: Rc<Chat> = Rc::default();
        let deps = GoalContextStageDeps {
            detect_interrupted_trees: Some(Box::new(|_| Ok(Vec::new()))),
            ..GoalContextStageDeps::default()
        };
        let params = goal_params(&root, chat.clone(), false, None);
        let result = initialize_goal_context_stage(params, &deps).unwrap();
        result
            .goal_decomposer
            .unwrap()
            .decompose_proactive(
                "s".to_owned(),
                "Build the thing in one well-defined step, please".into(),
                DecomposeOptions::default(),
            )
            .await
            .unwrap();

        assert_eq!(chat.chats.get(), 1);
        assert_eq!(chat.streams.get(), 0);
    });
}

#[test]
fn forwards_shared_dependencies_into_tool_registry_initialization() {
    global_logger();
    run(async {
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        let identity = Rc::new(Cell::new(0));
        let daemon = Rc::new(Cell::new(0));
        let (identity_asked, daemon_asked) = (identity.clone(), daemon.clone());
        let registry = registry_without_strada_mcp();
        initialize_tool_registry_stage(
            ToolRegistryParams {
                tool_registry: registry.clone(),
                config: Rc::new(stage::config(&root, &[])),
                memory_manager: None,
                rag_pipeline: None,
                metrics: Rc::new(sb_records::dashboard::metrics::MetricsCollector::new()),
                learning_storage: None,
                metrics_storage: None,
                vault_registry: None,
                get_identity_state: Some(Rc::new(move || {
                    identity_asked.set(identity_asked.get() + 1);
                    Ok(None)
                })),
                on_degraded: None,
            },
            ToolRegistryStageDeps {
                get_daemon_status: Some(Rc::new(move || {
                    daemon_asked.set(daemon_asked.get() + 1);
                    Ok(None)
                })),
            },
        )
        .await
        .unwrap();

        // Both sources reached the tool that reads them.
        let input = parsed(r#"{"section":"all"}"#);
        let answer = registry
            .execute(
                "agent_status",
                input.as_object().unwrap().clone(),
                w10_boot3_support::context(&root),
            )
            .await
            .unwrap();
        assert_ne!(answer.is_error, Some(true), "{:?}", answer.content);
        assert_eq!((identity.get(), daemon.get()), (1, 1));
    });
}

struct NoPlugins;

impl sb_nodehost::agents::plugins::plugin_loader::PluginHost for NoPlugins {
    fn import(
        &self,
        _: &str,
        _: u64,
    ) -> sb_rt::Task<
        Result<
            Rc<dyn sb_nodehost::agents::plugins::plugin_loader::PluginModule>,
            sb_nodehost::core::strada_mcp_tool_loader::McpThrown,
        >,
    > {
        unreachable!("no test loads a plugin")
    }
}

/// A registry whose machine has no Strada.MCP, no browser and no speech.
fn registry_without_strada_mcp() -> ToolRegistry {
    let db = Db::spawn().unwrap();
    let off = || AppError::new("not part of this test");
    let host = ToolHost {
        plugins: Rc::new(NoPlugins),
        strada_mcp: Rc::new(|_| Box::pin(std::future::ready(Ok(None)))),
        browser: Rc::new(move || Err(off())),
        speech: Rc::new(move || Err(off())),
        create_skill: Rc::new(move || {
            sb_extensions::skills::World::system(
                sb_extensions::env::ProcessEnv::from_entries(Vec::new()),
                db.clone(),
            )
        }),
        openai_api_key: Rc::new(|| None),
        dotnet_available: Rc::new(|| false),
    };
    ToolRegistry::new(&[], host)
}

struct Stores(Rc<UserProfileStore>, Rc<TaskExecutionStore>);

impl SessionMemory for Stores {
    fn agent_db_stores(&self) -> Option<AgentDbStores> {
        Some((Some(self.0.clone()), Some(self.1.clone())))
    }
}

#[test]
fn initializes_soul_session_runtime_around_an_agent_db_backed_memory_manager() {
    global_logger();
    run(async {
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        std::fs::write(format!("{root}/soul.md"), "An invented soul.").unwrap();
        let logger = stage::logger(&root);
        let db = Db::spawn().unwrap();
        let profiles =
            Rc::new(UserProfileStore::new(db.clone(), db.open(":memory:").unwrap()).unwrap());
        let executions =
            Rc::new(TaskExecutionStore::new(db.clone(), db.open(":memory:").unwrap()).unwrap());

        let soul: Made<sb_prompt::agents::soul::soul_loader::SoulLoader> = Rc::default();
        let summarizer: Made<SessionSummarizer> = Rc::default();
        let policy: Made<DMPolicy> = Rc::default();
        let deps = SessionRuntimeStageDeps {
            create_soul_loader: Some(Box::new({
                let (kept, root) = (soul.clone(), root.clone());
                move |_, options| {
                    let made =
                        sb_prompt::agents::soul::soul_loader::SoulLoader::new(&root, options);
                    *kept.borrow_mut() = Some(made.clone());
                    made
                }
            })),
            create_session_summarizer: Some(Box::new({
                let kept = summarizer.clone();
                move |provider, store| {
                    let made = Rc::new(SessionSummarizer::new(provider, store));
                    *kept.borrow_mut() = Some(made.clone());
                    made
                }
            })),
            create_dm_policy: Some(Box::new({
                let kept = policy.clone();
                move || {
                    let made = Rc::new(DMPolicy::new());
                    *kept.borrow_mut() = Some(made.clone());
                    made
                }
            })),
        };
        let provider: Provider = Rc::new(Chat::default());
        let result = initialize_session_runtime_stage(
            SessionRuntimeParams {
                config: Rc::new(stage::config(&root, &[])),
                logger,
                memory_manager: Some(Rc::new(Stores(profiles.clone(), executions.clone()))),
                providers: Rc::new(Only(provider)),
                env: [("STRADA_HOME".to_owned(), format!("{root}/strada-home"))]
                    .into_iter()
                    .collect(),
                module_dir: format!("{root}/dist/core"),
            },
            &deps,
        )
        .await
        .unwrap();

        // Initialized: the file was read.
        assert_eq!(result.soul_loader.get_content(None), "An invented soul.");
        assert!(same(&soul, Some(&result.soul_loader)));
        assert!(Rc::ptr_eq(
            result.user_profile_store.as_ref().unwrap(),
            &profiles
        ));
        assert!(Rc::ptr_eq(
            result.task_execution_store.as_ref().unwrap(),
            &executions
        ));
        assert!(same(&summarizer, result.session_summarizer.as_ref()));
        assert!(same(&policy, Some(&result.dm_policy)));
        assert!(
            messages(logger, Level::Info)
                .contains(&"SessionSummarizer wired for session-end summarization".to_owned())
        );
    });
}
