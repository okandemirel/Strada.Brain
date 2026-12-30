//! `orchestrator-conversation-contract.test.ts` and `goal-tree-settles.test.ts`: whole runs
//! through the engine port, with the run's own session looked at behind it.

#![allow(clippy::unwrap_used, clippy::large_futures)]

mod ag2_turns_support;

use std::rc::Rc;

use ag2_turns_support::*;
use sb_agent::agents::orchestrator::{
    EngineShell, Orchestrator, OrchestratorChannel, OrchestratorOptions,
};
use sb_contracts::AppError;
use sb_contracts::agent_core::events::agent_event::ProgressInput;
use sb_contracts::agents::agent_state::AgentState;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelInteractive, IChannelSender, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::Channel;
use sb_engine::agent_core::engine::port::{RunContextProbe, create_observed_agent_core_port};
use sb_engine::agent_core::runner::agent_runner::{AgentRunResult, AgentRunner, IOStrategy};
use sb_engine::agent_core::runner::runner_factory::{AgentCoreHooks, AgentCorePort};
use sb_engine::agent_core::runner::v2_agent_runner::{V2AgentRunner, V2RunnerDeps};
use sb_goals::goals::decompose::decomposer::DecomposerSettings;
use sb_goals::goals::goal_decomposer::GoalDecomposer;
use sb_goals::goals::goal_storage::GoalStorage;
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_kernel::agent_core::control::control_plane::{ControlPlaneDeps, create_control_plane};
use sb_kernel::agent_core::runner::agent_runner::{AgentRunRequest, RunnerMode};
use sb_log::runtime_paths::Env;
use sb_replay::TempDir;
use sb_rt::{AbortController, AbortSignal, Thrown};
use sb_session::agents::message::Message;
use sb_session::agents::orchestrator_session_manager::SessionRef;

const REPAIRED: &str =
    "Conversation repaired before the provider call (tool pairing / empty turn / head)";
const TOO_LONG: &str = "Bad Request: message is too long";

/// The channel of a test: it keeps what it was sent, and may refuse to ask.
struct Asking {
    sent: Rc<Chan>,
    refuses: bool,
    asked: Rc<std::cell::Cell<u32>>,
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Asking {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.sent.send_text(chat_id, text).await
    }
    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.sent.send_markdown(chat_id, markdown, options).await
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelInteractive for Asking {
    async fn request_confirmation(&self, _: ConfirmationRequest) -> Result<JsString, AppError> {
        self.asked.set(self.asked.get() + 1);
        if self.refuses {
            Err(AppError::new(TOO_LONG))
        } else {
            Ok(js("Yes"))
        }
    }
}

impl Channel for Asking {
    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        Some(self)
    }
}

struct Io {
    mode: RunnerMode,
    signal: AbortSignal,
}

impl IOStrategy for Io {
    fn mode(&self) -> RunnerMode {
        self.mode
    }
    fn on_event(&self, _: ProgressInput) -> Result<(), Thrown> {
        Ok(())
    }
    fn deliver_final(&self, _: &JsString, _: &AgentState) -> Result<(), Thrown> {
        Ok(())
    }
    fn external_signal(&self) -> AbortSignal {
        self.signal.clone()
    }
}

/// The port, the control plane and the runner of one orchestrator.
struct Harness {
    model: Rc<Model>,
    channel: Rc<Chan>,
    orch: Rc<Orchestrator>,
    runner: V2AgentRunner,
    probe: RunContextProbe,
    asked: Rc<std::cell::Cell<u32>>,
    _project: TempDir,
}

fn harness(
    model: Rc<Model>,
    tools: Vec<Rc<dyn ITool>>,
    refuses: bool,
    change: impl FnOnce(&mut OrchestratorOptions),
) -> Harness {
    let project = TempDir::new().unwrap();
    let channel: Rc<Chan> = Rc::default();
    let asked: Rc<std::cell::Cell<u32>> = Rc::default();
    let asking: Rc<dyn OrchestratorChannel> = Rc::new(Asking {
        sent: channel.clone(),
        refuses,
        asked: asked.clone(),
    });
    let mut opts = options(&model, tools, &channel, &project.path());
    opts.channel = asking;
    change(&mut opts);
    let orch = Orchestrator::new(opts).unwrap();
    let shell = EngineShell(orch.clone());
    let (built, probe) =
        create_observed_agent_core_port(Rc::new(EngineShell(orch.clone()))).unwrap();
    let AgentCorePort {
        port,
        gateway,
        seed,
        create_health_core,
    } = built;
    let clock = shell.get_agent_core_clock().unwrap();
    let control_plane = create_control_plane(ControlPlaneDeps {
        clock: clock.clone(),
        seed,
        create_health_core,
        learning: None,
        ring_capacity: None,
    });
    let runner = V2AgentRunner::new(V2RunnerDeps {
        control_plane,
        gateway,
        port,
        clock,
    });
    Harness {
        model,
        channel,
        orch,
        runner,
        probe,
        asked,
        _project: project,
    }
}

impl Harness {
    async fn run(
        &self,
        mode: RunnerMode,
        change: impl FnOnce(&mut AgentRunRequest),
    ) -> Result<AgentRunResult, AppError> {
        let mut request = request("do the thing", "chat-1");
        request.channel_type = "web".to_owned();
        change(&mut request);
        let io = Rc::new(Io {
            mode,
            signal: AbortController::new().signal().clone(),
        });
        self.runner.run(request, io).await
    }

    fn run_session(&self) -> SessionRef {
        (self.probe)().unwrap().session.clone()
    }

    fn session(&self) -> SessionRef {
        self.orch
            .session_manager_for_tests()
            .get_or_create_session("chat-1")
            .unwrap()
    }
}

fn held(session: &SessionRef) -> Vec<Value> {
    session
        .borrow()
        .messages
        .iter()
        .map(|m| Value::Object((**m).clone()))
        .collect()
}

fn of<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.get(key)
}

fn text_of(value: &Value, key: &str) -> String {
    of(value, key)
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

fn calls_of(message: &Value) -> Vec<String> {
    of(message, "tool_calls")
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .map(|call| text_of(call, "id"))
        .collect()
}

fn everything(messages: &[Value]) -> String {
    messages
        .iter()
        .map(|m| json::stringify(m).unwrap())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every assistant `tool_use` is answered, first thing, by the next user message.
fn expect_paired(messages: &[Value]) {
    for (i, message) in messages.iter().enumerate() {
        let calls = calls_of(message);
        if text_of(message, "role") != "assistant" || calls.is_empty() {
            continue;
        }
        let next = messages.get(i + 1);
        assert_eq!(
            next.map(|n| text_of(n, "role")).as_deref(),
            Some("user"),
            "tool_use at {i} not followed by a user turn:\n{}",
            everything(messages)
        );
        let blocks = next
            .and_then(|n| of(n, "content"))
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("answered by plain text:\n{}", everything(messages)));
        let leading: Vec<String> = blocks
            .iter()
            .take(calls.len())
            .map(|b| {
                if text_of(b, "type") == "tool_result" {
                    text_of(b, "tool_use_id")
                } else {
                    format!("<{}>", text_of(b, "type"))
                }
            })
            .collect();
        assert_eq!(
            leading, calls,
            "tool_result blocks must lead the answer to {i}"
        );
    }
}

fn expect_paired_sent(model: &Model) {
    assert!(model.calls() > 0);
    for asked in model.asked.borrow().iter() {
        let body: Vec<Value> = asked
            .messages
            .iter()
            .map(|m| json::parse(&json_of(m)).unwrap())
            .collect();
        expect_paired(&body);
    }
}

fn model(
    replies: Vec<sb_contracts::agents::providers::provider_core_interface::ProviderResponse>,
    after: &str,
) -> Rc<Model> {
    Model::new(queued(replies, Some(text_reply(after))))
}

fn reader() -> Vec<Rc<dyn ITool>> {
    vec![Mock::new("file_read")]
}

mod conversation_contract {
    use super::*;

    #[test]
    fn background_worker_and_node_runs_return_the_answer_never_send_it_and_record_it_once() {
        run(async {
            for mode in [
                RunnerMode::Worker,
                RunnerMode::Background,
                RunnerMode::SupervisorNode,
            ] {
                let h = harness(
                    model(
                        vec![text_reply("plan"), text_reply("the real worker answer")],
                        "ok",
                    ),
                    reader(),
                    false,
                    |_| {},
                );
                let result = h.run(mode, |_| {}).await.unwrap();
                assert!(
                    result
                        .final_text
                        .to_string_lossy()
                        .contains("the real worker answer"),
                    "{mode:?}"
                );
                assert!(h.channel.markdown.borrow().is_empty(), "{mode:?}");
                assert!(h.channel.text.borrow().is_empty(), "{mode:?}");
                let messages = held(&h.run_session());
                let answers = messages
                    .iter()
                    .filter(|m| {
                        text_of(m, "role") == "assistant"
                            && text_of(m, "content").contains("the real worker answer")
                    })
                    .count();
                assert_eq!(answers, 1, "{mode:?}\n{}", everything(&messages));
                h.orch.dispose().await;
            }
        });
    }

    #[test]
    fn a_background_loop_recovery_stop_is_still_recorded() {
        run(async {
            let h = harness(model(Vec::new(), ""), reader(), false, |_| {});
            let result = h.run(RunnerMode::Worker, |_| {}).await.unwrap();
            assert!(h.channel.markdown.borrow().is_empty());
            assert!(!result.final_text.is_empty());
            h.orch.dispose().await;
        });
    }

    #[test]
    fn interactive_still_renders_the_answer_to_the_chat_once() {
        run(async {
            let h = harness(
                model(
                    vec![text_reply("plan"), text_reply("final visible answer")],
                    "ok",
                ),
                reader(),
                false,
                |_| {},
            );
            h.run(RunnerMode::Interactive, |_| {}).await.unwrap();
            let sent = h
                .channel
                .markdown
                .borrow()
                .iter()
                .filter(|(_, text)| text.contains("final visible answer"))
                .count();
            assert_eq!(sent, 1);
            h.orch.dispose().await;
        });
    }

    #[test]
    fn a_gate_that_throws_while_running_a_tool_still_leaves_a_tool_result_for_the_call() {
        run(async {
            let mut plan = Object::new();
            plan.insert(
                "summary",
                Value::from("Refactor the player controller module"),
            );
            plan.insert(
                "steps",
                Value::Array(vec![
                    Value::from("Inspect PlayerController.cs file"),
                    Value::from("Implement the refactor changes"),
                ]),
            );
            let show = calls_reply("", vec![call("sp1", "show_plan", Value::Object(plan))]);
            let h = harness(model(vec![show], "ok"), reader(), true, |_| {});
            let session = h.session();
            let asked = "Show me your plan first before you change anything: refactor the player controller";
            h.orch
                .session_manager_for_tests()
                .append_visible_user_message(&session, asked);
            let held_session = session.clone();
            let _ = h
                .run(RunnerMode::Interactive, |r| {
                    r.prompt = js(asked);
                    r.interactive_session = Some(Rc::new(held_session));
                })
                .await;

            assert!(h.asked.get() > 0, "the channel was never asked");
            let messages = held(&session);
            let answered = messages.iter().any(|m| {
                of(m, "content")
                    .and_then(Value::as_array)
                    .unwrap_or_default()
                    .iter()
                    .any(|b| {
                        text_of(b, "type") == "tool_result" && text_of(b, "tool_use_id") == "sp1"
                    })
            });
            assert!(answered, "{}", everything(&messages));
            expect_paired(&messages);
            h.orch.dispose().await;
        });
    }

    #[test]
    fn the_read_only_stall_gate_rides_after_the_tool_results() {
        run(async {
            let mut replies = vec![text_reply("plan")];
            for i in 1..=10 {
                replies.push(calls_reply(
                    "",
                    vec![call(
                        &format!("r{i}"),
                        "file_read",
                        object(&[("path", "Assets/Same.cs")]),
                    )],
                ));
            }
            let h = harness(model(replies, "done reading"), reader(), false, |_| {});
            let repaired = logged(REPAIRED).len();
            h.run(RunnerMode::Worker, |_| {}).await.unwrap();
            // The turn is written in order: the repair before a call would hide one that is not.
            assert_eq!(logged(REPAIRED).len(), repaired);

            let messages = held(&h.run_session());
            assert!(
                everything(&messages).contains("READ-ONLY"),
                "the stall gate must fire for this test to mean anything"
            );
            expect_paired(&messages);
            expect_paired_sent(&h.model);
            h.orch.dispose().await;
        });
    }

    #[test]
    fn a_session_poisoned_by_an_earlier_turn_is_repaired_before_the_next_provider_call() {
        run(async {
            let h = harness(model(Vec::new(), "answer"), reader(), false, |_| {});
            let session = h.session();
            for message in [
                r#"{"role":"user","content":"show me the plan"}"#,
                r#"{"role":"assistant","content":"","tool_calls":[{"id":"old-1","name":"show_plan","input":{}}]}"#,
                r#"{"role":"assistant","content":"Something went wrong."}"#,
            ] {
                let parsed = json::parse(message).unwrap();
                let object = parsed.as_object().unwrap().clone();
                session.borrow_mut().messages.push(Message::new(object));
            }
            h.orch
                .session_manager_for_tests()
                .append_visible_user_message(&session, "try again please");
            let held_session = session.clone();
            h.run(RunnerMode::Interactive, |r| {
                r.prompt = js("try again please");
                r.interactive_session = Some(Rc::new(held_session));
            })
            .await
            .unwrap();

            expect_paired_sent(&h.model);
            expect_paired(&held(&session));
            h.orch.dispose().await;
        });
    }
}

mod goal_tree_settles {
    use super::*;

    #[test]
    fn settles_the_tree_as_completed_when_the_run_ends_cleanly_so_prune_can_reclaim_it() {
        run(async {
            let dir = TempDir::new().unwrap();
            let db = sb_sqlite::Db::spawn().unwrap();
            let mut storage = GoalStorage::new(db, format!("{}/goals.db", dir.path()));
            storage.initialize().unwrap();
            let storage = Rc::new(storage);

            let planner = model(
                Vec::new(),
                r#"{"nodes":[{"id":"s1","task":"Wire the input","dependsOn":[],"needsFurtherDecomposition":false}]}"#,
            );
            let decomposer = GoalDecomposer::new(
                Some(planner.clone()),
                health(),
                Rc::new(Env::from([("STRADA_HOME".to_owned(), dir.path())])),
                DecomposerSettings {
                    max_depth: 3.0,
                    outage_backoff_ms: vec![0.0],
                    streaming_enabled: Some(false),
                },
            );
            let h = harness(
                model(vec![text_reply("here is the plan")], "done"),
                Vec::new(),
                false,
                |o| o.goal_decomposer = Some(decomposer),
            );
            h.orch.set_goal_storage(storage.clone());

            h.run(RunnerMode::Worker, |r| {
                r.prompt = js(
                    "Build the board module with its config, DI installer, systems and \
                               the input wiring for the first playable level.",
                );
            })
            .await
            .unwrap();

            assert_eq!(planner.calls(), 1, "the run did not decompose a tree");
            assert!(
                storage.get_interrupted_trees().unwrap().is_empty(),
                "the tree is still 'executing' after the run ended"
            );
            assert_eq!(storage.prune_old_trees(Some(0.0)).unwrap(), 1);
            h.orch.dispose().await;
        });
    }
}
