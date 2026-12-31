//! `tasks/chat-write-confirmation.test.ts`, the requests that run as background tasks.

#![allow(clippy::unwrap_used, clippy::large_futures)]

mod w10_itg3_chat_write_support;

use std::cell::Cell;
use std::rc::Rc;

use sb_app::core::bootstrap::node_bridge::{
    ExecuteNode, NodeBridgeParams, create_supervisor_execute_node_bridge,
};
use sb_contracts::AppError;
use sb_contracts::daemon::daemon_types::TaskOrigin;
use sb_contracts::goals::types::{GoalNode, GoalStatus, GoalTree};
use sb_contracts::supervisor::supervisor_types::{SupervisorContext, SupervisorResult};
use sb_contracts::tasks::types::TaskStatus;
use sb_contracts::traits::NodeSupervisor;
use sb_goals::supervisor::supervisor_types::{
    CapabilityProfile, CapabilitySource, Preference, TaggedGoalNode,
};
use sb_rt::AbortController;
use sb_tasks::tasks::task_manager::SubmitOptions;
use sb_turn::agents::orchestrator_write_gate::{forget_questions, note_waiting_person};
use w10_itg3_chat_write_support::*;

#[test]
fn asks_its_sender_before_a_delete_and_runs_it_on_yes() {
    run(async {
        let r = setup(Setup::default());
        r.send().await;
        r.settle_only().await;

        assert_eq!(r.asked(), 1);
        assert_eq!(r.request(0).chat_id, CHAT);
        assert_eq!(r.request(0).user_id.as_deref(), Some(SENDER));
        assert_eq!(r.deletes.get(), 1);
        r.close().await;
    });
}

async fn settled_run(options: Setup) -> Run {
    let r = setup(options);
    r.send().await;
    r.settle_only().await;
    r
}

fn saying(answer: &str) -> Setup {
    Setup {
        answer: Some(answering(answer)),
        ..Setup::default()
    }
}

/// Asked once and nothing deleted.
async fn asked_once_and_denied(options: Setup) {
    let r = settled_run(options).await;
    assert_eq!(r.asked(), 1);
    assert_eq!(r.deletes.get(), 0);
    r.close().await;
}

fn both_deletes(answer: &str) -> Setup {
    Setup {
        calls: vec![delete_call("a"), delete_call("b")],
        ..saying(answer)
    }
}

#[test]
fn does_not_delete_on_no() {
    run(async { asked_once_and_denied(saying("No")).await });
}

#[test]
fn denies_an_unanswered_question_and_asks_that_task_nothing_more() {
    run(async { asked_once_and_denied(both_deletes("timeout")).await });
}

#[test]
fn asks_nothing_more_about_that_task_after_a_no_and_denies_what_it_would_ask() {
    run(async { asked_once_and_denied(both_deletes("No")).await });
}

#[test]
fn denies_when_the_question_cannot_be_sent() {
    run(async {
        asked_once_and_denied(Setup {
            answer: Some(rejecting("send failed")),
            ..Setup::default()
        })
        .await;
    });
}

#[test]
fn is_released_by_a_cancel_while_the_question_is_open() {
    run(async {
        let (open, answer) = open_answer();
        let r = setup(Setup {
            answer: Some(open),
            ..Setup::default()
        });
        r.send().await;
        wait_for("the question", || r.asked() == 1).await;
        let id = r.only().id;
        let calls_before_cancel = r.model.chats.get();

        r.tasks.cancel(&id, None).unwrap();
        // The run reaches its end without the answer: the question no longer holds it.
        wait_for("the run to unwind", || {
            r.orch.active_run_scope_count_for_tests() == 0
        })
        .await;
        answer("Yes");
        r.settled(&id).await;

        assert_eq!(r.deletes.get(), 0);
        assert_eq!(r.model.chats.get(), calls_before_cancel);
        r.close().await;
    });
}

#[test]
fn does_not_ask_a_sender_whose_stored_profile_is_autonomous() {
    run(async {
        let r = setup(Setup {
            autonomous_in_profile: true,
            ..Setup::default()
        });
        // As `/autonomous on` stored it before a restart: nothing is in the policy's memory.
        r.profiles
            .as_ref()
            .unwrap()
            .set_autonomous_mode(SENDER, true, Some(sb_rt::date_now() + 3_600_000.0))
            .await
            .unwrap();
        r.send().await;
        r.settle_only().await;

        assert_eq!(r.asked(), 0);
        assert_eq!(r.deletes.get(), 1);
        r.close().await;
    });
}

#[test]
fn denies_what_it_would_ask_where_the_channel_cannot_ask() {
    run(async {
        let r = settled_run(Setup {
            can_ask: false,
            ..Setup::default()
        })
        .await;
        assert_eq!(r.deletes.get(), 0);
        r.close().await;
    });
}

#[test]
fn asks_nobody_when_require_edit_confirmation_is_off() {
    run(async {
        let r = settled_run(Setup {
            require_confirmation: false,
            ..Setup::default()
        })
        .await;
        assert_eq!(r.asked(), 0);
        assert_eq!(r.deletes.get(), 1);
        r.close().await;
    });
}

// A task nobody sent from a chat.

async fn never_waits(channel_type: &'static str, submitted: SubmitOptions) {
    let r = setup(Setup::default());
    let task = r
        .tasks
        .submit(
            CHAT,
            channel_type,
            &js("delete the old notes"),
            SubmitOptions {
                user_id: Some(SENDER.to_owned()),
                ..submitted
            },
        )
        .unwrap();
    r.settled(&task.id).await;

    assert_eq!(r.asked(), 0);
    assert_eq!(r.deletes.get(), 1);
    r.close().await;
}

#[test]
fn a_daemons_task_never_waits_for_a_person() {
    run(async {
        let submitted = SubmitOptions {
            origin: Some(TaskOrigin::Daemon),
            ..SubmitOptions::default()
        };
        never_waits("daemon", submitted).await;
    });
}

#[test]
fn a_campaigns_task_never_waits_for_a_person() {
    run(async {
        let submitted = SubmitOptions {
            campaign_id: Some("campaign-1".to_owned()),
            ..SubmitOptions::default()
        };
        never_waits("telegram", submitted).await;
    });
}

#[test]
fn one_submitted_by_the_system_task_never_waits_for_a_person() {
    run(async { never_waits("telegram", SubmitOptions::default()).await });
}

// Retries.

async fn retried(r: &Run, id: &str) -> String {
    let retry = r.tasks.retry_task(id).unwrap().unwrap();
    r.settled(&retry.id).await;
    retry.id
}

#[test]
fn asks_its_sender_about_its_own_operations() {
    run(async {
        let r = settled_run(Setup::default()).await;
        let first = r.only().id;

        r.model.reset_script();
        retried(&r, &first).await;

        assert_eq!(r.asked(), 2);
        assert_eq!(r.deletes.get(), 2);
        r.close().await;
    });
}

async fn denies_on_the_retry_and_the_one_after_it(answer: &'static str) {
    let r = settled_run(saying(answer)).await;

    r.model.reset_script();
    let retry = retried(&r, &r.only().id).await;
    r.model.reset_script();
    retried(&r, &retry).await;

    assert_eq!(r.asked(), 1);
    assert_eq!(r.deletes.get(), 0);
    r.close().await;
}

#[test]
fn refused_denies_without_asking_on_the_retry_and_on_the_one_after_it() {
    run(async { denies_on_the_retry_and_the_one_after_it("No").await });
}

#[test]
fn not_answered_denies_without_asking_on_the_retry_and_on_the_one_after_it() {
    run(async { denies_on_the_retry_and_the_one_after_it("timeout").await });
}

// An automatic retry's prompt carries a replay preface, which is long enough to be classified
// complex: with a supervisor configured its work runs as nodes, under a run id of their own.
// The plan is a stand-in; admission, the node bridge, the worker run and the tool gate are the
// real ones.

struct OneNode {
    run_node: ExecuteNode,
    model: Rc<Model>,
    executed: Rc<Cell<usize>>,
}

#[async_trait::async_trait(?Send)]
impl NodeSupervisor for OneNode {
    fn should_execute(&self, _: String, _: Option<GoalTree>) -> Result<bool, AppError> {
        Ok(true)
    }
    async fn execute(
        &self,
        _: String,
        context: SupervisorContext,
    ) -> Result<Option<SupervisorResult>, AppError> {
        self.executed.set(self.executed.get() + 1);
        self.model.reset_script();
        let node = TaggedGoalNode {
            node: GoalNode {
                id: "n1".to_owned(),
                parent_id: None,
                task: "delete the old notes".into(),
                depends_on: Vec::new(),
                depth: 1.0,
                status: GoalStatus::Pending,
                result: None,
                error: None,
                created_at: 0.0,
                updated_at: 0.0,
                started_at: None,
                completed_at: None,
                retry_count: None,
                redecomposition_count: None,
                review_status: None,
                review_iterations: None,
            },
            capability_profile: CapabilityProfile {
                primary: Vec::new(),
                preference: Preference::Quality,
                confidence: 1.0,
                source: CapabilitySource::Heuristic,
            },
            time_budget_notice: None,
            assigned_provider: None,
            assigned_model: None,
        };
        (self.run_node)(node, context, AbortController::new().signal().clone()).await?;
        Ok(Some(SupervisorResult {
            success: true,
            partial: false,
            output: "done".into(),
            total_nodes: 1.0,
            succeeded: 1.0,
            failed: 0.0,
            blocked: 0.0,
            skipped: 0.0,
            total_cost: 0.0,
            total_duration: 0.0,
            node_results: Vec::new(),
            verification: None,
        }))
    }
}

/// `superviseWithOneNode`: how many runs the supervisor took.
fn supervise_with_one_node(r: &Run) -> Rc<Cell<usize>> {
    let run_node = create_supervisor_execute_node_bridge(NodeBridgeParams {
        background_executor: worker_runner(r),
        orchestrator: Rc::new(r.orch.clone()),
        workspace_bus: None,
        default_channel_type: None,
    });
    let executed = Rc::new(Cell::new(0));
    *r.switch.armed.borrow_mut() = Some(Rc::new(OneNode {
        run_node,
        model: r.model.clone(),
        executed: executed.clone(),
    }));
    executed
}

async fn retry_as_nodes(answer: &'static str, asked: usize, deleted: usize) {
    let r = settled_run(Setup {
        supervisor: true,
        ..saying(answer)
    })
    .await;
    let supervised = supervise_with_one_node(&r);

    retried(&r, &r.only().id).await;

    assert_eq!(supervised.get(), 1);
    assert_eq!(r.asked(), asked);
    assert_eq!(r.deletes.get(), deleted);
    r.close().await;
}

#[test]
fn refused_the_node_does_not_do_what_got_no_yes_and_asks_nobody() {
    run(async { retry_as_nodes("No", 1, 0).await });
}

#[test]
fn not_answered_the_node_does_not_do_what_got_no_yes_and_asks_nobody() {
    run(async { retry_as_nodes("timeout", 1, 0).await });
}

#[test]
fn after_a_yes_the_node_asks_the_sender_about_its_own_delete() {
    run(async { retry_as_nodes("Yes", 2, 2).await });
}

// A restart parks the running task and boot resumes it by itself (recoverOnStartup, then
// resumeTask).

async fn restart_after_question(before: Setup) -> (Run, Run) {
    let stalls = before.stall_after_tools;
    let first = setup(before);
    first.send().await;
    wait_for("the question", || first.asked() == 1).await;
    // With an answer, the run gets as far as its next model turn and stops there.
    if stalls {
        wait_for("the next turn", || first.model.chats.get() == 3).await;
    }
    let id = first.only().id;

    // The second process starts with nothing in memory.
    forget_questions();
    let second = setup(Setup {
        restart: Some(first.temp.clone()),
        ..Setup::default()
    });
    second.tasks.recover_on_startup().unwrap();
    assert_eq!(second.status(&id), TaskStatus::Paused);
    let resumed = second.tasks.resume_task(&id).unwrap().unwrap();
    second.settled(&resumed.id).await;
    (first, second)
}

#[test]
fn does_not_do_what_was_still_being_asked_about() {
    run(async {
        let (open, answer) = open_answer();
        let (first, second) = restart_after_question(Setup {
            answer: Some(open),
            ..Setup::default()
        })
        .await;

        assert_eq!(second.asked(), 0);
        assert_eq!(second.deletes.get(), 0);
        // Release the first process's run so that it can be shut down.
        answer("No");
        assert_eq!(first.deletes.get(), 0);
        second.close().await;
        first.close().await;
    });
}

#[test]
fn does_not_do_what_was_refused() {
    run(async {
        let (first, second) = restart_after_question(Setup {
            stall_after_tools: true,
            ..saying("No")
        })
        .await;

        assert_eq!(second.asked(), 0);
        assert_eq!(second.deletes.get(), 0);
        second.close().await;
        first.close().await;
    });
}

#[test]
fn asks_the_sender_again_after_a_yes_and_runs_on_yes() {
    run(async {
        let (first, second) = restart_after_question(Setup {
            stall_after_tools: true,
            ..Setup::default()
        })
        .await;

        assert_eq!(second.asked(), 1);
        assert_eq!(second.deletes.get(), 1);
        second.close().await;
        first.close().await;
    });
}

#[test]
fn is_not_asked_again_the_no_holds_for_the_whole_lineage() {
    run(async {
        let r = settled_run(saying("No")).await;

        r.model.reset_script();
        r.channel.answer_with(answering("Yes"));
        // As /resume does it: the continuation is recorded under the person.
        let retry = r.tasks.retry_task(&r.only().id).unwrap().unwrap();
        note_waiting_person(
            &r.chat_work,
            &retry.id,
            retry.origin.map(|origin| origin.as_str()),
            retry.campaign_id.as_deref(),
            Some(SENDER),
        )
        .unwrap();
        r.settled(&retry.id).await;

        assert_eq!(r.asked(), 1);
        assert_eq!(r.deletes.get(), 0);
        r.close().await;
    });
}
