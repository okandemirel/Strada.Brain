//! Cases of `orchestrator.test.ts`: the tool surfaces, the routed workers, the monitor rollup and
//! the delegated runs. Each test's doc comment is the case's title.

#![allow(clippy::unwrap_used)]

mod ag2_main_support;

use std::cell::RefCell;
use std::rc::Rc;

use ag2_main_support::memory::Memory;
use ag2_main_support::*;
use sb_agent::agents::orchestrator::{
    ComplexityThreshold, Orchestrator, SupervisorAdmissionRequest, WorkerToolMetadata,
};
use sb_contracts::AppError;
use sb_contracts::agents::agent_state::AgentPhase;
use sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_contracts::agents::multi::workspace_lease_manager::{WorkspaceLease, WorkspaceLeaseKind};
use sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities;
use sb_contracts::agents::supervisor::supervisor_types::{ArtifactKind, WorkerRunStatus};
use sb_contracts::agents::tools::tool_core_interface::{ToolCategory, ToolRiskLevel};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::goals::types::GoalTree;
use sb_contracts::supervisor::supervisor_types::{SupervisorContext, SupervisorResult};
use sb_contracts::traits::NodeSupervisor;
use sb_js::JsString;
use sb_kernel::agent_core::engine::phase_write_access::phase_write_refusal;
use sb_tools::agents::tools::ask_user::AskUserTool;
use sb_tools::agents::tools::show_plan::ShowPlanTool;

fn worker_metadata(control_plane_only: bool) -> WorkerToolMetadata {
    WorkerToolMetadata {
        read_only: Some(true),
        control_plane_only: Some(control_plane_only),
        requires_bridge: Some(false),
        available: None,
        availability_reason: None,
    }
}

/// sends text response for a simple message
#[test]
fn sends_text_response_for_a_simple_message() {
    run(|| async {
        let fx = Fixture::new();
        let orch = fx.orch();
        say(&orch, "chat1", "Hi there").await;
        // v2 PAOR: call #1 is the PLANNING turn, call #2 is the answer turn.
        assert_eq!(fx.provider.chat_count(), 2);
        assert!(
            fx.channel
                .markdowns
                .borrow()
                .contains(&("chat1".to_owned(), "Hello!".to_owned()))
        );
    });
}

/// keeps control-plane tools out of worker tool pools
#[test]
fn keeps_control_plane_tools_out_of_worker_tool_pools() {
    run(|| async {
        let fx = Fixture::new();
        let tools: Vec<Rc<dyn ITool>> = vec![
            Rc::new(AskUserTool),
            Rc::new(ShowPlanTool),
            fx.read.clone(),
            fx.write.clone(),
        ];
        let orch = Orchestrator::new(fx.options_with(tools)).unwrap();
        say(&orch, "chat-tool-surface", "Hi there").await;
        let names = fx.provider.chat_call(0).tools.clone();
        assert!(names.contains(&"file_read".to_owned()));
        assert!(!names.contains(&"ask_user".to_owned()));
        assert!(!names.contains(&"show_plan".to_owned()));
    });
}

/// filters bridge-required MCP tools from worker tool pools
#[test]
fn filters_bridge_required_mcp_tools_from_worker_tool_pools() {
    run(|| async {
        let fx = Fixture::new();
        let bridge = MockTool::new("unity_scene_info");
        let tools: Vec<Rc<dyn ITool>> = vec![bridge.clone(), fx.read.clone()];
        let orch = Orchestrator::new(fx.options_with(tools)).unwrap();
        orch.put_tool_for_tests(
            bridge,
            WorkerToolMetadata {
                read_only: Some(true),
                control_plane_only: Some(false),
                requires_bridge: Some(true),
                available: Some(false),
                availability_reason: None,
            },
        );
        say(&orch, "chat-bridge-filter", "Hi there").await;
        let names = fx.provider.chat_call(0).tools.clone();
        assert!(names.contains(&"file_read".to_owned()));
        assert!(!names.contains(&"unity_scene_info".to_owned()));
    });
}

/// refreshes dynamic tool metadata when a tool is removed and re-added
#[test]
fn refreshes_dynamic_tool_metadata_when_a_tool_is_removed_and_re_added() {
    run(|| async {
        let fx = Fixture::new();
        let orch = Orchestrator::new(fx.options_with(vec![fx.read.clone()])).unwrap();
        orch.add_tool(MockTool::new("dynamic_probe"), Some(worker_metadata(true)))
            .unwrap();
        orch.remove_tool("dynamic_probe");
        orch.add_tool(MockTool::new("dynamic_probe"), Some(worker_metadata(false)))
            .unwrap();
        say(&orch, "chat-dynamic-tool", "Inspect the workspace").await;
        let names = fx.provider.chat_call(0).tools.clone();
        assert!(names.contains(&"dynamic_probe".to_owned()));
    });
}

/// derives dynamic worker-tool metadata from enhanced tools added after construction
#[test]
fn derives_dynamic_worker_tool_metadata_from_enhanced_tools_added_after_construction() {
    run(|| async {
        let fx = Fixture::new();
        let orch = Orchestrator::new(fx.options_with(vec![fx.read.clone()])).unwrap();
        let mut meta = metadata("delegate_specialist", false);
        meta.description = "Delegates a subtask".to_owned();
        meta.category = ToolCategory::Custom;
        meta.risk_level = ToolRiskLevel::Caution;
        let delegate = MockTool::with("delegate_specialist", meta);
        orch.add_tool(delegate.clone(), None).unwrap();
        fx.provider.once(uses(
            "Plan: delegate the analysis.",
            vec![call("tc-delegate", "delegate_specialist", "{}")],
        ));
        say(
            &orch,
            "chat-dynamic-enhanced-tool",
            "Analyze the bug and plan the fix",
        )
        .await;
        let names = fx.provider.chat_call(0).tools.clone();
        assert!(names.contains(&"delegate_specialist".to_owned()));
        assert_eq!(
            delegate.count(),
            0,
            "a tool whose metadata says it writes ran while planning"
        );
        assert!(
            tool_result_contents(&fx.provider.chat_call(1))
                .join("\n")
                .contains(&phase_write_refusal(AgentPhase::Planning))
        );
    });
}

/// persists only the visible transcript to conversation memory
#[test]
fn persists_only_the_visible_transcript_to_conversation_memory() {
    run(|| async {
        let fx = Fixture::new();
        let memory = Rc::new(Memory::default());
        let mut options = fx.options_with(vec![fx.read.clone()]);
        options.require_confirmation = false;
        options.memory_db_path = Some(format!("{}/memory", fx.path()));
        options.memory_manager = Some(memory.clone());
        let orch = Orchestrator::new(options).unwrap();
        let sessions = orch.session_manager_for_tests();
        let session = sessions.get_or_create_session("chat-visible-only").unwrap();
        let line = |role: &str, content: &str| {
            let mut entry = sb_js::json::Object::new();
            entry.insert("role", sb_js::json::Value::from(role));
            entry.insert("content", sb_js::json::Value::from(content));
            Rc::new(entry)
        };
        session.borrow_mut().messages = vec![
            line("user", "Analyze the freeze"),
            line("assistant", "Geçmiş bağlamı çıkar\nmemory_search ile ara."),
            line("user", "[VISIBILITY REVIEW REQUIRED] Continue internally."),
            line("assistant", "Root cause verified."),
        ];
        session.borrow_mut().visible_messages = Some(vec![
            line("user", "Analyze the freeze"),
            line("assistant", "Root cause verified."),
        ]);

        let visible = sessions.get_visible_transcript(&session);
        sessions
            .persist_session_to_memory("chat-visible-only", &visible, true, None, None)
            .unwrap()
            .await
            .unwrap();

        let stored = memory.stored.borrow()[0].1.to_string_lossy();
        assert!(stored.contains("Analyze the freeze"));
        assert!(stored.contains("Root cause verified."));
        assert!(!stored.contains("Geçmiş bağlamı çıkar"));
        assert!(!stored.contains("[VISIBILITY REVIEW REQUIRED]"));
    });
}

/// builds provider intelligence from the identity-scoped preference instead of the raw chat id
#[test]
fn builds_provider_intelligence_from_the_identity_scoped_preference() {
    run(|| async {
        let fx = Fixture::new();
        *fx.manager.active.borrow_mut() = ("chat-worker".to_owned(), "chat-model".to_owned());
        fx.manager.active_by_key.borrow_mut().insert(
            "user-scoped".to_owned(),
            ("persona-worker".to_owned(), "persona-model".to_owned()),
        );
        *fx.manager.capabilities.borrow_mut() = Some(ProviderCapabilities {
            context_window: Some(64000.0),
            thinking_supported: Some(true),
            tool_calling: true,
            streaming: true,
            vision: false,
            special_features: Some(vec!["reasoning".to_owned()]),
            ..ProviderCapabilities::default()
        });
        let orch = fx.orch();
        let mut incoming = message("shared-chat", "Hi there");
        incoming.user_id = "user-scoped".to_owned();
        orch.handle_message(incoming).await.unwrap();

        assert!(
            fx.manager
                .asked_active
                .borrow()
                .contains(&"user-scoped".to_owned())
        );
        let context = turn_context_of(&fx.provider.chat_call(0));
        assert!(context.contains("Provider: persona-worker"), "{context}");
        assert!(context.contains("Model: persona-model"), "{context}");
    });
}

/// keeps the selected provider as executor while routing plan and synthesis through
/// orchestrator-assigned workers
#[test]
fn keeps_the_selected_provider_as_executor_while_routing_plan_and_synthesis() {
    run(|| async {
        let seats = Seats::new(true);
        let clean = r#"{"status":"clean","summary":"No issues found."}"#;
        seats.planner.once(says("Plan:\n1. Read the file"));
        seats
            .executor
            .once(uses(
                "Reading the file first.",
                vec![call("tc-plan", "file_read", r#"{"path":"test.cs"}"#)],
            ))
            .once(says("Execution draft complete.\nDONE"))
            .once(says(clean))
            .once(says(clean));
        seats.reviewer.once(says(clean)).once(says(
            r#"{"decision":"approve","summary":"Completion review approved the executor result.","closureStatus":"verified","openInvestigations":[],"findings":[],"requiredActions":[],"reviews":{"security":"clean","code":"clean","simplify":"clean"},"logStatus":"clean"}"#,
        ));
        seats.synth.once(says("Supervisor final answer"));

        let orch = seats.orch();
        say(&orch, "chat-supervisor", "Fix the file issue").await;

        assert_eq!(seats.planner.chat_count(), 1);
        assert_eq!(seats.executor.chat_count(), 2);
        assert_eq!(seats.reviewer.chat_count(), 0);
        assert_eq!(seats.synth.chat_count(), 1);
        let planned = turn_context_of(&seats.planner.chat_call(0));
        assert!(planned.contains("Current worker role: planner"));
        assert!(planned.contains("Provider: planner"));
        assert!(!planned.contains("Provider: executor"));
        let executed = turn_context_of(&seats.executor.chat_call(0));
        assert!(executed.contains("Current worker role: executor"));
        assert!(executed.contains("Provider: executor"));
        let synthesized = &seats.synth.chat_call(0).system;
        assert!(synthesized.contains("Current worker role: synthesizer"));
        assert!(synthesized.contains("Provider: synth"));
        assert!(seats.fx.channel.markdowns.borrow().contains(&(
            "chat-supervisor".to_owned(),
            "Supervisor final answer".to_owned()
        )));
    });
}

/// injects an exact response contract into orchestrated worker prompts for literal-output requests
#[test]
fn injects_an_exact_response_contract_into_orchestrated_worker_prompts() {
    run(|| async {
        let seats = Seats::new(true);
        seats.planner.once(uses(
            "Plan:\n1. Finish the task",
            vec![call("tc-plan", "file_read", r#"{"path":"test.cs"}"#)],
        ));
        seats.executor.once(says("Atlas\nDONE"));
        seats.synth.once(says("Atlas"));

        let orch = seats.orch();
        say(&orch, "chat-exact-output", "Reply with only: \"Atlas\"").await;

        for seat in [&seats.planner, &seats.synth] {
            let system = &seat.chat_call(0).system;
            assert!(system.contains("## STRICT RESPONSE CONTRACT"));
            assert!(system.contains("The user requested an exact output literal: \"Atlas\""));
        }
        assert!(
            seats
                .fx
                .channel
                .markdowns
                .borrow()
                .contains(&("chat-exact-output".to_owned(), "Atlas".to_owned()))
        );
    });
}

/// The orchestrator of the monitor cases: no tools, no confirmation.
fn monitored(fx: &Fixture) -> (Rc<Orchestrator>, Rc<Monitor>) {
    fx.manager.any_name.set(true);
    fx.manager.add(fx.provider.clone(), "default");
    let mut options = fx.options_with(Vec::new());
    options.require_confirmation = false;
    let orch = Orchestrator::new(options).unwrap();
    let monitor = Rc::new(Monitor::default());
    orch.set_monitor_lifecycle(monitor.clone());
    (orch, monitor)
}

/// rolls a re-scoped worker run UP to the parent goal episode (joinEpisode, not a new
/// conversation)
#[test]
fn rolls_a_re_scoped_worker_run_up_to_the_parent_goal_episode() {
    run(|| async {
        let fx = Fixture::new();
        let (orch, monitor) = monitored(&fx);
        let mut incoming = message("worker-chat", "Investigate the complex failure");
        incoming.monitor_scope = Some("parent-goal-scope".to_owned());
        orch.handle_message(incoming).await.unwrap();

        let parent = Some("parent-goal-scope".to_owned());
        assert!(monitor.of("joinEpisode").contains(&(
            "worker-chat".to_owned(),
            "Investigate the complex failure".to_owned(),
            parent.clone()
        )));
        assert!(monitor.of("requestStart").is_empty());
        assert!(monitor.of("joinEpisodeEnd").contains(&(
            "worker-chat".to_owned(),
            "false".to_owned(),
            parent
        )));
        assert!(monitor.of("requestEnd").is_empty());
    });
}

fn scoped_run(chat_id: &str, monitor_scope: &str) -> Background {
    Background {
        channel_type: Some("cli".to_owned()),
        monitor_scope: Some(monitor_scope.to_owned()),
        ..chat(chat_id)
    }
}

/// runBackgroundTask JOINs the parent episode when monitorScope differs from the worker's own
/// scope (non-dormant consumer)
#[test]
fn background_run_joins_the_parent_episode_when_monitor_scope_differs() {
    run(|| async {
        let fx = Fixture::new();
        fx.provider.once(says("Worker done."));
        let (orch, monitor) = monitored(&fx);
        background(
            &orch,
            "Investigate a sub-goal",
            scoped_run("distinct-worker-chat", "parent-goal-scope"),
        )
        .await;

        let parent = Some("parent-goal-scope".to_owned());
        assert!(monitor.of("joinEpisode").contains(&(
            "distinct-worker-chat".to_owned(),
            "Investigate a sub-goal".to_owned(),
            parent.clone()
        )));
        assert!(monitor.of("joinEpisodeEnd").contains(&(
            "distinct-worker-chat".to_owned(),
            "false".to_owned(),
            parent
        )));
        assert!(monitor.of("requestStart").is_empty());
        assert!(monitor.of("requestEnd").is_empty());
    });
}

/// runBackgroundTask stays monitor-silent when monitorScope equals its own scope (supervisor node
/// shares the parent scope; the DAG represents it)
#[test]
fn background_run_stays_monitor_silent_when_monitor_scope_is_its_own() {
    run(|| async {
        let fx = Fixture::new();
        fx.provider.once(says("Worker done."));
        let (orch, monitor) = monitored(&fx);
        background(
            &orch,
            "Investigate a sub-goal",
            scoped_run("shared-scope-chat", "shared-scope-chat"),
        )
        .await;
        for method in [
            "joinEpisode",
            "joinEpisodeEnd",
            "requestStart",
            "requestEnd",
        ] {
            assert!(monitor.of(method).is_empty(), "{method}");
        }
    });
}

struct Lease;

#[async_trait::async_trait(?Send)]
impl WorkspaceLease for Lease {
    fn id(&self) -> String {
        "lease-1".to_owned()
    }
    fn kind(&self) -> WorkspaceLeaseKind {
        WorkspaceLeaseKind::TempCopy
    }
    fn source_root(&self) -> String {
        "/tmp/lease-1".to_owned()
    }
    fn lease_root(&self) -> String {
        "/tmp/lease-1".to_owned()
    }
    fn path(&self) -> String {
        "/tmp/lease-1".to_owned()
    }
    fn label(&self) -> Option<String> {
        None
    }
    fn worker_id(&self) -> Option<String> {
        None
    }
    fn created_at(&self) -> f64 {
        0.0
    }
    async fn commit(&self) -> Result<WorkspaceCommitResult, AppError> {
        Err(AppError::new("the original's lease has no commit"))
    }
    async fn release(&self) -> Result<(), AppError> {
        Ok(())
    }
}

/// omits ephemeral workspace paths from worker artifacts when the lease is released by the caller
#[test]
fn omits_ephemeral_workspace_paths_from_worker_artifacts() {
    run(|| async {
        let fx = Fixture::new();
        fx.provider
            .once(says("Plan: finish the nested task."))
            .once(says("Nested worker answer"));
        let (orch, _) = monitored(&fx);
        let result = worker(
            &orch,
            "Nested worker task",
            Background {
                mode: Some("delegated".to_owned()),
                channel_type: Some("cli".to_owned()),
                workspace_lease: Some(Rc::new(Lease)),
                workspace_lease_retained: Some(false),
                ..chat("bg-worker-artifact")
            },
        )
        .await;
        let artifact = result
            .artifacts
            .iter()
            .find(|a| a.kind == ArtifactKind::Workspace);
        assert!(artifact.is_some());
        assert_eq!(artifact.unwrap().path, None);
    });
}

async fn pinned(label: &str, name: &str, model: &str, chat_id: &str) {
    let fx = Fixture::new();
    let default = Provider::named("default");
    let assigned = Provider::named(name);
    assigned
        .once(says("Plan: inspect the screenshot."))
        .once(says("Assigned provider answer"));
    *fx.manager.primary.borrow_mut() = default.clone();
    *fx.manager.active.borrow_mut() = ("default".to_owned(), "default".to_owned());
    fx.manager.primary_by_name.set(true);
    fx.manager.add(default.clone(), "default");
    // `getProviderByName` answers the assigned provider only.
    fx.manager.by_name.borrow_mut().remove("default");
    fx.manager.add(assigned.clone(), model);
    *fx.manager.capabilities.borrow_mut() = Some(ProviderCapabilities::default());
    let mut options = fx.options_with(Vec::new());
    options.require_confirmation = false;
    options.supervisor_complexity_threshold = Some(ComplexityThreshold::Complex);
    let orch = Orchestrator::new(options).unwrap();

    let result = worker(
        &orch,
        "Inspect screenshot",
        Background {
            mode: Some("delegated".to_owned()),
            channel_type: Some("cli".to_owned()),
            assigned_provider: Some(label.to_owned()),
            assigned_model: Some(model.to_owned()),
            ..chat(chat_id)
        },
    )
    .await;

    assert_eq!(result.status, WorkerRunStatus::Completed);
    assert_eq!(result.provider, name);
    assert_eq!(result.model.as_deref(), Some(model));
    assert_eq!(assigned.chat_count(), 2);
    assert_eq!(default.chat_count(), 0);
}

/// pins delegated worker runs to the supervisor-assigned provider
#[test]
fn pins_delegated_worker_runs_to_the_supervisor_assigned_provider() {
    run(|| pinned("claude", "claude", "model-pinned", "delegated-provider-pin"));
}

/// canonicalizes delegated worker provider labels before pinning execution
#[test]
fn canonicalizes_delegated_worker_provider_labels_before_pinning_execution() {
    run(|| {
        pinned(
            "Kimi (Moonshot)",
            "kimi",
            "model-for-coding",
            "delegated-provider-pin-labeled",
        )
    });
}

/// A supervisor that answers when released.
struct Brain {
    asked: Rc<RefCell<Vec<String>>>,
    held: sb_rt::Task<()>,
}

#[async_trait::async_trait(?Send)]
impl NodeSupervisor for Brain {
    fn should_execute(&self, _: String, _: Option<GoalTree>) -> Result<bool, AppError> {
        Ok(true)
    }
    async fn execute(
        &self,
        task: String,
        _: SupervisorContext,
    ) -> Result<Option<SupervisorResult>, AppError> {
        self.asked.borrow_mut().push(task.clone());
        self.held.clone().await;
        Ok(Some(SupervisorResult {
            success: true,
            output: JsString::from(format!("{task} done").as_str()),
            total_nodes: 1.0,
            succeeded: 1.0,
            failed: 0.0,
            blocked: 0.0,
            skipped: 0.0,
            total_cost: 0.0,
            total_duration: 0.0,
            node_results: Vec::new(),
            partial: false,
            verification: None,
        }))
    }
}

/// lets concurrent complex background tasks use supervisor on different channels with the same
/// conversation scope
///
/// The original stubs the classifier to say "complex"; here the real one decides, which reads
/// 120 characters and more as complex, so the prompts are lengthened.
#[test]
fn concurrent_supervisor_runs_on_different_channels_with_one_conversation_scope() {
    run(|| async {
        let fx = Fixture::new();
        fx.manager.any_name.set(true);
        fx.manager.add(fx.provider.clone(), "default");
        let asked: Rc<RefCell<Vec<String>>> = Rc::default();
        let release = sb_rt::Task::pending();
        let mut options = fx.options_with(Vec::new());
        options.require_confirmation = false;
        options.supervisor_brain = Some(Rc::new(Brain {
            asked: asked.clone(),
            held: release.clone(),
        }));
        options.supervisor_complexity_threshold = Some(ComplexityThreshold::Complex);
        let orch = Orchestrator::new(options).unwrap();

        let padding = ", which spans the authentication module, the database schema, the integration tests and the end to end checks";
        let prompts = [
            format!("Cross-channel task A{padding}"),
            format!("Cross-channel task B{padding}"),
        ];
        let admit = |prompt: &str, channel: &str| {
            let orch = orch.clone();
            let request = SupervisorAdmissionRequest {
                prompt: JsString::from(prompt),
                chat_id: "shared-chat".to_owned(),
                channel_type: Some(channel.to_owned()),
                conversation_id: Some("thread-42".to_owned()),
                ..SupervisorAdmissionRequest::default()
            };
            sb_rt::start(async move { orch.evaluate_supervisor_admission(request).await })
        };
        let first = admit(&prompts[0], "web");
        let second = admit(&prompts[1], "telegram");

        for _ in 0..1000 {
            if asked.borrow().len() == 2 {
                break;
            }
            sb_rt::sleep(1.0).await;
        }
        assert_eq!(asked.borrow().len(), 2);
        release.settle(());

        let first = first.await.unwrap();
        let second = second.await.unwrap();
        for (decision, prompt) in [(&first, &prompts[0]), (&second, &prompts[1])] {
            assert_eq!(decision.path(), "supervisor");
            let sb_agent::agents::orchestrator::SupervisorAdmissionDecision::Supervisor(result) =
                decision
            else {
                panic!("not a supervisor decision");
            };
            assert_eq!(result.output.to_string_lossy(), format!("{prompt} done"));
        }
        assert_eq!(fx.provider.chat_count(), 0);
    });
}
