//! Cases of `orchestrator.test.ts`: the events a run announces (tool results, the workspace's
//! file, canvas and terminal frames, the instincts applied) and goal blocks handed to the task
//! manager. Each test's doc comment is the case's title.

#![allow(clippy::unwrap_used)]

mod ag2_main_support;

use std::cell::RefCell;
use std::rc::Rc;

use ag2_main_support::*;
use sb_agent::agents::orchestrator::{Orchestrator, OrchestratorOptions};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ToolCall;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_messages_interface::{Attachment, AttachmentType, ChannelType};
use sb_contracts::core::event_bus::{LearningEvent, ToolResultEvent};
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::dashboard::workspace_events::WorkspaceEvent;
use sb_contracts::learning::types::{Instinct, InstinctStats};
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_contracts::traits::{
    TaskControl, TaskControlSubmitOptions, TaskControlSubmitOptionsUserContent,
};
use sb_js::JsString;
use sb_js::json::Value;
use sb_learning::agents::instinct_retriever::{InstinctRetriever, InstinctRetrieverOptions};
use sb_learning::learning::matching::pattern_matcher::{PatternMatcher, PatternMatcherOptions};
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_rt::{BusListener, Emit, Event, Handled};
use sb_sqlite::Db;

#[derive(Default)]
struct Events(RefCell<Vec<ToolResultEvent>>);

impl Emit<LearningEvent> for Events {
    fn emit(&self, event: &LearningEvent) {
        if let LearningEvent::ToolResult(result) = event {
            self.0.borrow_mut().push(result.clone());
        }
    }
}

fn unconfirmed(fx: &Fixture, tools: Vec<Rc<dyn ITool>>) -> OrchestratorOptions {
    let mut options = fx.options_with(tools);
    options.require_confirmation = false;
    options
}

fn announcing(fx: &Fixture, tools: Vec<Rc<dyn ITool>>) -> (OrchestratorOptions, Rc<Events>) {
    let events = Rc::new(Events::default());
    let mut options = unconfirmed(fx, tools);
    options.event_emitter = Some(events.clone());
    (options, events)
}

fn read(id: &str, path: &str) -> ToolCall {
    call(id, "file_read", &format!(r#"{{"path":"{path}"}}"#))
}

/// The planning turn, one tool turn and the answer.
fn script(fx: &Fixture, plan: &str, tool_use: ToolCall) {
    fx.provider
        .once(says(plan))
        .once(uses("", vec![tool_use]))
        .once(says("Done."));
}

/// should accept optional eventEmitter parameter
#[test]
fn accepts_an_optional_event_emitter() {
    run(|| async {
        let fx = Fixture::new();
        let (options, _) = announcing(&fx, vec![fx.read.clone()]);
        assert!(Orchestrator::new(options).is_ok());
    });
}

async fn one_read(chat_id: &str, tools_with_write: bool) -> Vec<ToolResultEvent> {
    let fx = Fixture::new();
    let mut tools: Vec<Rc<dyn ITool>> = vec![fx.read.clone()];
    if tools_with_write {
        tools.push(fx.write.clone());
    }
    let (options, events) = announcing(&fx, tools);
    let orch = Orchestrator::new(options).unwrap();
    script(&fx, "Plan: read the file.", read("tc1", "test.cs"));
    say(&orch, chat_id, "Read file").await;
    events.0.take()
}

/// should emit tool:result event for each tool call result
#[test]
fn emits_a_tool_result_event_for_each_result() {
    run(|| async {
        let events = one_read("event1", true).await;
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].tool_name, "file_read");
        assert!(events[0].success);
        assert!(events[0].timestamp > 0.0);
    });
}

/// should include correct fields in event payload
///
/// The original asks that the properties are there; the type has them, so they are checked for
/// what this run put in them.
#[test]
fn puts_the_fields_in_the_event_payload() {
    run(|| async {
        let events = one_read("event2", false).await;
        let event = &events[0];
        assert!(!event.session_id.is_empty());
        assert_eq!(event.tool_name, "file_read");
        assert_eq!(
            Value::Object(event.input.clone()),
            val(r#"{"path":"test.cs"}"#)
        );
        assert_eq!(event.output, js("file_read result"));
        assert!(event.success);
        assert!(event.timestamp > 0.0);
    });
}

/// should not throw when eventEmitter is not provided
#[test]
fn runs_without_an_event_emitter() {
    run(|| async {
        let fx = Fixture::new();
        fx.provider
            .once(uses("", vec![read("tc1", "test.cs")]))
            .once(says("Done."));
        let orch = fx.orch();
        let outcome = orch.handle_message(message("noevent", "Read file")).await;
        assert!(outcome.is_ok());
    });
}

/// Keeps every event of these names, in the order they came.
fn hear_of(bus: &WorkspaceBus, names: &[&'static str]) -> Rc<RefCell<Vec<WorkspaceEvent>>> {
    let heard: Rc<RefCell<Vec<WorkspaceEvent>>> = Rc::default();
    for name in names {
        let heard = heard.clone();
        let listener: BusListener<WorkspaceEvent> = Rc::new(move |event: &WorkspaceEvent| {
            heard.borrow_mut().push(event.clone());
            Handled::Done(Ok(()))
        });
        bus.on(name, &listener);
    }
    heard
}

fn new_bus() -> WorkspaceBus {
    WorkspaceBus::new(|_| {}, sb_rt::date_now)
}

fn with_bus(fx: &Fixture) -> (Rc<Orchestrator>, WorkspaceBus) {
    let (options, _) = announcing(fx, vec![fx.read.clone(), fx.write.clone()]);
    let orch = Orchestrator::new(options).unwrap();
    let bus = new_bus();
    orch.set_workspace_bus(bus.clone());
    (orch, bus)
}

/// should emit code:file_open for file_write without reading the disk, then mode_suggest
#[test]
fn emits_file_open_for_a_write_then_mode_suggest() {
    run(|| async {
        let fx = Fixture::new();
        let (orch, bus) = with_bus(&fx);
        let heard = hear_of(&bus, &["code:file_open", "workspace:mode_suggest"]);
        script(
            &fx,
            "Plan: write the file.",
            call(
                "tc1",
                "file_write",
                r#"{"path":"test.cs","content":"hello"}"#,
            ),
        );
        say(&orch, "wscode1", "Write file").await;
        orch.drain_workspace_code_events().await;

        let heard = heard.borrow();
        // The file event reaches the monitor before the mode suggestion, and each comes once.
        assert_eq!(
            heard.iter().map(WorkspaceEvent::name).collect::<Vec<_>>(),
            ["code:file_open", "workspace:mode_suggest"]
        );
        let WorkspaceEvent::CodeFileOpen(open) = &heard[0] else {
            panic!("not a file open");
        };
        assert_eq!(open.path, "test.cs");
        assert_eq!(open.content, js("hello"));
        assert_eq!(open.touched_status.map(|t| t.as_str()), Some("new"));
        let WorkspaceEvent::WorkspaceModeSuggest(suggest) = &heard[1] else {
            panic!("not a mode suggestion");
        };
        assert_eq!(suggest.mode, "code");
    });
}

/// should fall back to tool output for file_read when the file is unreadable
#[test]
fn falls_back_to_tool_output_for_an_unreadable_file() {
    run(|| async {
        let fx = Fixture::new();
        let (orch, bus) = with_bus(&fx);
        let heard = hear_of(&bus, &["code:file_open"]);
        script(&fx, "Plan: read the file.", read("tc1", "missing.cs"));
        let outcome = orch.handle_message(message("wscode2", "Read file")).await;
        assert!(outcome.is_ok());
        orch.drain_workspace_code_events().await;

        let heard = heard.borrow();
        assert_eq!(heard.len(), 1);
        let WorkspaceEvent::CodeFileOpen(open) = &heard[0] else {
            panic!("not a file open");
        };
        assert_eq!(open.path, "missing.cs");
        assert_eq!(open.content, js("file_read result"));
    });
}

// ── two portal clients ────────────────────────────────────────────────────

/// One frame of the workspace: its type, the identity it is stamped with and what it carries.
struct Frame {
    kind: &'static str,
    origin: Option<String>,
    payload: String,
}

fn frame_of(event: &WorkspaceEvent) -> Frame {
    let text = JsString::to_string_lossy;
    let (origin, payload) = match event {
        WorkspaceEvent::MonitorAgentActivity(p) => (&p.conversation_id, text(&p.detail)),
        WorkspaceEvent::CanvasShapesAdd(p) => (
            &p.conversation_id,
            p.shapes
                .iter()
                .map(|s| sb_js::json::stringify(&Value::Object(s.props.clone())).unwrap())
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        WorkspaceEvent::WorkspaceModeSuggest(p) => (&p.conversation_id, text(&p.reason)),
        WorkspaceEvent::CodeTerminalOutput(p) => (
            &p.conversation_id,
            format!(
                "{}\n{}",
                p.command.as_ref().map(text).unwrap_or_default(),
                text(&p.content)
            ),
        ),
        WorkspaceEvent::CodeFileOpen(p) => (
            &p.conversation_id,
            format!("{}\n{}", p.path, text(&p.content)),
        ),
        WorkspaceEvent::CodeFileUpdate(p) => (
            &p.conversation_id,
            format!(
                "{}\n{}\n{}\n{}",
                p.path,
                text(&p.diff),
                text(&p.original),
                text(&p.modified)
            ),
        ),
        other => panic!("unexpected event {}", other.name()),
    };
    Frame {
        kind: event.name(),
        origin: origin.clone(),
        payload,
    }
}

/// Stands for the monitor bridge and the portal's sockets (another unit's): a frame stamped
/// with an identity goes to that identity's client, an unstamped one to every client, which is
/// the leak the case is about.
struct Portal {
    profile: &'static str,
    frames: Vec<Frame>,
}

impl Portal {
    fn of<'a>(&'a self, kind: &'a str) -> String {
        self.frames
            .iter()
            .filter(|f| f.kind == kind)
            .map(|f| f.payload.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn everything(&self) -> String {
        self.frames.iter().map(|f| f.payload.as_str()).collect()
    }
}

fn connect(bus: &WorkspaceBus, profile: &'static str) -> Rc<RefCell<Portal>> {
    let portal = Rc::new(RefCell::new(Portal {
        profile,
        frames: Vec::new(),
    }));
    for name in [
        "monitor:agent_activity",
        "canvas:shapes_add",
        "workspace:mode_suggest",
        "code:terminal_output",
        "code:file_open",
        "code:file_update",
    ] {
        let client = portal.clone();
        let listener: BusListener<WorkspaceEvent> = Rc::new(move |event: &WorkspaceEvent| {
            let frame = frame_of(event);
            let mut client = client.borrow_mut();
            if frame.origin.as_deref().is_none_or(|o| o == client.profile) {
                client.frames.push(frame);
            }
            Handled::Done(Ok(()))
        });
        bus.on(name, &listener);
    }
    portal
}

/// keeps one portal identity's tool output, files and commands from another
///
/// The web channel and its monitor bridge are not part of this crate: two clients stand for
/// them and filter on the identity the run stamps each frame with.
#[test]
fn keeps_one_portal_identity_s_output_from_another() {
    run(|| async {
        const A: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
        const B: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
        let fx = Fixture::new();
        std::fs::write(
            format!("{}/Secret.cs", fx.path()),
            "// the secret payment key",
        )
        .unwrap();
        std::fs::write(
            format!("{}/Edited.cs", fx.path()),
            "// the secret edit landed",
        )
        .unwrap();
        let tool = |name: &str, content: &str| -> Rc<dyn ITool> {
            let tool = MockTool::new(name);
            tool.returns(content);
            tool
        };
        let (options, _) = announcing(
            &fx,
            vec![
                tool(
                    "diagram_tool",
                    "```mermaid\ngraph TD; secret_payment --> secret_key\n```",
                ),
                tool("file_read", "read ok"),
                tool("file_write", "write ok"),
                tool("file_edit", "edit ok"),
                tool("shell_exec", "the secret build output"),
            ],
        );
        let orch = Orchestrator::new(options).unwrap();
        let bus = new_bus();
        orch.set_workspace_bus(bus.clone());
        let alice = connect(&bus, A);
        let bob = connect(&bus, B);

        fx.provider
            .once(says("Plan: inspect and patch."))
            .once(uses(
                "",
                vec![
                    call("tc1", "diagram_tool", "{}"),
                    read("tc2", "Secret.cs"),
                    call(
                        "tc3",
                        "file_write",
                        r#"{"path":"New.cs","content":"the secret patch"}"#,
                    ),
                    call(
                        "tc4",
                        "file_edit",
                        r#"{"path":"Edited.cs","old_string":"draft","new_string":"the secret edit landed"}"#,
                    ),
                    call("tc5", "shell_exec", r#"{"command":"echo secret"}"#),
                ],
            ))
            .once(says("Done."));
        let mut incoming = message("chat-alice", "Patch the payment flow");
        incoming.channel_type = ChannelType::Web;
        incoming.user_id = A.to_owned();
        incoming.conversation_id = Some(A.to_owned());
        orch.handle_message(incoming).await.unwrap();
        orch.drain_workspace_code_events().await;

        let alice = alice.borrow();
        let bob = bob.borrow();
        assert!(alice.of("canvas:shapes_add").contains("secret_payment"));
        assert!(
            alice
                .of("code:file_open")
                .contains("the secret payment key")
        );
        assert!(alice.of("code:file_open").contains("the secret patch"));
        assert!(
            alice
                .of("code:file_update")
                .contains("the secret edit landed")
        );
        assert!(
            alice
                .of("code:terminal_output")
                .contains("the secret build output")
        );
        for kind in [
            "canvas:shapes_add",
            "code:file_open",
            "code:file_update",
            "code:terminal_output",
        ] {
            assert_eq!(bob.of(kind), "", "{kind}");
        }
        assert!(!bob.everything().contains("secret"));
    });
}

// ── applied instincts ─────────────────────────────────────────────────────

fn instinct(id: &str, trigger: &str, confidence: f64) -> Instinct {
    let now = sb_rt::date_now();
    Instinct {
        id: id.to_owned(),
        name: js(id),
        r#type: "tool_usage".into(),
        status: "active".into(),
        confidence,
        trigger_pattern: js(trigger),
        action: js(&format!("Some insights of {id}")),
        context_conditions: Vec::new(),
        stats: InstinctStats {
            times_suggested: 10.0,
            times_applied: 8.0,
            times_failed: 2.0,
            success_rate: 0.8,
            average_execution_ms: 100.0,
            ..InstinctStats::default()
        },
        created_at: now,
        updated_at: now,
        evolved_to: None,
        source_trajectory_ids: Vec::new(),
        tags: Vec::new(),
        embedding: None,
        bayesian_alpha: None,
        bayesian_beta: None,
        cooling_started_at: None,
        cooling_failures: None,
        origin_session_id: None,
        origin_boot_count: None,
        cross_session_hit_count: None,
        migrated_at: None,
        factor_recency: None,
        factor_consistency: None,
        factor_scope_breadth: None,
        factor_user_validation: None,
        factor_cross_session: None,
        trust_level: None,
        seed: None,
        scope_type: None,
        user_id: None,
    }
}

/// The original scripts the retriever's answer; here a real one finds these instincts.
fn retriever(fx: &Fixture, instincts: &[(&str, &str, f64)]) -> Rc<InstinctRetriever> {
    let storage = LearningStorage::new(Db::spawn().unwrap(), format!("{}/learning.db", fx.path()));
    storage.initialize().unwrap();
    for (id, trigger, confidence) in instincts {
        storage
            .create_instinct(&instinct(id, trigger, *confidence), None)
            .unwrap();
    }
    Rc::new(InstinctRetriever::new(
        PatternMatcher::new(storage.clone(), PatternMatcherOptions::default()),
        InstinctRetrieverOptions {
            storage: Some(storage),
            ..InstinctRetrieverOptions::default()
        },
    ))
}

fn ids(event: &ToolResultEvent) -> Option<Vec<&str>> {
    event
        .applied_instinct_ids
        .as_ref()
        .map(|ids| ids.iter().map(String::as_str).collect())
}

/// should include appliedInstinctIds in tool:result events when instincts are matched
#[test]
fn includes_the_applied_instinct_ids_in_events() {
    run(|| async {
        let fx = Fixture::new();
        let (mut options, events) = announcing(&fx, vec![fx.read.clone()]);
        options.instinct_retriever = Some(retriever(
            &fx,
            &[
                ("instinct_abc_123", "Read file", 0.95),
                ("instinct_def_456", "Read the file first", 0.85),
            ],
        ));
        let orch = Orchestrator::new(options).unwrap();
        script(&fx, "Plan: read the file.", read("tc1", "test.cs"));
        say(&orch, "ids1", "Read file").await;
        let events = events.0.borrow();
        assert_eq!(events.len(), 1);
        assert_eq!(
            ids(&events[0]),
            Some(vec!["instinct_abc_123", "instinct_def_456"])
        );
    });
}

/// should send empty array when no instincts are matched
#[test]
fn sends_an_empty_list_when_no_instincts_are_matched() {
    run(|| async {
        let events = one_read("ids2", false).await;
        assert_eq!(events.len(), 1);
        assert_eq!(ids(&events[0]), Some(Vec::new()));
    });
}

/// should capture appliedInstinctIds per-message (not shared across sessions)
///
/// The original's retriever answers by call count; here each message's words match one instinct.
#[test]
fn captures_the_applied_instinct_ids_per_message() {
    run(|| async {
        let fx = Fixture::new();
        let (mut options, events) = announcing(&fx, vec![fx.read.clone()]);
        let first = "Rename the lantern shader";
        let second = "Profile memory allocations tonight";
        options.instinct_retriever = Some(retriever(
            &fx,
            &[
                ("instinct_first", first, 0.9),
                ("instinct_second", second, 0.9),
            ],
        ));
        let orch = Orchestrator::new(options).unwrap();
        script(&fx, "Plan: read the file.", read("tc1", "test.cs"));
        say(&orch, "ids3a", first).await;
        script(&fx, "Plan: read the other file.", read("tc2", "other.cs"));
        say(&orch, "ids3b", second).await;
        let events = events.0.borrow();
        assert_eq!(events.len(), 2);
        assert_eq!(ids(&events[0]), Some(vec!["instinct_first"]));
        assert_eq!(ids(&events[1]), Some(vec!["instinct_second"]));
    });
}

// ── goal blocks ───────────────────────────────────────────────────────────

type Submitted = (String, String, String, TaskControlSubmitOptions);

#[derive(Default)]
struct Tasks(RefCell<Vec<Submitted>>);

impl TaskControl for Tasks {
    fn submit(
        &self,
        chat_id: String,
        channel_type: String,
        prompt: String,
        options: Option<TaskControlSubmitOptions>,
    ) -> Result<Task, AppError> {
        let options = options.unwrap_or_else(no_options);
        self.0.borrow_mut().push((
            chat_id.clone(),
            channel_type.clone(),
            prompt.clone(),
            options,
        ));
        Ok(Task {
            estimated_cost_usd: None,
            id: "task_abc123".to_owned(),
            chat_id,
            channel_type,
            conversation_id: None,
            monitor_scope: None,
            user_id: None,
            goal_root_id: None,
            agent_id: None,
            campaign_id: None,
            title: JsString::new(),
            status: TaskStatus::parse("pending").unwrap(),
            prompt: js(&prompt),
            result: None,
            verification: None,
            error: None,
            progress: Vec::new(),
            created_at: 0.0,
            updated_at: 0.0,
            cancel_reason: None,
            completed_at: None,
            parent_id: None,
            origin: None,
            trigger_name: None,
            workspace_policy: None,
            supervisor_mode: None,
            goal_tree: None,
            force_shared_planning: None,
            user_content: None,
            attachments: None,
            orchestrator: None,
        })
    }
    fn get_status(&self, _: String) -> Result<Option<Task>, AppError> {
        Ok(None)
    }
    fn list_active_tasks(&self, _: String) -> Result<Vec<Task>, AppError> {
        Ok(Vec::new())
    }
    fn list_all_active_tasks(&self) -> Result<Vec<Task>, AppError> {
        Ok(Vec::new())
    }
    fn fail(&self, _: String, _: String) -> Result<(), AppError> {
        Ok(())
    }
}

fn no_options() -> TaskControlSubmitOptions {
    TaskControlSubmitOptions {
        origin: None,
        trigger_name: None,
        workspace_policy: None,
        supervisor_mode: None,
        goal_tree: None,
        force_shared_planning: None,
        user_content: None,
        attachments: None,
        orchestrator: None,
        conversation_id: None,
        user_id: None,
        parent_id: None,
        goal_root_id: None,
        agent_id: None,
        campaign_id: None,
    }
}

fn goal_orch(fx: &Fixture) -> (Rc<Orchestrator>, Rc<Tasks>) {
    let orch = Orchestrator::new(unconfirmed(fx, vec![fx.read.clone()])).unwrap();
    let tasks = Rc::new(Tasks::default());
    orch.set_task_manager(tasks.clone());
    (orch, tasks)
}

fn goal_block(head: &str, minutes: u32, nodes: &str) -> String {
    format!(
        "{head}\n```goal\n{{\"isGoal\": true, \"estimatedMinutes\": {minutes}, \"nodes\": [{nodes}]}}\n```"
    )
}

/// submits goal via taskManager when LLM response contains valid goal block
#[test]
fn submits_a_goal_block_to_the_task_manager() {
    run(|| async {
        let fx = Fixture::new();
        let (orch, tasks) = goal_orch(&fx);
        fx.provider.once(says(&goal_block(
            "Plan:\n1. Set up database schema\n2. Create API endpoints\n3. Add authentication\n",
            5,
            r#"{"id": "s1", "task": "Set up database schema", "dependsOn": []}, {"id": "s2", "task": "Create API endpoints", "dependsOn": ["s1"]}, {"id": "s3", "task": "Add authentication", "dependsOn": ["s2"]}"#,
        )));
        say(
            &orch,
            "goal-detect-1",
            "Build a REST API with database and auth",
        )
        .await;
        let submitted = tasks.0.borrow();
        assert!(submitted.iter().any(|s| s.0 == "goal-detect-1"
            && s.1 == "cli"
            && s.2 == "Build a REST API with database and auth"
            && s.3.goal_tree.is_some()));
    });
}

/// continues normal PAOR when no goal block in response
#[test]
fn continues_the_loop_without_a_goal_block() {
    run(|| async {
        let fx = Fixture::new();
        let (orch, tasks) = goal_orch(&fx);
        fx.provider.always(says("Hello! How can I help you today?"));
        say(&orch, "goal-detect-2", "What is TypeScript?").await;
        assert!(tasks.0.borrow().is_empty());
        assert!(fx.channel.markdowns.borrow().contains(&(
            "goal-detect-2".to_owned(),
            "Hello! How can I help you today?".to_owned()
        )));
    });
}

/// sends acknowledgment message before submitting goal
#[test]
fn acknowledges_before_submitting_a_goal() {
    run(|| async {
        let fx = Fixture::new();
        let (orch, _) = goal_orch(&fx);
        fx.provider.once(says(&goal_block(
            "Plan with goal:",
            10,
            r#"{"id": "s1", "task": "Step one", "dependsOn": []}"#,
        )));
        say(&orch, "goal-detect-3", "Deploy the application").await;
        let markdowns = fx.channel.markdowns.borrow();
        let of_chat: Vec<&str> = markdowns
            .iter()
            .filter(|m| m.0 == "goal-detect-3")
            .map(|m| m.1.as_str())
            .collect();
        assert!(of_chat.iter().any(|m| m.contains("Deploy the application")));
        assert!(of_chat.iter().any(|m| m.contains("step")));
    });
}

/// returns immediately after goal submission (short-circuit)
#[test]
fn returns_after_submitting_a_goal() {
    run(|| async {
        let fx = Fixture::new();
        let (orch, tasks) = goal_orch(&fx);
        fx.provider.once(says(&goal_block(
            "Plan:",
            3,
            r#"{"id": "s1", "task": "Do stuff", "dependsOn": []}"#,
        )));
        say(&orch, "goal-detect-4", "Build something complex").await;
        assert_eq!(fx.provider.chat_count(), 1);
        assert_eq!(tasks.0.borrow().len(), 1);
    });
}

/// submits rich-input goal blocks to background without trusting a text-authored goal tree
#[test]
fn submits_rich_input_goals_without_a_text_authored_tree() {
    run(|| async {
        let fx = Fixture::new();
        let (orch, tasks) = goal_orch(&fx);
        fx.provider.vision.set(true);
        fx.provider.once(says(&goal_block(
            "Plan:",
            4,
            r#"{"id": "s1", "task": "Inspect screenshot", "dependsOn": []}"#,
        )));
        let prompt = "Inspect this screenshot and explain the layout bug";
        let mut incoming = message("goal-detect-rich-input", prompt);
        incoming.channel_type = ChannelType::Web;
        incoming.attachments = Some(vec![Attachment {
            r#type: AttachmentType::Image,
            name: "layout.png".to_owned().into(),
            url: None,
            mime_type: Some("image/png".to_owned()),
            data: Some(b"png-data".to_vec()),
            size: Some(8.0),
        }]);
        orch.handle_message(incoming).await.unwrap();

        let submitted = tasks.0.borrow();
        let (chat_id, channel, submitted_prompt, options) = &submitted[0];
        assert_eq!(chat_id, "goal-detect-rich-input");
        assert_eq!(channel, "web");
        assert_eq!(submitted_prompt, prompt);
        assert_eq!(options.force_shared_planning, Some(true));
        assert!(options.attachments.is_some());
        assert!(matches!(
            options.user_content,
            Some(TaskControlSubmitOptionsUserContent::Array(_))
        ));
        assert!(options.goal_tree.is_none());
        assert_eq!(fx.provider.chat_count(), 1);
        let rendered: Vec<String> = fx
            .channel
            .markdowns
            .borrow()
            .iter()
            .filter(|m| m.0 == "goal-detect-rich-input")
            .map(|m| m.1.clone())
            .collect();
        assert!(rendered.iter().any(|m| m.contains(prompt)));
        assert!(!rendered.iter().any(|m| m.contains("```goal")));
    });
}
