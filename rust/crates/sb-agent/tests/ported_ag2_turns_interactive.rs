//! `orchestrator-interactive-v2.phase3.test.ts`: interactive turns through `handle_message`.

#![allow(clippy::unwrap_used, clippy::large_futures)]

mod ag2_turns_support;

use std::cell::RefCell;
use std::rc::Rc;

use ag2_turns_support::*;
use sb_agent::agents::orchestrator::{Orchestrator, OrchestratorOptions};
use sb_config::config::config_types::defaults::DEFAULT_TASK_CONFIG;
use sb_contracts::AppError;
use sb_contracts::agent_core::events::agent_event::{
    AgentEvent, AgentEventBase, EmittableEvent, HeartbeatSource,
};
use sb_contracts::agents::agent_state::AgentPhase;
use sb_contracts::agents::providers::provider_core_interface::{ProviderResponse, TokenUsage};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_messages_interface::ChannelType;
use sb_contracts::goals::types::GoalTree;
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_contracts::traits::{MonitorSink, TaskControl, TaskControlSubmitOptions};
use sb_js::JsString;
use sb_replay::TempDir;
use sb_rt::agent_core::control::clock::FakeClock;

const ANSWER: &str = "Here is the answer.";
/// Longer than the task-inactivity ceiling.
const SILENT_PER_CALL_MS: f64 = 31_000_000.0;

fn reply(text: &str, output_tokens: f64) -> ProviderResponse {
    let mut response = text_reply(text);
    response.usage = Some(TokenUsage {
        input_tokens: 10.0,
        output_tokens,
        total_tokens: 10.0 + output_tokens,
        ..Default::default()
    });
    response
}

fn answer_model() -> Rc<Model> {
    Model::new(always(reply(ANSWER, 20.0)))
}

/// A silent call: the clock passes the inactivity ceiling, then the call throws.
fn silent_model(clock: &FakeClock) -> Rc<Model> {
    let clock = clock.clone();
    Model::new(Box::new(move |_| {
        clock.advance(SILENT_PER_CALL_MS);
        Some(Err(AppError::new("provider stalled (silent timeout)")))
    }))
}

fn plan_model() -> Rc<Model> {
    let mut n = 0;
    Model::new(Box::new(move |_| {
        n += 1;
        let text = if n == 1 {
            "## Plan\n1. First, read the files\n2. Then apply the change"
        } else {
            ANSWER
        };
        Some(Ok(reply(text, 20.0)))
    }))
}

fn goal_model(extra: &str) -> Rc<Model> {
    let goal = "```goal\n{\"isGoal\": true, \"estimatedMinutes\": 5, \"nodes\": [{\"id\": \"a\", \"task\": \"do the thing\", \"dependsOn\": []}]}\n```";
    Model::new(always(reply(&format!("{extra}{goal}"), 20.0)))
}

struct Turn {
    orch: Rc<Orchestrator>,
    channel: Rc<Chan>,
    model: Rc<Model>,
    _project: TempDir,
}

/// `makeOrchestrator`: no streaming, a fake clock.
fn turn(
    model: Rc<Model>,
    tools: Vec<Rc<dyn ITool>>,
    change: impl FnOnce(&mut OrchestratorOptions),
) -> Turn {
    let channel: Rc<Chan> = Rc::default();
    let project = TempDir::new().unwrap();
    let mut opts = options(&model, tools, &channel, &project.path());
    opts.streaming_enabled = Some(false);
    opts.agent_core_clock = Some(Rc::new(FakeClock::default()));
    change(&mut opts);
    Turn {
        orch: Orchestrator::new(opts).unwrap(),
        channel,
        model,
        _project: project,
    }
}

fn renders(t: &Turn, chat: &str) -> usize {
    t.channel
        .to(chat)
        .iter()
        .filter(|m| m.contains(ANSWER))
        .count()
}

fn rendered(t: &Turn, chat: &str, text: &str) -> bool {
    t.channel.to(chat).iter().any(|m| m.contains(text))
}

fn parked(t: &Turn, chat: &str) -> bool {
    t.orch
        .session_manager_for_tests()
        .get_pending_plan_review_visible_text(chat)
        .is_some_and(|text| !text.is_empty())
}

#[test]
fn flag_on_the_answer_is_rendered_to_the_channel_exactly_once() {
    run(async {
        let t = turn(answer_model(), Vec::new(), |_| {});
        say(&t.orch, "v2-int-1", "u1", "What is the answer?").await;
        assert_eq!(renders(&t, "v2-int-1"), 1);
    });
}

/// The port takes no flag set (`getAgentCoreFlagSet` is not ported): what a deprecated id
/// aliased to is the only driver there is.
#[test]
fn a_deprecated_revert_flag_id_still_renders_exactly_once() {
    run(async {
        let t = turn(answer_model(), Vec::new(), |_| {});
        say(&t.orch, "v1-int-1", "u1", "What is the answer?").await;
        assert_eq!(renders(&t, "v1-int-1"), 1);
    });
}

#[test]
fn persist_terminal_snapshots_the_execution_journal_onto_the_session() {
    run(async {
        let t = turn(answer_model(), Vec::new(), |_| {});
        say(&t.orch, "v2-journal-1", "u1", "What is the answer?").await;
        let session = t
            .orch
            .session_manager_for_tests()
            .get_or_create_session("v2-journal-1")
            .unwrap();
        assert!(session.borrow().last_journal_snapshot.is_some());
    });
}

fn silent_turn() -> Turn {
    let clock = FakeClock::default();
    let held = clock.clone();
    turn(silent_model(&clock), Vec::new(), move |o| {
        o.agent_core_clock = Some(Rc::new(held));
        o.stream_initial_timeout_ms = Some(10_000_000.0);
        o.stream_stall_timeout_ms = Some(1000.0);
    })
}

#[test]
fn a_provider_hard_stop_renders_the_localized_abort_resilience_message() {
    run(async {
        let t = silent_turn();
        say(&t.orch, "v2-res-1", "u1", "go").await;
        assert!(rendered(&t, "v2-res-1", "Unable to complete this task"));
    });
}

/// How each episode was ended.
#[derive(Default)]
struct Ends(RefCell<Vec<(String, bool)>>);

impl MonitorSink for Ends {
    fn request_start(
        &self,
        _: String,
        _: sb_js::JsString,
        _: Option<String>,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn join_episode(
        &self,
        _: String,
        _: sb_js::JsString,
        _: Option<String>,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn goal_decomposed(&self, _: String, _: GoalTree, _: Option<String>) -> Result<(), AppError> {
        Ok(())
    }
    fn goal_restructured(&self, _: String, _: GoalTree, _: Option<String>) -> Result<(), AppError> {
        Ok(())
    }
    fn request_end(
        &self,
        scope: String,
        failed: Option<bool>,
        _: Option<String>,
    ) -> Result<(), AppError> {
        self.0.borrow_mut().push((scope, failed == Some(true)));
        Ok(())
    }
    fn join_episode_end(
        &self,
        _: String,
        _: Option<bool>,
        _: Option<String>,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn step_batch(
        &self,
        _: String,
        _: f64,
        _: String,
        _: Option<String>,
        _: Option<bool>,
    ) -> Result<(), AppError> {
        Ok(())
    }
}

#[test]
fn a_provider_hard_stop_settles_the_episode_as_failed() {
    run(async {
        let t = silent_turn();
        let ends = Rc::new(Ends::default());
        t.orch.set_monitor_lifecycle(ends.clone());
        say(&t.orch, "v2-fail-1", "u1", "go").await;
        assert!(rendered(&t, "v2-fail-1", "Unable to complete this task"));
        let ends = ends.0.borrow();
        assert!(!ends.is_empty());
        assert!(
            ends.iter().all(|(_, failed)| *failed),
            "episode settled as {ends:?}"
        );
    });
}

#[test]
fn render_interactive_resilience_event_maps_each_user_facing_event() {
    run(async {
        let t = turn(answer_model(), Vec::new(), |_| {});
        let both = |body: EmittableEvent, language: &str| {
            let mut out = Vec::new();
            let event = AgentEvent {
                base: AgentEventBase::default(),
                body,
            };
            t.orch
                .resilience_event_for_tests(&event, language, &mut |text, transient| {
                    out.push((text.to_string_lossy(), transient));
                })
                .unwrap();
            out
        };
        let render = |body: EmittableEvent| -> Vec<String> {
            both(body, "en").into_iter().map(|(t, _)| t).collect()
        };
        let ask = |visible: &str| EmittableEvent::AskUser {
            question: js("q"),
            visible_text: js(visible),
        };
        let plan = |visible: &str| EmittableEvent::ShowPlan {
            visible_text: js(visible),
        };
        let ending = |reason: &str| EmittableEvent::RunEnding {
            reason: reason.to_owned(),
        };

        let backoff = EmittableEvent::Backoff {
            ms: 2000.0,
            reason: "retry".to_owned(),
        };
        assert_eq!(
            both(backoff, "en"),
            [(
                "The AI provider is experiencing delays. Retrying...".to_owned(),
                true
            )]
        );
        for body in [
            ask("Need your input."),
            plan("## Plan"),
            ending("task-inactivity"),
            ending("max-iterations"),
        ] {
            assert!(!both(body, "en")[0].1);
        }
        assert_eq!(
            render(ask("Need your input on X.")),
            ["Need your input on X."]
        );
        assert!(render(ask("   "))[0].contains("unreliable"));
        assert_eq!(render(plan("## Plan\n1. step")), ["## Plan\n1. step"]);
        assert!(render(ending("task-inactivity"))[0].contains("Unable to complete"));
        assert!(render(ending("provider-failure"))[0].contains("Unable to complete"));
        for reason in [
            "end_turn",
            "done",
            "max-tokens-runaway",
            "completed",
            "blocked",
            "plan-review",
            "goal-handoff",
            "budget-exhausted:tokens",
        ] {
            assert_eq!(render(ending(reason)), Vec::<String>::new(), "{reason}");
        }
        assert!(render(ending("max-iterations"))[0].contains("maximum number of steps"));
        assert!(
            both(ending("max-iterations"), "tr")[0]
                .0
                .contains("maksimum adım")
        );
        let step = EmittableEvent::StepCompleted {
            step: 1.0,
            phase: AgentPhase::Executing,
        };
        assert_eq!(render(step), Vec::<String>::new());
        let beat = EmittableEvent::Heartbeat {
            source: HeartbeatSource::ModelKeepalive,
        };
        assert_eq!(render(beat), Vec::<String>::new());
    });
}

#[test]
fn an_explicit_plan_request_parks_a_review_gate_and_the_next_approval_clears_it() {
    run(async {
        let t = turn(plan_model(), Vec::new(), |_| {});
        say(
            &t.orch,
            "v2-plan-1",
            "u1",
            "show me your plan before you proceed",
        )
        .await;
        assert!(rendered(&t, "v2-plan-1", "## Plan"));
        assert!(parked(&t, "v2-plan-1"));
        assert!(!rendered(&t, "v2-plan-1", "Unable to complete"));
        say(&t.orch, "v2-plan-1", "u1", "yes, go ahead").await;
        assert!(!parked(&t, "v2-plan-1"));
    });
}

#[test]
fn a_write_named_beside_the_plan_does_not_skip_the_review_and_runs_nothing() {
    run(async {
        let mut both = reply(
            "## Plan\n1. First, read the files\n2. Then apply the change",
            20.0,
        );
        both.tool_calls = vec![call(
            "tc-plan-write",
            "file_write",
            object(&[("path", "notes/a.txt"), ("content", "A")]),
        )];
        both.stop_reason =
            sb_contracts::agents::providers::provider_core_interface::StopReason::ToolUse;
        let write = Mock::answering("file_write", "file_write ok", None);
        let t = turn(Model::new(always(both)), vec![write.clone()], |_| {});
        say(
            &t.orch,
            "v2-plan-write",
            "u1",
            "show me your plan before you proceed",
        )
        .await;
        assert!(
            t.model.asked.borrow()[0]
                .tools
                .contains(&"file_write".to_owned())
        );
        assert!(rendered(&t, "v2-plan-write", "## Plan"));
        assert!(parked(&t, "v2-plan-write"));
        assert_eq!(
            write.run_count(),
            0,
            "a write ran before the user reviewed the plan"
        );
        assert_eq!(t.model.calls(), 1, "the run went on past the plan");
    });
}

#[test]
fn in_a_shared_chat_another_members_approval_does_not_clear_someone_elses_plan_review() {
    run(async {
        let t = turn(plan_model(), Vec::new(), |_| {});
        let orch = t.orch.clone();
        let tell = |user: &'static str, text: &'static str| {
            orch.handle_message(incoming(
                ChannelType::Discord,
                "v2-plan-shared",
                None,
                user,
                text,
            ))
        };
        tell("alice", "show me your plan before you proceed")
            .await
            .unwrap();
        assert!(parked(&t, "v2-plan-shared"));
        tell("bob", "yes, go ahead").await.unwrap();
        assert!(parked(&t, "v2-plan-shared"));
        tell("alice", "yes, go ahead").await.unwrap();
        assert!(!parked(&t, "v2-plan-shared"));
    });
}

/// The chats `submit` was called for.
#[derive(Default)]
struct Submitted(RefCell<Vec<String>>);

impl TaskControl for Submitted {
    fn submit(
        &self,
        chat_id: String,
        channel_type: String,
        _: String,
        _: Option<TaskControlSubmitOptions>,
    ) -> Result<Task, AppError> {
        self.0.borrow_mut().push(chat_id.clone());
        Ok(Task {
            estimated_cost_usd: None,
            id: "task-1".to_owned(),
            chat_id,
            channel_type,
            conversation_id: None,
            monitor_scope: None,
            user_id: None,
            goal_root_id: None,
            agent_id: None,
            campaign_id: None,
            title: JsString::new(),
            status: TaskStatus::Pending,
            prompt: JsString::new(),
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

#[test]
fn a_goal_block_response_submits_exactly_one_background_task_acks_and_terminates() {
    run(async {
        let t = turn(goal_model(""), Vec::new(), |_| {});
        let tasks = Rc::new(Submitted::default());
        t.orch.set_task_manager(tasks.clone());
        say(
            &t.orch,
            "v2-goal-1",
            "u1",
            "build me a full feature end to end",
        )
        .await;
        assert_eq!(*tasks.0.borrow(), ["v2-goal-1"]);
        assert!(rendered(&t, "v2-goal-1", "Working on:"));
        assert!(!rendered(&t, "v2-goal-1", "Unable to complete"));
    });
}

#[test]
fn with_no_task_manager_a_goal_block_does_not_false_terminate_via_handoff() {
    run(async {
        let t = turn(goal_model(""), Vec::new(), |_| {});
        say(
            &t.orch,
            "v2-goal-null-tm",
            "u1",
            "build me a full feature end to end",
        )
        .await;
        assert!(!rendered(&t, "v2-goal-null-tm", "Working on:"));
    });
}

#[test]
fn goal_block_detection_takes_precedence_over_the_plan_review_gate() {
    run(async {
        let t = turn(
            goal_model("## Plan\nHere is the approach.\n\n"),
            Vec::new(),
            |_| {},
        );
        let tasks = Rc::new(Submitted::default());
        t.orch.set_task_manager(tasks.clone());
        say(
            &t.orch,
            "v2-prec-1",
            "u1",
            "show me your plan before you proceed",
        )
        .await;
        assert_eq!(tasks.0.borrow().len(), 1);
        assert!(!parked(&t, "v2-prec-1"));
    });
}

#[test]
fn exhausting_the_iteration_budget_renders_the_max_steps_notice_not_an_abort() {
    run(async {
        let mut looping = reply("still working", 20.0);
        looping.tool_calls = vec![call("tc-1", "noop", object(&[]))];
        looping.stop_reason =
            sb_contracts::agents::providers::provider_core_interface::StopReason::ToolUse;
        let t = turn(
            Model::new(always(looping)),
            vec![Mock::answering("noop", "noop ok", None)],
            |o| {
                let mut task = DEFAULT_TASK_CONFIG.clone();
                task.interactive_max_iterations = 2.0;
                o.task_config = Some(task);
            },
        );
        say(&t.orch, "v2-maxiter-1", "u1", "do a long thing").await;
        assert!(rendered(&t, "v2-maxiter-1", "maximum number of steps"));
        assert!(!rendered(&t, "v2-maxiter-1", "Unable to complete"));
    });
}

#[test]
fn exceeding_the_live_token_budget_renders_the_token_budget_notice_not_an_abort() {
    run(async {
        let t = turn(
            Model::new(always(reply("burning tokens", 5000.0))),
            Vec::new(),
            |o| {
                let mut task = DEFAULT_TASK_CONFIG.clone();
                task.interactive_token_budget = 1000.0;
                o.task_config = Some(task);
            },
        );
        say(&t.orch, "v2-budget-1", "u1", "burn it").await;
        assert!(rendered(&t, "v2-budget-1", "Token budget exceeded"));
        assert!(!rendered(&t, "v2-budget-1", "Unable to complete"));
    });
}
