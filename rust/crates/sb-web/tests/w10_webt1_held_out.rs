//! The three scenarios of `w10_webt1_*_test.rs` with inputs chosen by someone else than the
//! porter, and a client that comes back to a full board. `rust/fixtures/sb-web/W10-WEBT1/held-out.json` holds the inputs and what the
//! original answered to each; `record-held-out.ts` beside it wrote both.

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;
#[path = "w10_webt1_support/relay.rs"]
mod relay;
mod w10_web3_server_support;

use std::cell::RefCell;
use std::rc::Rc;

use common::web::{Setup, TestPortal, Ws, close_socket, connect_profile, handshake, http};
use relay::Relay;
use sb_contracts::channels::channel_core_interface::{
    IChannelCore, IChannelReceiver, IChannelSender, IChannelStreaming,
};
use sb_contracts::channels::channel_interface::IChannelAdapter;
use sb_contracts::config::subsystem_config_types::{
    ComplexityThreshold, SupervisorConfig, VerificationMode,
};
use sb_contracts::core::event_bus::typed_event_bus;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::goals::types::{GoalNode, GoalNodes, GoalStatus, GoalTree};
use sb_contracts::supervisor::supervisor_types::{NodeResult, NodeStatus, SupervisorContext};
use sb_contracts::tasks::command_handler::ChatCaller;
use sb_contracts::tasks::orchestrator_contract::{IBackgroundExecutor, ProgressSink};
use sb_contracts::tasks::types::Task as WorkTask;
use sb_contracts::traits::NodeSupervisor;
use sb_contracts::{AppError, LocalFuture};
use sb_goals::goals::decompose::decomposer::DecomposeOptions;
use sb_goals::supervisor::supervisor_types::{CapabilityTag as Tag, Verdict, VerificationVerdict};
use sb_goals::tasks::checkpoint_replay::{CheckpointStore, ReplayStart};
use sb_js::JsString;
use sb_orchestrate::supervisor::capability_matcher::CapabilityMatcher;
use sb_orchestrate::supervisor::provider_assigner::{
    ProviderAssigner, ProviderDescriptor, registry_liveness,
};
use sb_orchestrate::supervisor::supervisor_brain::{
    SupervisorBrain, SupervisorBrainOptions, SupervisorDecomposer,
};
use sb_orchestrate::supervisor::supervisor_verification::NodeVerifier;
use sb_records::checkpoint_store::{Checkpoint, CheckpointStage};
use sb_records::tasks::chat_work_store::chat_work_store;
use sb_records::tasks::task_storage::TaskStorage;
use sb_rt::{AbortSignal, Task, date_now, start};
use sb_tasks::tasks::command_handler::{
    ChatInstanceStanding, ChatStandingSource, CommandBudget, CommandHandler, CommandHandlerDeps,
    CommandHandlerOptions, Resubmitted, ResumeOrchestrator, chat_channel_access_from_config,
    chat_instance_authority,
};
use sb_tasks::tasks::message_router::{MessageRouter, MessageRouterOptions};
use sb_tasks::tasks::task_manager::TaskManager;
use sb_web::channels::web::channel::{WebChannel, WebChannelOptions};
use sb_web::dashboard::monitor_bridge::MonitorBridge;
use serde_json::{Value, json};
use w10_web3_server_support::{Setup as DashboardSetup, no_identities};

const A: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const B: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";

fn held_out(scenario: &str) -> Vec<Value> {
    let cases: Value = serde_json::from_str(include_str!(
        "../../../fixtures/sb-web/W10-WEBT1/held-out.json"
    ))
    .unwrap();
    cases[scenario].as_array().unwrap().clone()
}

fn str_of(value: &Value) -> String {
    value.as_str().unwrap().to_owned()
}

fn strings(value: &Value) -> Vec<String> {
    value.as_array().unwrap().iter().map(str_of).collect()
}

/// The digits after `elapsed=`, as the recorder masks them.
fn mask_text(text: &str) -> String {
    let mut parts = text.split("elapsed=");
    let mut out = parts.next().unwrap().to_owned();
    for part in parts {
        let rest = part.trim_start_matches(|c: char| c.is_ascii_digit());
        out.push_str("elapsed=");
        match rest.strip_prefix("ms") {
            Some(rest) if rest.len() + 2 < part.len() => {
                out.push_str("<time>");
                out.push_str(rest);
            }
            _ => out.push_str(part),
        }
    }
    out
}

/// The recorder's mask.
fn mask(value: &Value) -> Value {
    fn under(value: &Value, key: &str) -> Value {
        match value {
            Value::Number(_) if key == "timestamp" || key.ends_with("At") => "<time>".into(),
            Value::String(text) => mask_text(text).into(),
            Value::Array(items) => items.iter().map(|v| under(v, "")).collect(),
            Value::Object(members) => Value::Object(
                members
                    .iter()
                    .map(|(k, v)| (k.clone(), under(v, k)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }
    under(value, "")
}

/// Compares numbers by value (`1` and `1.0` are one JavaScript number) and names the first
/// place that differs.
fn difference(rust: &Value, original: &Value, at: &str) -> Option<String> {
    match (rust, original) {
        (Value::Number(a), Value::Number(b)) if a.as_f64() == b.as_f64() => None,
        (Value::Array(a), Value::Array(b)) => a
            .iter()
            .zip(b)
            .enumerate()
            .find_map(|(i, (a, b))| difference(a, b, &format!("{at}[{i}]")))
            .or_else(|| {
                (a.len() != b.len()).then(|| format!("{at}: {} against {}", a.len(), b.len()))
            }),
        (Value::Object(a), Value::Object(b)) => a
            .iter()
            .find_map(|(k, v)| match b.get(k) {
                Some(w) => difference(v, w, &format!("{at}.{k}")),
                None => Some(format!("{at}.{k}: only here, {v}")),
            })
            .or_else(|| {
                b.iter()
                    .find(|(k, _)| !a.contains_key(*k))
                    .map(|(k, v)| format!("{at}.{k}: missing, {v}"))
            }),
        (a, b) if a == b => None,
        (a, b) => Some(format!("{at}: {a} against {b}")),
    }
}

/// Fails with every case that differs, not only the first.
fn all_equal(found: Vec<String>, seen: usize, expected: usize) {
    assert_eq!(seen, expected);
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// Waits for a state, long enough for a loaded machine.
async fn until(what: &str, done: impl Fn() -> bool) {
    let started = std::time::Instant::now();
    while !done() {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(60),
            "timed out waiting for {what}"
        );
        sb_rt::sleep(1.0).await;
    }
}

// ─── supervisor runs ─────────────────────────────────────────────────────────

struct Planned(GoalTree);

impl SupervisorDecomposer for Planned {
    fn should_decompose(&self, _: &JsString) -> bool {
        true
    }
    fn decompose_proactive(
        self: Rc<Self>,
        _: String,
        _: JsString,
        _: DecomposeOptions,
    ) -> Task<Result<GoalTree, AppError>> {
        let tree = self.0.clone();
        start(async move { Ok(tree) })
    }
}

fn tree(run: &Value) -> GoalTree {
    let now = date_now();
    let mut nodes = GoalNodes::new();
    for n in run["nodes"].as_array().unwrap() {
        let node = GoalNode {
            id: str_of(&n[0]).as_str().into(),
            parent_id: n[1].as_str().map(Into::into),
            task: str_of(&n[3]).as_str().into(),
            depends_on: strings(&n[4]).iter().map(|d| d.as_str().into()).collect(),
            depth: n[2].as_f64().unwrap(),
            status: GoalStatus::Pending,
            result: None,
            error: None,
            created_at: now,
            updated_at: now,
            started_at: None,
            completed_at: None,
            retry_count: None,
            redecomposition_count: None,
            review_status: None,
            review_iterations: None,
        };
        nodes.set(node.id.clone(), node);
    }
    let described = run["described"].as_str().or(run["request"].as_str());
    GoalTree {
        root_id: str_of(&run["nodes"][0][0]).as_str().into(),
        session_id: A.to_owned(),
        task_description: described.unwrap().into(),
        nodes,
        created_at: now,
        plan_summary: None,
    }
}

fn verifier(verdicts: Value) -> NodeVerifier {
    Rc::new(move |node, _| {
        let of = &verdicts[&node.node_id];
        let verdict = VerificationVerdict {
            verdict: match of[0].as_str().unwrap() {
                "approve" => Verdict::Approve,
                "flag_issues" => Verdict::FlagIssues,
                "reject" => Verdict::Reject,
                other => panic!("{other}"),
            },
            issues: Some(
                strings(&of[1])
                    .iter()
                    .map(|i| JsString::from(i.as_str()))
                    .collect(),
            ),
            verifier_provider: "gemini".to_owned(),
            independent: None,
            unanswered: None,
        };
        start(async move { Ok(verdict) })
    })
}

fn brain(run: &Value, bus: &WorkspaceBus) -> SupervisorBrain {
    let scores = vec![
        (Tag::Reasoning, 0.9),
        (Tag::Vision, 0.9),
        (Tag::CodeGen, 0.9),
        (Tag::ToolUse, 0.9),
        (Tag::LongContext, 0.9),
        (Tag::Speed, 0.5),
        (Tag::Cost, 0.4),
        (Tag::Quality, 0.9),
        (Tag::Creative, 0.8),
    ];
    let verdicts = run.get("verdicts").cloned();
    let brain = SupervisorBrain::new(SupervisorBrainOptions {
        config: SupervisorConfig {
            enabled: true,
            complexity_threshold: ComplexityThreshold::Complex,
            max_parallel_nodes: run["width"].as_f64().unwrap(),
            node_timeout_ms: 60_000.0,
            verification_mode: if verdicts.is_some() {
                VerificationMode::Always
            } else {
                VerificationMode::Disabled
            },
            verification_budget_pct: 100.0,
            triage_provider: "groq".to_owned(),
            max_failure_budget: run["failureBudget"].as_f64().unwrap(),
            diversity_cap: 0.6,
        },
        decomposer: Rc::new(Planned(tree(run))),
        capability_matcher: Rc::new(CapabilityMatcher::new(None)),
        provider_assigner: Rc::new(ProviderAssigner::new(
            strings(&run["providers"])
                .into_iter()
                .map(|name| ProviderDescriptor {
                    model: format!("{name}-model"),
                    name,
                    scores: scores.clone(),
                })
                .collect(),
            registry_liveness(None),
            None,
        )),
        event_emitter: Some(Rc::new(bus.clone())),
        verify_node: verdicts.map(verifier),
        goal_storage: None,
    });
    let outcomes = run["outcomes"].clone();
    brain.set_execute_node(Rc::new(move |node, _, _| {
        let of = &outcomes[&node.id];
        let output = str_of(&of[1]);
        let result = match of[0].as_str().unwrap() {
            "throw" => Err(AppError::new(output)),
            status => Ok(NodeResult {
                node_id: node.id.clone(),
                status: NodeStatus::parse(status).unwrap(),
                output: output.as_str().into(),
                blocked_reason: None,
                artifacts: Vec::new(),
                tool_results: Vec::new(),
                provider: node.assigned_provider.clone().unwrap(),
                model: node.assigned_model.clone().unwrap(),
                cost: 0.0,
                duration: 7.0,
                terminal_key: None,
                infrastructure_fault: None,
            }),
        };
        start(async move { result })
    }));
    brain
}

async fn supervised(run: &Value) -> Value {
    let portal = Rc::new(TestPortal::new(Setup::default()));
    let bus: WorkspaceBus = typed_event_bus();
    let sink = portal.clone();
    let monitor = MonitorBridge::new(
        bus.clone(),
        Rc::new(move |message: String| {
            sink.channel.broadcast_raw(&message);
            Ok(())
        }),
    );
    monitor.start();
    let alice = connect_profile(&portal.channel, portal.port, Some(A)).await;
    let bob = connect_profile(&portal.channel, portal.port, Some(B)).await;
    let from = (alice.ws.messages().len(), bob.ws.messages().len());

    let updates = Rc::new(RefCell::new(Vec::<String>::new()));
    let mut context = SupervisorContext::default();
    context.envelope.chat_id = "chat-1".to_owned();
    context.envelope.conversation_id = run["conversationId"].as_str().map(str::to_owned);
    let told = updates.clone();
    context.report_update = Some(Rc::new(move |markdown: JsString| {
        told.borrow_mut().push(markdown.to_string_lossy());
        None
    }));
    let result = brain(run, &bus)
        .execute(str_of(&run["request"]), context)
        .await
        .unwrap()
        .unwrap();
    alice.ws.sync().await;
    bob.ws.sync().await;

    let sent = |ws: &Ws, from: usize| mask(&Value::Array(ws.messages().split_off(from)));
    let live = (sent(&alice.ws, from.0), sent(&bob.ws, from.1));
    close_socket(&portal.channel, &alice.ws, &alice.chat_id).await;
    close_socket(&portal.channel, &bob.ws, &bob.chat_id).await;
    let mut replay = serde_json::Map::new();
    for (name, id) in [("alice", A), ("bob", B)] {
        let again = connect_profile(&portal.channel, portal.port, Some(id)).await;
        let frames = again.ws.messages().into_iter();
        let frames = frames.filter(|m| m["type"] != "connected").collect();
        replay.insert(name.to_owned(), mask(&Value::Array(frames)));
    }
    monitor.stop();
    portal.channel.disconnect().await.unwrap();
    let nodes: Vec<Value> = result
        .node_results
        .iter()
        .map(|n| {
            let output = mask_text(&n.output.to_string_lossy());
            json!([n.node_id, n.status.as_str(), output])
        })
        .collect();
    json!({
        "alice": live.0,
        "bob": live.1,
        "replay": replay,
        "updates": *updates.borrow(),
        "result": {
            "success": result.success,
            "partial": result.partial,
            "output": mask_text(&result.output.to_string_lossy()),
            "totalNodes": result.total_nodes,
            "succeeded": result.succeeded,
            "failed": result.failed,
            "blocked": result.blocked,
            "skipped": result.skipped,
            "nodes": nodes,
        },
    })
}

#[test]
fn a_supervisor_run_reaches_each_profile_as_in_the_original() {
    sb_rt::run(async {
        let (mut found, mut seen) = (Vec::new(), 0);
        for case in held_out("supervisor") {
            let name = str_of(&case["input"]["name"]);
            let rust = supervised(&case["input"]).await;
            found.extend(difference(&rust, &case["original"], &name));
            seen += 1;
        }
        all_equal(found, seen, 6);
    })
    .unwrap();
}

// ─── sentences about the budget ──────────────────────────────────────────────

struct Portal(WebChannel);

impl ChatStandingSource for Portal {
    fn instance_standing_of(&self, caller: &ChatCaller) -> Option<ChatInstanceStanding> {
        IChannelAdapter::instance_standing_of(&self.0, caller).map(|s| ChatInstanceStanding {
            facts: s.facts,
            role: s.role,
        })
    }
}

/// Keeps the prompt of what is submitted and runs nothing.
#[derive(Default)]
struct Submitted(RefCell<Vec<String>>);

impl IBackgroundExecutor for Submitted {
    fn enqueue(&self, task: WorkTask, _: AbortSignal, _: ProgressSink) -> Result<(), AppError> {
        self.0.borrow_mut().push(task.prompt.to_string_lossy());
        Ok(())
    }
    fn pause_conversation(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn resume_conversation(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn is_conversation_paused(&self, _: &str) -> Result<bool, AppError> {
        Ok(false)
    }
}

struct Budget {
    calls: RefCell<Vec<f64>>,
    error: Option<String>,
}

impl CommandBudget for Budget {
    fn set_interactive_token_budget(&self, tokens: f64) -> Result<(), AppError> {
        self.calls.borrow_mut().push(tokens);
        self.error
            .as_ref()
            .map_or(Ok(()), |e| Err(AppError::new(e.clone())))
    }
}

struct Checkpoints(CheckpointStage);

impl CheckpointStore for Checkpoints {
    fn load_latest(
        &self,
        chat_id: &JsString,
        _: Option<&JsString>,
    ) -> LocalFuture<'static, Result<Option<Checkpoint>, AppError>> {
        let checkpoint = Checkpoint::new(
            format!("task-of-{}", chat_id.to_string_lossy()),
            chat_id.clone(),
            1.0,
            self.0,
            "go",
            Vec::new(),
        );
        Box::pin(async move { Ok(Some(checkpoint)) })
    }
    fn clear(&self, _: &JsString) -> LocalFuture<'static, Result<(), AppError>> {
        Box::pin(async { Ok(()) })
    }
    fn clear_run(&self, _: &str) -> LocalFuture<'static, Result<(), AppError>> {
        Box::pin(async { Ok(()) })
    }
}

struct Orchestrator {
    replays: RefCell<Vec<(String, String, Option<String>)>>,
    answer: Value,
}

impl ResumeOrchestrator for Orchestrator {
    fn continue_from_checkpoint(
        self: Rc<Self>,
        chat_id: String,
        task_id: String,
        user_id: Option<String>,
    ) -> LocalFuture<'static, Result<ReplayStart, AppError>> {
        self.replays.borrow_mut().push((chat_id, task_id, user_id));
        let reason = self.answer["reason"].as_str().map(str::to_owned);
        let answer = match self.answer["status"].as_str() {
            None => ReplayStart::Resumed {
                carried: start(async { Ok(true) }),
            },
            Some("not_found") => ReplayStart::NotFound { reason },
            Some(_) => ReplayStart::Error { reason },
        };
        Box::pin(async move { Ok(answer) })
    }
    fn resubmit_blocked_task(
        self: Rc<Self>,
        _: String,
        _: Option<String>,
    ) -> LocalFuture<'static, Result<Resubmitted, AppError>> {
        panic!("no task is resubmitted")
    }
}

/// Type and text of every frame with a text.
fn said(ws: &Ws) -> Vec<Value> {
    ws.messages()
        .iter()
        .filter(|m| m["text"].is_string())
        .map(|m| json!({ "type": m["type"], "text": m["text"] }))
        .collect()
}

async fn sentence(input: &Value, original: &Value) -> Value {
    let portal = TestPortal::new(Setup::default());
    let channel = portal.channel.clone();
    let mut sockets: Vec<(String, Ws, String)> = Vec::new();
    for who in strings(&input["identified"]) {
        let id = if who == "owner" { A } else { B };
        let session = connect_profile(&channel, portal.port, Some(id)).await;
        sockets.push((who, session.ws, session.chat_id));
    }
    let speaker = str_of(&input["speaker"]);
    if speaker == "stranger" {
        let ws = Ws::open(portal.port).await;
        ws.sync().await;
        let chat_id = str_of(&ws.of_type("connected").last().unwrap()["chatId"]);
        sockets.push((speaker.clone(), ws, chat_id));
    }

    let dir = common::TempDir::new("strada-webt1-held-out-");
    let db = sb_sqlite::Db::spawn().unwrap();
    let storage = Rc::new(TaskStorage::new(db.clone(), dir.join("tasks.db")));
    storage.initialize().unwrap();
    let submitted = Rc::new(Submitted::default());
    let tasks = TaskManager::new(storage, submitted.clone(), None);
    let chat_work = {
        let db = db.clone();
        Rc::new(move || chat_work_store(&db).map_err(|e| AppError::new(e.to_string())))
    };
    let budget = Rc::new(Budget {
        calls: RefCell::default(),
        error: input["budgetError"].as_str().map(str::to_owned),
    });
    let orchestrator = Rc::new(Orchestrator {
        replays: RefCell::default(),
        answer: input["replay"].clone(),
    });
    let config = sb_config::config::config::load_config(Some(&sb_log::runtime_paths::Env::from([
        (
            "ANTHROPIC_API_KEY".to_owned(),
            ["sk-", "ant-invented-key"].concat(),
        ),
        ("UNITY_PROJECT_PATH".to_owned(), dir.path()),
    ])))
    .unwrap();
    let handler = CommandHandler::new(CommandHandlerDeps {
        task_manager: tasks.clone(),
        channel: Rc::new(channel.clone()),
        provider_manager: None,
        dm_policy: None,
        user_profile_store: None,
        soul_loader: None,
        runtime_artifact_manager: None,
        project_scope_fingerprint: None,
        heartbeat_loop: None,
        chat_work: chat_work.clone(),
        options: CommandHandlerOptions {
            instance_authority: Some(chat_instance_authority(
                chat_channel_access_from_config(&config),
                Some(Rc::new(Portal(channel.clone()))),
            )),
            ..CommandHandlerOptions::default()
        },
    });
    handler.set_unified_budget_manager(budget.clone());
    handler.set_task_checkpoint_store(Rc::new(Checkpoints(
        match input["stage"].as_str().unwrap() {
            "budget_exceeded" => CheckpointStage::BudgetExceeded,
            "provider_failed" => CheckpointStage::ProviderFailed,
            other => panic!("{other}"),
        },
    )));
    handler.set_orchestrator(orchestrator.clone());
    let router = MessageRouter::new(
        tasks,
        handler,
        Some(Rc::new(channel.clone())),
        &[],
        MessageRouterOptions {
            burst_window_ms: 5.0,
            max_burst_messages: 4.0,
            metrics: None,
        },
        chat_work,
    );
    let routed = router.clone();
    channel.on_message(Rc::new(move |msg| {
        let run = start(routed.clone().route(msg));
        Box::pin(async move { run.await })
    }));

    let ws = &sockets.iter().find(|(who, ..)| *who == speaker).unwrap().1;
    ws.send(&json!({ "type": "message", "text": input["text"] }));
    let expected = |list: &Value| list.as_array().unwrap().len();
    let (frames, replays, prompts) = (
        expected(&original["said"][&speaker]),
        expected(&original["replays"]),
        expected(&original["submitted"]),
    );
    until(input["name"].as_str().unwrap(), || {
        said(ws).len() >= frames
            && orchestrator.replays.borrow().len() >= replays
            && submitted.0.borrow().len() >= prompts
    })
    .await;
    // All the original does has been seen; this only gives anything more a chance to show.
    sb_rt::sleep(50.0).await;
    let named = |text: &str| {
        sockets
            .iter()
            .fold(text.to_owned(), |t, (who, _, chat_id)| {
                t.replace(chat_id, &format!("<{who}-chat>"))
            })
    };
    let mut all = serde_json::Map::new();
    for (who, ws, _) in &sockets {
        ws.sync().await;
        let said: Vec<Value> = said(ws)
            .iter()
            .map(|m| json!({ "type": m["type"], "text": named(m["text"].as_str().unwrap()) }))
            .collect();
        all.insert(who.clone(), said.into());
    }
    let replays: Vec<Value> = orchestrator
        .replays
        .borrow()
        .iter()
        .map(|(chat, task, user)| json!([named(chat), named(task), user.as_deref().map(named)]))
        .collect();
    let result = json!({
        "said": all,
        "budgetCalls": *budget.calls.borrow(),
        "replays": replays,
        "submitted": *submitted.0.borrow(),
    });
    router.dispose();
    channel.disconnect().await.unwrap();
    result
}

#[test]
fn a_sentence_about_the_budget_is_answered_as_in_the_original() {
    sb_rt::run(async {
        let (mut found, mut seen) = (Vec::new(), 0);
        for case in held_out("budget") {
            let name = str_of(&case["input"]["name"]);
            let rust = sentence(&case["input"], &case["original"]).await;
            found.extend(difference(&rust, &case["original"], &name));
            seen += 1;
        }
        all_equal(found, seen, 21);
    })
    .unwrap();
}

// ─── a client that comes back ────────────────────────────────────────────────

#[test]
fn a_client_that_comes_back_gets_its_board_then_what_it_missed() {
    sb_rt::run(async {
        let case = held_out("back").remove(0);
        let input = &case["input"];
        let portal = TestPortal::new(Setup::default());
        let channel = &portal.channel;
        let first = connect_profile(channel, portal.port, Some(A)).await;
        let mut back = first.connected.clone();
        back["type"] = "reconnect".into();
        let cast = |frame: Value| channel.broadcast_raw(&frame.to_string());
        cast(json!({
            "type": "monitor:dag_init", "origin": A,
            "payload": { "rootId": "r", "nodes": [{ "id": "n" }], "edges": [] },
        }));
        for i in 0..input["incremental"].as_u64().unwrap() {
            cast(json!({
                "type": "monitor:task_update", "origin": A,
                "payload": { "rootId": "r", "nodeId": format!("n{i}") },
            }));
        }
        let chat = first.chat_id.as_str();
        close_socket(channel, &first.ws, chat).await;
        let text = |value: &Value| JsString::from(value.as_str().unwrap());
        channel
            .send_text(chat, &text(&input["text"]))
            .await
            .unwrap();
        let stream = channel.start_streaming_message(chat).await.unwrap();
        let stream = stream.unwrap();
        channel
            .update_streaming_message(chat, &stream, &text(&input["stream"][0]))
            .await
            .unwrap();
        let again = Ws::open(portal.port).await;
        handshake(&again, &back).await;
        channel
            .update_streaming_message(chat, &stream, &text(&input["stream"][1]))
            .await
            .unwrap();
        again.sync().await;
        let frames: Vec<Value> = again
            .messages()
            .into_iter()
            .map(|mut m| {
                if m["type"] == "connected" {
                    return json!({ "type": "connected", "same": m["chatId"] == chat });
                }
                for (key, shown) in [("streamId", "<stream>"), ("messageId", "<id>")] {
                    if m[key].is_string() {
                        m[key] = shown.into();
                    }
                }
                m
            })
            .collect();
        let found = difference(&frames.into(), &case["original"], "back");
        assert_eq!(found, None);
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

// ─── the portal in front of the dashboard ────────────────────────────────────

/// What the HTTP library writes for itself.
const FRAMING: [&str; 5] = [
    "date",
    "connection",
    "keep-alive",
    "transfer-encoding",
    "content-length",
];

#[test]
fn a_request_through_the_portal_is_answered_as_in_the_original() {
    sb_rt::run(async {
        no_identities();
        let relay = Relay::start();
        let (channel, _dir) = Setup {
            port: 0.0,
            dashboard_port: f64::from(relay.port()),
            options: WebChannelOptions {
                bind_host: Some("127.0.0.1".to_owned()),
                allowed_hosts: Some(Vec::new()),
                trusted_origins: Some(vec![
                    "http://localhost:5173".to_owned(),
                    "https://portal.example".to_owned(),
                ]),
                ..Default::default()
            },
            ..Default::default()
        }
        .build();
        channel.connect().await.unwrap();
        let portal = channel.bound_port();
        let server = DashboardSetup {
            trusted_browser_ports: vec![f64::from(portal)],
            bind_host: Some("127.0.0.1".to_owned()),
            allowed_hosts: Some(Vec::new()),
            ..Default::default()
        }
        .build();
        let dashboard = server.listen().await;
        relay.point_at(dashboard);
        let owner = channel.test_identity_store().issue(Some(A)).unwrap();
        let guest = channel.test_identity_store().issue(Some(B)).unwrap();
        // The portal knows the dashboard under the relay's port.
        let values = [
            ("<portal>", portal.to_string()),
            ("<dashboard>", relay.port().to_string()),
            ("<owner-id>", owner.profile_id),
            ("<owner-token>", owner.profile_token),
            ("<guest-id>", guest.profile_id),
            ("<guest-token>", guest.profile_token),
        ];

        let (mut found, mut seen) = (Vec::new(), 0);
        for case in held_out("proxy") {
            let input = &case["input"];
            let name = str_of(&input["name"]);
            let headers: Vec<(String, String)> = input["headers"]
                .as_array()
                .unwrap()
                .iter()
                .map(|h| {
                    let filled = values
                        .iter()
                        .fold(str_of(&h[1]), |t, (name, value)| t.replace(name, value));
                    (str_of(&h[0]), filled)
                })
                .collect();
            let headers: Vec<(&str, &str)> = headers
                .iter()
                .map(|(n, v)| (n.as_str(), v.as_str()))
                .collect();
            let body = match &input["body"] {
                Value::Number(n) => "a".repeat(usize::try_from(n.as_u64().unwrap()).unwrap()),
                body => body.as_str().unwrap_or_default().to_owned(),
            };
            let reply = http(
                if input["to"] == "dashboard" {
                    dashboard
                } else {
                    portal
                },
                input["method"].as_str().unwrap(),
                input["path"].as_str().unwrap(),
                &headers,
                body.as_bytes(),
            )
            .await;
            let mut got: Vec<(String, String)> = reply
                .headers
                .iter()
                .map(|(n, v)| (n.to_ascii_lowercase(), v.trim().to_owned()))
                .filter(|(n, _)| !FRAMING.contains(&n.as_str()))
                .collect();
            got.sort_by(|a, b| a.0.cmp(&b.0));
            let rust = json!({ "status": reply.status, "headers": got, "body": reply.text() });
            found.extend(difference(&rust, &case["original"], &name));
            seen += 1;
        }
        channel.disconnect().await.unwrap();
        server.stop().await;
        sb_security::channels::web::instance_authorization::set_instance_identity_store(None);
        all_equal(found, seen, 73);
    })
    .unwrap();
}
