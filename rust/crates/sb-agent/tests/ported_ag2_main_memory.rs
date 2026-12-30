//! Cases of `orchestrator.test.ts`: identity, profiles, the memory layers of the prompt, replay,
//! runtime artifacts and resumed goal trees. Each test's doc comment is the case's title.

#![allow(clippy::unwrap_used)]

mod ag2_main_support;

use std::cell::RefCell;
use std::rc::Rc;

use ag2_main_support::memory::Memory;
use ag2_main_support::*;
use sb_agent::agents::orchestrator::{Orchestrator, OrchestratorOptions, WorkerToolMetadata};
use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, ExecutionRole, ExecutionTrace, ExecutionTraceSource, PhaseOutcome,
    PhaseOutcomeStatus, PhaseOutcomeTelemetry, PhaseVerdict, RoutingPreset, TaskClassification,
    TaskComplexity, TaskCriticality, TaskType, VerifierDecision,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_messages_interface::ChannelType;
use sb_contracts::goals::types::{
    GoalBlockNode, GoalBlockOutput, GoalTree, build_goal_tree_from_block,
};
use sb_contracts::intelligence::strada_analyzer::{ModuleInfo, StradaProjectAnalysis};
use sb_contracts::learning::types::{
    RuntimeArtifact, RuntimeArtifactKind, RuntimeArtifactState, RuntimeArtifactStats, Trajectory,
    TrajectoryOutcome, TrajectoryReplayContext, TrajectoryStep, TrajectoryStepResult,
};
use sb_js::JsString;
use sb_js::json::Value;
use sb_kernel::agent_core::routing::provider_router::{
    AvailableProvider, ProviderManagerRef, ProviderRouter, ProviderRouterOptions,
};
use sb_learning::agents::trajectory_replay_retriever::TrajectoryReplayRetriever;
use sb_learning::learning::project_scope::create_project_scope_fingerprint;
use sb_learning::learning::runtime_artifact_manager::RuntimeArtifactManager;
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_memory::memory::unified::session_summarizer::{SessionSummarizer, SessionSummaryStore};
use sb_memory::memory::unified::task_execution_store::{TaskExecutionSnapshot, TaskExecutionStore};
use sb_memory::memory::unified::user_profile_store::{ProfileUpdates, UserProfileStore};
use sb_prompt::agents::orchestrator_trajectory_replay::TrajectoryReplayParams;
use sb_security::security::dm_policy::DMPolicy;
use sb_sqlite::Db;
use sb_values::common::setup_contract::{
    PostSetupBootstrap, PostSetupBootstrapAutonomy, PostSetupBootstrapContext,
};

fn store_db() -> Db {
    Db::spawn().unwrap()
}

fn profiles(db: &Db) -> Rc<UserProfileStore> {
    let handle = db.open(":memory:").unwrap();
    Rc::new(UserProfileStore::new(db.clone(), handle).unwrap())
}

fn executions(db: &Db) -> Rc<TaskExecutionStore> {
    let handle = db.open(":memory:").unwrap();
    Rc::new(TaskExecutionStore::new(db.clone(), handle).unwrap())
}

fn preference(store: &UserProfileStore, chat_id: &str, key: &str) -> Value {
    let profile = store.get_profile(chat_id).unwrap().unwrap();
    profile
        .preferences
        .get(key)
        .cloned()
        .unwrap_or(Value::Undefined)
}

fn preference_text(store: &UserProfileStore, chat_id: &str, key: &str) -> String {
    let value = preference(store, chat_id, key);
    value
        .as_str()
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

fn with_profiles(fx: &Fixture, store: Rc<UserProfileStore>) -> Rc<Orchestrator> {
    let mut options = fx.options();
    options.user_profile_store = Some(store);
    Orchestrator::new(options).unwrap()
}

async fn hear(
    orch: &Rc<Orchestrator>,
    channel: ChannelType,
    chat_id: &str,
    user: &str,
    text: &str,
) {
    let mut incoming = message(chat_id, text);
    incoming.channel_type = channel;
    incoming.user_id = user.to_owned();
    orch.handle_message(incoming).await.unwrap();
}

/// The last system prompt the provider was sent.
fn last_prompt(provider: &Provider) -> String {
    let calls = provider.chats();
    calls.last().map(|c| c.system.clone()).unwrap_or_default()
}

fn sent(fx: &Fixture, chat_id: &str, needle: &str) -> bool {
    let markdowns = fx.channel.markdowns.borrow();
    markdowns
        .iter()
        .any(|m| m.0 == chat_id && m.1.contains(needle))
}

/// enforces the exact visible output contract even when a single worker adds extra text
#[test]
fn enforces_the_exact_visible_output_contract_for_a_single_worker() {
    run(|| async {
        let fx = Fixture::new();
        fx.provider.once(says("Atlas\nHere is your answer."));
        let orch = fx.orch();
        say(&orch, "chat-exact-single", "Reply with only: \"Atlas\"").await;
        assert!(
            fx.channel
                .markdowns
                .borrow()
                .contains(&("chat-exact-single".to_owned(), "Atlas".to_owned()))
        );
    });
}

/// pins the active tool-turn provider after execution starts to preserve provider-specific tool
/// context
#[test]
fn pins_the_active_tool_turn_provider_after_execution_starts() {
    run(|| async {
        let seats = Seats::new(false);
        let read = |id: &str| call(id, "file_read", r#"{"path":"Assets/Test.cs"}"#);
        seats
            .planner
            .once(uses("Plan the work", vec![read("tc-plan-read")]));
        seats
            .executor
            .once(uses("Execution in progress", vec![read("tc-exec-read")]))
            .once(says("Execution verified.\nDONE"));
        seats.synth.once(says("Pinned tool-turn response"));
        let orch = seats.orch();
        say(&orch, "chat-pinned", "Inspect and finish the issue").await;

        assert_eq!(seats.planner.chat_count(), 1);
        let turns: Vec<&str> = [
            &seats.planner,
            &seats.executor,
            &seats.reviewer,
            &seats.synth,
        ]
        .into_iter()
        .flat_map(|seat| {
            let chats = seat.chats();
            chats
                .iter()
                .filter(|c| turn_context_of(c).contains("Current worker role: executor"))
                .map(|_| seat.name.as_str())
                .collect::<Vec<_>>()
        })
        .collect();
        assert!(!turns.is_empty());
        assert!(turns.iter().all(|name| *name == turns[0]), "{turns:?}");
        assert_eq!(seats.synth.chat_count(), 1);
        assert!(seats.fx.channel.markdowns.borrow().contains(&(
            "chat-pinned".to_owned(),
            "Pinned tool-turn response".to_owned()
        )));
    });
}

/// captures an interactive user's name and injects it into later prompts
#[test]
fn captures_an_interactive_users_name_and_injects_it_into_later_prompts() {
    run(|| async {
        let fx = Fixture::new();
        let db = store_db();
        let store = profiles(&db);
        let orch = with_profiles(&fx, store.clone());
        fx.provider
            .once(says("Nice to meet you, Alice."))
            .once(says("Your name is Alice."));
        hear(
            &orch,
            ChannelType::Cli,
            "chat-profile",
            "user1",
            "My name is Alice",
        )
        .await;
        let profile = store.get_profile("user1").unwrap().unwrap();
        assert_eq!(profile.display_name.as_deref(), Some("Alice"));
        hear(
            &orch,
            ChannelType::Cli,
            "chat-profile",
            "user1",
            "What is my name?",
        )
        .await;
        assert!(fx.provider.chat_call(1).system.contains("Name: Alice"));
    });
}

/// persists assistant identity and response preferences from natural language instructions
#[test]
fn persists_assistant_identity_and_response_preferences() {
    run(|| async {
        let fx = Fixture::new();
        let db = store_db();
        let store = profiles(&db);
        let orch = with_profiles(&fx, store.clone());
        fx.provider.once(says("Preference update acknowledged."));
        hear(
            &orch,
            ChannelType::Cli,
            "chat-preferences",
            "user1",
            "Adın Atlas olsun. Bundan sonra şu formatta cevap ver: önce kısa başlık, sonra 3 madde. Ultrathink modunu aç.",
        )
        .await;

        assert_eq!(preference_text(&store, "user1", "assistantName"), "Atlas");
        assert_eq!(
            preference(&store, "user1", "ultrathinkMode"),
            Value::Bool(true)
        );
        assert!(
            preference_text(&store, "user1", "responseFormatInstruction")
                .contains("önce kısa başlık")
        );
        let first = fx.provider.chat_call(0).system.clone();
        for needle in [
            "Assistant Identity: When referring to yourself, use the name \"Atlas\".",
            "Response Format Instruction: önce kısa başlık, sonra 3 madde",
            "Reasoning Mode: Use extra-careful, multi-step internal reasoning before answering.",
        ] {
            assert!(first.contains(needle), "{needle}");
        }
    });
}

/// lets the user change assistant persona and personality mid-conversation via natural language
#[test]
fn lets_the_user_change_assistant_persona_and_personality() {
    run(|| async {
        let fx = Fixture::new();
        let db = store_db();
        let store = profiles(&db);
        let orch = with_profiles(&fx, store.clone());
        fx.provider.once(says("Switch applied."));
        hear(
            &orch,
            ChannelType::Cli,
            "chat-persona-switch",
            "user1",
            "Kendine Nova de. Formal persona kullan. Personality'in sakin ve net olsun. Persona'n teknik mentor olsun. Bundan sonra kısa cevap ver.",
        )
        .await;

        let profile = store.get_profile("user1").unwrap().unwrap();
        assert_eq!(profile.active_persona, "formal");
        for (key, value) in [
            ("assistantName", "Nova"),
            ("assistantPersona", "teknik mentor"),
            ("assistantPersonality", "sakin"),
            ("verbosity", "brief"),
        ] {
            assert_eq!(preference_text(&store, "user1", key), value, "{key}");
        }
        let first = fx.provider.chat_call(0).system.clone();
        for needle in [
            "Assistant Identity: When referring to yourself, use the name \"Nova\".",
            "Active Persona Profile: formal",
            "Assistant Persona Preference: teknik mentor",
            "Assistant Personality Preference: sakin",
        ] {
            assert!(first.contains(needle), "{needle}");
        }
    });
}

fn web_run(chat_id: &str) -> Background {
    Background {
        channel_type: Some("web".to_owned()),
        user_id: Some("stable-web-user".to_owned()),
        ..chat(chat_id)
    }
}

/// reuses a stable user identity for background tasks even when the chat session changes
#[test]
fn reuses_a_stable_user_identity_for_background_tasks() {
    run(|| async {
        let fx = Fixture::new();
        let db = store_db();
        let store = profiles(&db);
        let updates = ProfileUpdates {
            display_name: Some("Alice".to_owned()),
            ..ProfileUpdates::default()
        };
        store.upsert_profile("stable-web-user", &updates).unwrap();
        let orch = with_profiles(&fx, store);
        background(&orch, "What is my name?", web_run("new-web-chat")).await;
        assert!(fx.provider.chat_count() > 0);
        assert!(last_prompt(&fx.provider).contains("Name: Alice"));
    });
}

/// does not inject first-time onboarding into background tasks
#[test]
fn does_not_inject_first_time_onboarding_into_background_tasks() {
    run(|| async {
        let fx = Fixture::new();
        let db = store_db();
        let store = profiles(&db);
        let orch = with_profiles(&fx, store.clone());
        background(
            &orch,
            "Fix the failing Unity test",
            web_run("ephemeral-web-chat"),
        )
        .await;
        assert!(
            !fx.provider
                .chat_call(0)
                .system
                .contains("## First-Time User")
        );
        assert!(store.get_profile("stable-web-user").unwrap().is_none());
    });
}

/// keeps first-run onboarding non-blocking for technical requests
#[test]
fn keeps_first_run_onboarding_non_blocking_for_technical_requests() {
    run(|| async {
        let fx = Fixture::new();
        fx.provider.once(says("Investigating the Unity issue now."));
        let orch = fx.orch();
        hear(
            &orch,
            ChannelType::Web,
            "chat-first-run-tech",
            "new-user",
            "Analyze why the Unity editor crashed during level generation",
        )
        .await;
        let first = fx.provider.chat_call(0).system.clone();
        assert!(!first.contains("## First-Time User"));
        assert!(!first.contains("Ask about their preferred communication style"));
        assert!(!first.contains("Ask how detailed they want explanations"));
    });
}

/// sends a visible post-setup welcome and still learns profile preferences from the next
/// technical reply
#[test]
fn sends_a_visible_post_setup_welcome_and_still_learns_preferences() {
    run(|| async {
        let fx = Fixture::new();
        let db = store_db();
        let store = profiles(&db);
        let policy = Rc::new(DMPolicy::new());
        let mut options = fx.options();
        options.user_profile_store = Some(store.clone());
        options.dm_policy = Some(policy.clone());
        let orch = Orchestrator::new(options).unwrap();

        orch.clone()
            .deliver_post_setup_bootstrap(
                PostSetupBootstrapContext {
                    chat_id: "chat-post-setup".to_owned(),
                    profile_id: "stable-web-user".to_owned(),
                    profile_token: None,
                },
                PostSetupBootstrap {
                    language: "tr".to_owned(),
                    autonomy: Some(PostSetupBootstrapAutonomy {
                        enabled: true,
                        hours: Some(24.0),
                    }),
                },
            )
            .await
            .unwrap();

        let session = orch
            .session_manager_for_tests()
            .get_or_create_session("chat-post-setup")
            .unwrap();
        assert!(sent(&fx, "chat-post-setup", "Strada'ya Hoş Geldin"));
        let said_by = |role: &str| {
            let session = session.borrow();
            let visible = session.visible_messages.as_deref().unwrap_or_default();
            visible
                .iter()
                .filter(|m| {
                    m.get("role")
                        .and_then(Value::as_str)
                        .map(JsString::to_string_lossy)
                        == Some(role.to_owned())
                })
                .count()
        };
        assert_eq!(said_by("assistant"), 1);
        assert_eq!(said_by("user"), 0);

        fx.provider.once(says("Crash pathini inceliyorum."));
        let mut incoming = message(
            "chat-post-setup",
            "Bana Okan de ve kısa cevap ver. Unity import crash'ini analiz et.",
        );
        incoming.channel_type = ChannelType::Web;
        incoming.conversation_id = Some("stable-web-user".to_owned());
        incoming.user_id = "stable-web-user".to_owned();
        orch.handle_message(incoming).await.unwrap();

        let profile = store.get_profile("stable-web-user").unwrap().unwrap();
        assert_eq!(profile.display_name.as_deref(), Some("Okan"));
        assert_eq!(
            preference_text(&store, "stable-web-user", "verbosity"),
            "brief"
        );
        assert!(policy.is_autonomous_active("chat-post-setup", Some("stable-web-user")));
        assert!(fx.provider.chat_count() > 0);
    });
}

/// injects task execution memory separately from user profile memory
#[test]
fn injects_task_execution_memory_separately_from_user_profile_memory() {
    run(|| async {
        let fx = Fixture::new();
        let db = store_db();
        let store = profiles(&db);
        let tasks = executions(&db);
        let updates = ProfileUpdates {
            display_name: Some("Alice".to_owned()),
            context_summary: Some(
                "Legacy profile summary should not be the primary task memory.".to_owned(),
            ),
            ..ProfileUpdates::default()
        };
        store.upsert_profile("user-1", &updates).unwrap();
        tasks
            .update_session_summary(
                "user-1",
                "Investigated the Unity crash and isolated the failing import path.",
                &[js("Replay the editor failure with live runtime checks")],
                &[js("unity"), js("levels")],
            )
            .unwrap();
        tasks
            .update_execution_snapshot(
                "user-1",
                &TaskExecutionSnapshot {
                    branch_summary: Some(
                        "Branch branch-2 | stable checkpoint: inspected Level_031 serialization"
                            .to_owned(),
                    ),
                    verifier_summary: Some(
                        "Verifier still requires runtime confirmation before closing the task."
                            .to_owned(),
                    ),
                    learned_insights: Some(vec![js(
                        "Avoid assuming serialized YAML proves Unity runtime correctness.",
                    )]),
                },
            )
            .unwrap();
        let mut options = fx.options();
        options.user_profile_store = Some(store);
        options.task_execution_store = Some(tasks);
        let orch = Orchestrator::new(options).unwrap();
        hear(
            &orch,
            ChannelType::Cli,
            "chat-task-memory",
            "user-1",
            "Continue fixing the Unity level issue",
        )
        .await;
        let prompt = last_prompt(&fx.provider);
        assert!(prompt.contains("## Task Execution Memory"));
        assert!(
            prompt.contains("Investigated the Unity crash and isolated the failing import path.")
        );
        assert!(prompt.contains("Verifier still requires runtime confirmation"));
        assert!(
            prompt.contains("Avoid assuming serialized YAML proves Unity runtime correctness.")
        );
        assert!(!prompt.contains("Legacy profile summary should not be the primary task memory."));
    });
}

fn module(name: &str) -> StradaProjectAnalysis {
    StradaProjectAnalysis {
        modules: vec![ModuleInfo {
            name: name.to_owned(),
            class_name: format!("{name}ModuleConfig"),
            file_path: format!("Assets/Modules/{name}/{name}ModuleConfig.cs"),
            namespace: format!("Game.{name}"),
            systems: Vec::new(),
            services: Vec::new(),
            dependencies: Vec::new(),
            line_number: 1.0,
        }],
        ..no_modules(12.0)
    }
}

fn no_modules(files: f64) -> StradaProjectAnalysis {
    StradaProjectAnalysis {
        modules: Vec::new(),
        systems: Vec::new(),
        components: Vec::new(),
        services: Vec::new(),
        mediators: Vec::new(),
        controllers: Vec::new(),
        events: Vec::new(),
        dependencies: Vec::new(),
        asmdefs: Vec::new(),
        prefabs: Vec::new(),
        scenes: Vec::new(),
        cs_file_count: files,
        analyzed_file_count: files,
        skipped_files: Vec::new(),
        // 2026-03-19T00:00:00.000Z
        analyzed_at: 1_773_878_400_000.0,
    }
}

fn memory_with(fx: &Fixture, analysis: Option<StradaProjectAnalysis>) -> OrchestratorOptions {
    let mut options = fx.options();
    options.memory_db_path = Some(format!("{}/memory", fx.path()));
    options.memory_manager = Some(Rc::new(Memory {
        analysis,
        ..Memory::default()
    }));
    options
}

/// injects project/world memory separately from task execution memory
#[test]
fn injects_project_world_memory_separately_from_task_execution_memory() {
    run(|| async {
        let fx = Fixture::new();
        let orch = Orchestrator::new(memory_with(&fx, Some(module("Combat")))).unwrap();
        hear(
            &orch,
            ChannelType::Cli,
            "chat-project-memory",
            "user-1",
            "Continue fixing the Unity level issue",
        )
        .await;
        let prompt = last_prompt(&fx.provider);
        assert!(prompt.contains("## Project/World Memory"));
        assert!(prompt.contains(&format!("Active project root: {}", fx.path())));
        assert!(prompt.contains("Combat"));
        // The original stubs the section builder, whose real form writes this header inside the
        // project/world section. What the case says of the orchestrator is that it adds no
        // cached analysis of its own: the header stands once, the section's.
        assert_eq!(prompt.matches("## Cached Project Analysis").count(), 1);
        let section = prompt.find("## Project/World Memory").unwrap();
        assert!(prompt.find("## Cached Project Analysis").unwrap() > section);
    });
}

/// The writes a summarizer makes, by scope key.
#[derive(Default)]
struct Summaries(RefCell<Vec<String>>);

impl SessionSummaryStore for Summaries {
    fn update_session_summary(
        &self,
        scope_key: &str,
        _: &JsString,
        _: &[Value],
        _: &[Value],
    ) -> Result<(), AppError> {
        self.0.borrow_mut().push(scope_key.to_owned());
        Ok(())
    }
}

/// The original spies on `summarizeAndUpdateProfile`; here a real summarizer writes what it
/// was asked about to a store that keeps the keys.
fn summarizing(fx: &Fixture) -> (Rc<Orchestrator>, Rc<Summaries>) {
    let db = store_db();
    let written = Rc::new(Summaries::default());
    let model = Provider::new(
        "summary",
        r#"{"summary":"Discussed the fix","keyDecisions":[],"openItems":[],"topics":["fix"]}"#,
    );
    let mut options = fx.options();
    options.user_profile_store = Some(profiles(&db));
    options.session_summarizer = Some(Rc::new(SessionSummarizer::new(model, written.clone())));
    (Orchestrator::new(options).unwrap(), written)
}

/// stores periodic session summaries under the stable profile identity
#[test]
fn stores_periodic_session_summaries_under_the_stable_profile_identity() {
    run(|| async {
        let fx = Fixture::new();
        let (orch, written) = summarizing(&fx);
        for i in 0..5 {
            hear(
                &orch,
                ChannelType::Web,
                "web-chat-ephemeral",
                "stable-web-user",
                &format!("Message {}", i + 1),
            )
            .await;
        }
        sb_rt::sleep(1000.0).await;
        assert!(written.0.borrow().contains(&"stable-web-user".to_owned()));
    });
}

/// falls back to chat-scoped summaries when a session mixes multiple participants
#[test]
fn falls_back_to_chat_scoped_summaries_with_multiple_participants() {
    run(|| async {
        let fx = Fixture::new();
        let (orch, written) = summarizing(&fx);
        for (user, text) in [
            ("user-a", "First participant"),
            ("user-b", "Second participant"),
        ] {
            hear(&orch, ChannelType::Discord, "shared-channel", user, text).await;
        }
        orch.cleanup_sessions(Some(-1.0)).unwrap();
        sb_rt::sleep(1000.0).await;
        assert!(written.0.borrow().contains(&"shared-channel".to_owned()));
    });
}

fn step(timestamp: f64) -> TrajectoryStep {
    TrajectoryStep {
        step_number: 1.0,
        tool_name: "file_read".to_owned(),
        input: sb_js::json::Object::new(),
        result: TrajectoryStepResult::Success {
            output: js("ok"),
            data: None,
        },
        timestamp,
        duration_ms: 0.0,
        applied_instinct_id: None,
        context: None,
        read_from: sb_js::json::Object::new(),
    }
}

struct Replayed {
    id: &'static str,
    chat_id: &'static str,
    task_run_id: &'static str,
    task: &'static str,
    branch: &'static str,
    verifier: &'static str,
    insight: &'static str,
    created_at: f64,
}

fn trajectory(r: &Replayed, world: &str) -> Trajectory {
    Trajectory {
        id: r.id.to_owned(),
        session_id: "session-replay".to_owned(),
        chat_id: Some(r.chat_id.to_owned()),
        task_run_id: Some(r.task_run_id.to_owned()),
        user_id: None,
        project_id: None,
        task_description: js(r.task),
        steps: vec![step(r.created_at)],
        outcome: TrajectoryOutcome {
            success: true,
            final_output: None,
            total_steps: 3.0,
            had_errors: false,
            error_count: 0.0,
            duration_ms: 1000.0,
            completion_rate: 0.8,
            replay_context: Some(TrajectoryReplayContext {
                project_world_fingerprint: Some(world.to_owned()),
                project_world_summary: Some(js("root=/tmp/test-project | modules=Castle")),
                branch_summary: Some(js(r.branch)),
                verifier_summary: Some(js(r.verifier)),
                learned_insights: Some(vec![js(r.insight)]),
                phase_telemetry: None,
                read_from: sb_js::json::Object::new(),
            }),
            read_from: sb_js::json::Object::new(),
        },
        applied_instinct_ids: Vec::new(),
        created_at: r.created_at,
        processed: false,
        processing_metadata: None,
    }
}

fn learning(db: &Db, fx: &Fixture) -> LearningStorage {
    let storage = LearningStorage::new(db.clone(), format!("{}/learning.db", fx.path()));
    storage.initialize().unwrap();
    storage
}

/// The fingerprint a run of this project has.
fn world_of(fx: &Fixture) -> String {
    create_project_scope_fingerprint(Some(&fx.path()))
        .unwrap()
        .to_string_lossy()
}

/// injects execution replay memory from prior trajectories
///
/// The original hands in a retriever that answers two fixed lines; here the real retriever
/// reads one success and one failure of this owner and project, and writes them.
#[test]
fn injects_execution_replay_memory_from_prior_trajectories() {
    run(|| async {
        let fx = Fixture::new();
        let db = store_db();
        let storage = learning(&db, &fx);
        // The run's world: its project scope and what is known of its analysis.
        let world = format!("{} analysis unavailable", world_of(&fx));
        for (id, success, branch) in [
            ("traj_1", true, "inspected Level_031 import path"),
            ("traj_2", false, "YAML-only inspection"),
        ] {
            let mut recorded = trajectory(
                &Replayed {
                    id,
                    chat_id: "chat-replay-memory",
                    task_run_id: id,
                    task: "Fix the Unity editor crash during level generation",
                    branch,
                    verifier: "live repro still crashes",
                    insight: "Run the editor.",
                    created_at: sb_rt::date_now(),
                },
                &world,
            );
            recorded.user_id = Some("user-1".to_owned());
            recorded.project_id = Some(fx.path());
            recorded.outcome.success = success;
            storage.create_trajectory(recorded).unwrap();
        }
        storage.flush().unwrap();
        let mut options = fx.options();
        options.trajectory_replay_retriever =
            Some(Rc::new(TrajectoryReplayRetriever::new(storage, None)));
        let orch = Orchestrator::new(options).unwrap();
        hear(
            &orch,
            ChannelType::Cli,
            "chat-replay-memory",
            "user-1",
            "Fix the Unity editor crash during level generation",
        )
        .await;
        let prompt = fx
            .provider
            .chats()
            .iter()
            .map(|c| c.system.clone())
            .find(|p| p.contains("## Execution Replay"))
            .unwrap_or_default();
        assert!(prompt.contains("## Execution Replay"));
        assert!(
            prompt.contains("Replay success (same project/world context)"),
            "{prompt}"
        );
        assert!(
            prompt.contains("Replay warning (same project/world context)"),
            "{prompt}"
        );
    });
}

#[allow(clippy::too_many_arguments)]
fn artifact(
    fx: &Fixture,
    id: &str,
    kind: RuntimeArtifactKind,
    state: RuntimeArtifactState,
    texts: [&str; 3],
    scoped: bool,
    tools: &[&str],
    capability: &str,
    counts: [f64; 4],
) -> RuntimeArtifact {
    let [name, description, guidance] = texts;
    let [samples, uses, clean, retries] = counts;
    let now = sb_rt::date_now();
    RuntimeArtifact {
        id: id.to_owned(),
        kind,
        state,
        name: js(name),
        description: js(description),
        guidance: js(guidance),
        task_types: vec!["debugging".to_owned()],
        task_patterns: ["compile", "build", "pooling", "fix"]
            .iter()
            .map(|p| js(p))
            .collect(),
        project_world_fingerprint: scoped.then(|| world_of(fx)),
        required_tool_names: tools.iter().map(|t| (*t).to_owned()).collect(),
        required_capabilities: vec![capability.to_owned()],
        source_instinct_ids: vec![id.replace("artifact", "instinct")],
        source_trajectory_ids: Vec::new(),
        stats: RuntimeArtifactStats {
            shadow_sample_count: samples,
            active_use_count: uses,
            clean_count: clean,
            retry_count: retries,
            ..RuntimeArtifactStats::default()
        },
        shadow_activated_at: None,
        promoted_at: scoped.then_some(now),
        rejected_at: None,
        retired_at: None,
        last_state_reason: None,
        owner_scope: None,
        owner_user_id: None,
        source_evidence_at_close: None,
        created_at: now,
        updated_at: now,
    }
}

async fn build_message(orch: &Rc<Orchestrator>, chat_id: &str) {
    hear(
        orch,
        ChannelType::Cli,
        chat_id,
        "user-1",
        "Fix the pooling compile error and rerun the build",
    )
    .await;
}

/// injects active runtime self-improvement artifacts but keeps shadow artifacts internal
#[test]
fn injects_active_runtime_artifacts_but_keeps_shadow_artifacts_internal() {
    run(|| async {
        let fx = Fixture::new();
        let db = store_db();
        let storage = learning(&db, &fx);
        storage
            .upsert_runtime_artifact(&artifact(
                &fx,
                "artifact_active",
                RuntimeArtifactKind::Workflow,
                RuntimeArtifactState::Active,
                [
                    "Compile Fix Loop",
                    "Reusable compile-fix workflow.",
                    "Read the compiler output, inspect the failing files, and rerun dotnet build after each patch.",
                ],
                true,
                &["file_read"],
                "tool-calling",
                [5.0, 5.0, 5.0, 0.0],
            ))
            .unwrap();
        storage
            .upsert_runtime_artifact(&artifact(
                &fx,
                "artifact_shadow",
                RuntimeArtifactKind::Skill,
                RuntimeArtifactState::Shadow,
                [
                    "Unverified tactic",
                    "Still under evaluation.",
                    "Try a speculative fix first.",
                ],
                false,
                &[],
                "reasoning",
                [2.0, 2.0, 1.0, 1.0],
            ))
            .unwrap();
        let mut options = memory_with(&fx, None);
        options.runtime_artifact_manager = Some(Rc::new(RuntimeArtifactManager::new(storage)));
        let orch = Orchestrator::new(options).unwrap();
        build_message(&orch, "chat-runtime-artifacts").await;
        let prompt = fx
            .provider
            .chats()
            .iter()
            .map(|c| c.system.clone())
            .find(|p| p.contains("## Runtime Self-Improvement"))
            .unwrap_or_default();
        assert!(prompt.contains("## Runtime Self-Improvement"));
        assert!(prompt.contains("Read the compiler output, inspect the failing files"));
        assert!(!prompt.contains("Try a speculative fix first."));
    });
}

/// does not inject runtime artifacts that depend on tools hidden from the worker surface
#[test]
fn does_not_inject_runtime_artifacts_that_depend_on_hidden_tools() {
    run(|| async {
        let fx = Fixture::new();
        let db = store_db();
        let storage = learning(&db, &fx);
        storage
            .upsert_runtime_artifact(&artifact(
                &fx,
                "artifact_bridge",
                RuntimeArtifactKind::Workflow,
                RuntimeArtifactState::Active,
                [
                    "Bridge-only workflow",
                    "Requires a bridge-only tool.",
                    "Use the bridge tool first.",
                ],
                true,
                &["bridge_tool"],
                "tool-calling",
                [5.0, 5.0, 5.0, 0.0],
            ))
            .unwrap();
        let tools: Vec<Rc<dyn ITool>> = vec![fx.read.clone(), MockTool::new("bridge_tool")];
        let mut options = memory_with(&fx, None);
        options.tools = tools;
        options.tool_metadata_record = vec![(
            "bridge_tool".to_owned(),
            WorkerToolMetadata {
                read_only: Some(true),
                control_plane_only: None,
                requires_bridge: Some(true),
                available: Some(false),
                availability_reason: None,
            },
        )];
        options.runtime_artifact_manager = Some(Rc::new(RuntimeArtifactManager::new(storage)));
        let orch = Orchestrator::new(options).unwrap();
        build_message(&orch, "chat-hidden-artifacts").await;
        // No prompt of the run holds it, the last one's nor any before it.
        assert!(fx.provider.chat_count() > 0);
        for call in fx.provider.chats() {
            assert!(!call.system.contains("## Runtime Self-Improvement"));
            assert!(!call.system.contains("Use the bridge tool first."));
        }
    });
}

struct NoCandidates;

impl ProviderManagerRef for NoCandidates {
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(Vec::new())
    }
}

fn planning_task() -> TaskClassification {
    TaskClassification {
        r#type: TaskType::Planning,
        complexity: TaskComplexity::Complex,
        criticality: TaskCriticality::High,
    }
}

/// `(provider, model, reason, timestamp, chat, task run)`.
type Recorded = (
    &'static str,
    &'static str,
    &'static str,
    f64,
    &'static str,
    &'static str,
);

fn trace(r: Recorded) -> ExecutionTrace {
    ExecutionTrace {
        provider: r.0.to_owned(),
        model: Some(r.1.to_owned()),
        model_unconfirmed: None,
        role: ExecutionRole::Planner,
        phase: ExecutionPhase::Planning,
        source: ExecutionTraceSource::SupervisorStrategy,
        reason: r.2.to_owned(),
        task: planning_task(),
        timestamp: r.3,
        identity_key: Some("user-replay".to_owned()),
        chat_id: Some(r.4.to_owned()),
        task_run_id: Some(r.5.to_owned()),
    }
}

fn outcome(
    r: Recorded,
    status: PhaseOutcomeStatus,
    telemetry: PhaseOutcomeTelemetry,
) -> PhaseOutcome {
    PhaseOutcome {
        provider: r.0.to_owned(),
        model: Some(r.1.to_owned()),
        model_unconfirmed: None,
        role: ExecutionRole::Planner,
        phase: ExecutionPhase::Planning,
        source: ExecutionTraceSource::SupervisorStrategy,
        status,
        reason: js(r.2),
        task: planning_task(),
        timestamp: r.3,
        identity_key: Some("user-replay".to_owned()),
        chat_id: Some(r.4.to_owned()),
        task_run_id: Some(r.5.to_owned()),
        telemetry: Some(telemetry),
        awaits_owner: None,
    }
}

fn verified(decision: VerifierDecision, retries: f64, depth: f64) -> PhaseOutcomeTelemetry {
    PhaseOutcomeTelemetry {
        verifier_decision: Some(decision),
        retry_count: Some(retries),
        rollback_depth: Some(depth),
        ..PhaseOutcomeTelemetry::default()
    }
}

fn replay_router() -> Rc<ProviderRouter> {
    let router = ProviderRouter::new(
        Rc::new(NoCandidates),
        RoutingPreset::Balanced,
        ProviderRouterOptions::default(),
    );
    let other = "same chat but different task should not leak";
    let foreign = "different chat should not leak";
    let own = ("chat-replay", "taskrun-current");
    let second = ("chat-replay", "taskrun-other");
    let third = ("chat-other", "taskrun-foreign-chat");
    let entry = |p, m, reason, at, c: (&'static str, &'static str)| (p, m, reason, at, c.0, c.1);
    for t in [
        entry("kimi", "model-a", "planned the task cleanly", 250.0, own),
        entry("gemini", "model-b", other, 255.0, second),
        entry("gemini", "model-b", foreign, 260.0, third),
    ] {
        router.record_execution_trace(trace(t));
    }
    let clean = PhaseOutcomeTelemetry {
        phase_verdict: Some(PhaseVerdict::Clean),
        phase_verdict_score: Some(1.0),
        ..verified(VerifierDecision::Approve, 0.0, 0.0)
    };
    router.record_phase_outcome(outcome(
        entry("kimi", "model-a", "planning completed cleanly", 300.0, own),
        PhaseOutcomeStatus::Approved,
        clean,
    ));
    router.record_phase_outcome(outcome(
        entry("gemini", "model-b", other, 310.0, second),
        PhaseOutcomeStatus::Replanned,
        verified(VerifierDecision::Replan, 2.0, 1.0),
    ));
    router.record_phase_outcome(outcome(
        entry("gemini", "model-b", foreign, 320.0, third),
        PhaseOutcomeStatus::Approved,
        verified(VerifierDecision::Approve, 0.0, 0.0),
    ));
    Rc::new(router)
}

fn replay_params(since: Option<f64>) -> TrajectoryReplayParams {
    TrajectoryReplayParams {
        chat_id: "chat-replay".to_owned(),
        user_id: Some("user-replay".to_owned()),
        conversation_id: None,
        channel_type: None,
        since_timestamp: since,
        task_run_id: Some("taskrun-current".to_owned()),
    }
}

/// builds trajectory replay context from exact task replay context and project/world memory
#[test]
fn builds_trajectory_replay_context_from_exact_task_replay_context() {
    run(|| async {
        let fx = Fixture::new();
        let db = store_db();
        let tasks = executions(&db);
        tasks
            .update_execution_snapshot(
                "user-replay",
                &TaskExecutionSnapshot {
                    branch_summary: Some(
                        "latest mixed-chat summary should stay a coarse fallback only".to_owned(),
                    ),
                    verifier_summary: Some("generic verifier memory".to_owned()),
                    learned_insights: Some(vec![js(
                        "Latest snapshot is not exact replay chronology.",
                    )]),
                },
            )
            .unwrap();
        let storage = learning(&db, &fx);
        let world = "root tmp test project modules castle";
        for r in [
            Replayed {
                id: "traj-current",
                chat_id: "chat-replay",
                task_run_id: "taskrun-current",
                task: "Fix Unity editor crash during level generation",
                branch: "stable checkpoint: inspected Level_031 asset import path",
                verifier: "runtime replay still required before final completion",
                insight: "Avoid trusting serialized YAML alone.",
                created_at: 400.0,
            },
            Replayed {
                id: "traj-other-task",
                chat_id: "chat-replay",
                task_run_id: "taskrun-other",
                task: "Fix a different level import path bug",
                branch: "stable checkpoint: inspected Level_032 asset import path",
                verifier: "runtime replay for Level_032 still pending",
                insight: "Different task in same chat should stay isolated.",
                created_at: 410.0,
            },
            Replayed {
                id: "traj-other-chat",
                chat_id: "chat-other",
                task_run_id: "taskrun-current",
                task: "Same taskRunId in another chat should not leak",
                branch: "foreign chat replay branch",
                verifier: "foreign chat verifier summary",
                insight: "Chat scope must be respected during exact replay lookup.",
                created_at: 420.0,
            },
        ] {
            storage.create_trajectory(trajectory(&r, world)).unwrap();
        }
        storage.flush().unwrap();
        let mut options = memory_with(&fx, Some(module("Castle")));
        options.task_execution_store = Some(tasks);
        options.trajectory_replay_retriever =
            Some(Rc::new(TrajectoryReplayRetriever::new(storage, None)));
        options.provider_router = Some(replay_router());
        let orch = Orchestrator::new(options).unwrap();

        let context = orch
            .build_trajectory_replay_context(replay_params(Some(200.0)))
            .await
            .unwrap();
        let text = |v: &Option<JsString>| {
            v.as_ref()
                .map(JsString::to_string_lossy)
                .unwrap_or_default()
        };
        assert!(
            context
                .project_world_fingerprint
                .clone()
                .unwrap_or_default()
                .contains("castle")
        );
        assert!(text(&context.branch_summary).contains("Level_031"));
        assert!(!text(&context.branch_summary).contains("Level_032"));
        assert!(text(&context.verifier_summary).contains("runtime replay"));
        assert!(!text(&context.verifier_summary).contains("foreign chat"));
        assert_eq!(
            context.learned_insights,
            Some(vec![js("Avoid trusting serialized YAML alone.")])
        );
        let telemetry = context.phase_telemetry.unwrap_or_default();
        assert_eq!(telemetry.len(), 1);
        let only = &telemetry[0];
        assert_eq!(only.phase, "planning");
        assert_eq!(only.provider, "kimi");
        assert_eq!(only.status.as_deref(), Some("approved"));
        assert_eq!(only.verifier_decision.as_deref(), Some("approve"));
        assert_eq!(only.phase_verdict.as_deref(), Some("clean"));
        assert_eq!(only.phase_verdict_score, Some(1.0));
    });
}

/// does not fall back to coarse task execution memory when an exact task replay has no replay
/// context
#[test]
fn does_not_fall_back_to_coarse_memory_when_an_exact_replay_has_no_context() {
    run(|| async {
        let fx = Fixture::new();
        let db = store_db();
        let tasks = executions(&db);
        tasks
            .update_execution_snapshot(
                "user-replay",
                &TaskExecutionSnapshot {
                    branch_summary: Some("coarse branch summary should not leak".to_owned()),
                    verifier_summary: Some("coarse verifier summary should not leak".to_owned()),
                    learned_insights: Some(vec![js(
                        "Coarse snapshot should stay isolated from exact replay lookups.",
                    )]),
                },
            )
            .unwrap();
        let storage = learning(&db, &fx);
        let mut bare = trajectory(
            &Replayed {
                id: "traj-no-replay",
                chat_id: "chat-replay",
                task_run_id: "taskrun-current",
                task: "Fix Unity editor crash during level generation",
                branch: "",
                verifier: "",
                insight: "",
                created_at: 500.0,
            },
            "",
        );
        bare.outcome.replay_context = None;
        bare.outcome.total_steps = 1.0;
        storage.create_trajectory(bare).unwrap();
        storage.flush().unwrap();
        let mut options = memory_with(&fx, Some(no_modules(0.0)));
        options.task_execution_store = Some(tasks);
        options.trajectory_replay_retriever =
            Some(Rc::new(TrajectoryReplayRetriever::new(storage, None)));
        let orch = Orchestrator::new(options).unwrap();

        let context = orch
            .build_trajectory_replay_context(replay_params(None))
            .await
            .unwrap();
        // The original's project is `/tmp/test-project`, so its fingerprint holds
        // "test project"; here it holds the name of this run's folder.
        let folder = world_of(&fx).replace("root ", "");
        let fingerprint = context
            .project_world_fingerprint
            .clone()
            .unwrap_or_default();
        assert!(fingerprint.contains(&folder), "{fingerprint}");
        assert_eq!(context.branch_summary, None);
        assert_eq!(context.verifier_summary, None);
        assert_eq!(context.learned_insights, Some(Vec::new()));
    });
}

fn interrupted_tree() -> GoalTree {
    let block = GoalBlockOutput {
        is_goal: true,
        estimated_minutes: 5.0,
        nodes: vec![GoalBlockNode {
            id: js("fix"),
            task: js("Fix the failing test"),
            depends_on: Vec::new(),
        }],
    };
    build_goal_tree_from_block(&block, "stable-profile", &js("Fix the failing test"), None).unwrap()
}

fn resuming(fx: &Fixture) -> Rc<Orchestrator> {
    let mut options = fx.options();
    options.interrupted_goal_trees = vec![interrupted_tree()];
    Orchestrator::new(options).unwrap()
}

async fn web(orch: &Rc<Orchestrator>, chat_id: &str, identity: &str, text: &str) {
    let mut incoming = message(chat_id, text);
    incoming.channel_type = ChannelType::Web;
    incoming.conversation_id = Some(identity.to_owned());
    incoming.user_id = identity.to_owned();
    orch.handle_message(incoming).await.unwrap();
}

/// does not surface interrupted goal trees to unrelated conversations
#[test]
fn does_not_surface_interrupted_goal_trees_to_unrelated_conversations() {
    run(|| async {
        let fx = Fixture::new();
        let orch = resuming(&fx);
        web(&orch, "other-chat", "other-profile", "hello").await;
        // v2 PAOR: PLANNING + answer turn.
        assert_eq!(fx.provider.chat_count(), 2);
        assert!(!sent(&fx, "other-chat", "interrupted goal tree"));
    });
}

/// resumes interrupted goal trees for the matching stable conversation identity
#[test]
fn resumes_interrupted_goal_trees_for_the_matching_identity() {
    run(|| async {
        let fx = Fixture::new();
        let orch = resuming(&fx);
        web(&orch, "ephemeral-chat", "stable-profile", "resume").await;
        assert_eq!(fx.provider.chat_count(), 0);
        assert!(sent(&fx, "ephemeral-chat", "interrupted goal tree"));
        assert!(fx.channel.markdowns.borrow().contains(&(
            "ephemeral-chat".to_owned(),
            "Resuming interrupted goal trees...".to_owned()
        )));

        fx.provider.calls.borrow_mut().clear();
        fx.channel.markdowns.borrow_mut().clear();
        web(&orch, "ephemeral-chat", "stable-profile", "continue").await;
        let first = fx.provider.chat_call(0).system.clone();
        assert!(first.contains("## Open Tasks"));
        assert!(first.contains("Fix the failing test"));
    });
}

/// records the triggering message once when showing a resume prompt and continuing normally
#[test]
fn records_the_triggering_message_once_with_a_resume_prompt() {
    run(|| async {
        let fx = Fixture::new();
        let orch = resuming(&fx);
        web(&orch, "ephemeral-chat", "stable-profile", "hello").await;
        let session = orch
            .session_manager_for_tests()
            .get_or_create_session("ephemeral-chat")
            .unwrap();
        let session = session.borrow();
        let is = |m: &sb_js::json::Object, key: &str, value: &str| {
            m.get(key)
                .and_then(Value::as_str)
                .is_some_and(|v| v.to_string_lossy() == value)
        };
        let said = session
            .visible_messages
            .as_deref()
            .unwrap_or_default()
            .iter()
            .filter(|m| is(m, "role", "user") && is(m, "content", "hello"))
            .count();
        assert_eq!(said, 1);
    });
}

/// does not mistake response-format instructions for the user's display name
#[test]
fn does_not_mistake_response_format_instructions_for_a_display_name() {
    run(|| async {
        let fx = Fixture::new();
        let db = store_db();
        let store = profiles(&db);
        let orch = with_profiles(&fx, store.clone());
        fx.provider.once(says("Preference update acknowledged."));
        hear(
            &orch,
            ChannelType::Cli,
            "chat-format-name-guard",
            "user1",
            "Bundan sonra bana kısa ve madde madde cevap ver.",
        )
        .await;
        let profile = store.get_profile("user1").unwrap().unwrap();
        assert_eq!(profile.display_name, None);
        assert_eq!(preference_text(&store, "user1", "verbosity"), "brief");
        assert_eq!(
            preference_text(&store, "user1", "responseFormat"),
            "bullet points"
        );
    });
}
