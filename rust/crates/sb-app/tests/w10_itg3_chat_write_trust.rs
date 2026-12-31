//! `tasks/chat-write-confirmation.test.ts`: every way a chat request's work runs, the trust yes
//! answers earn, a rerun outside the task manager, and `/autonomous trust`.

#![allow(clippy::unwrap_used, clippy::large_futures)]

mod w10_itg3_chat_write_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_agent::agents::orchestrator::Resubmission;
use sb_contracts::agents::multi::agent_types::AgentId;
use sb_contracts::agents::multi::delegation::delegation_types::{
    DelegationRequest, DelegationResult, DelegationResultMetadata,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::config::subsystem_config_types::{DelegationTypeConfig, ModelTier};
use sb_contracts::tasks::types::Task;
use sb_contracts::traits::TaskControl;
use sb_contracts::{AppError, LocalFuture};
use sb_goals::tasks::checkpoint_replay::ReplayStart;
use sb_js::json::Value;
use sb_orchestrate::agents::multi::delegation::delegation_tool::{
    DelegationParent, DelegationTool, Delegator,
};
use sb_orchestrate::agents::multi::delegation::swarm_tool::SwarmTool;
use sb_records::checkpoint_store::{Checkpoint, TaskCheckpointStore};
use sb_rt::{AbortController, AbortReason};
use sb_tasks::tasks::autonomous_command::{AutonomousCommandDeps, run_autonomous_command};
use sb_tasks::tasks::task_manager::SubmitOptions;
use sb_tasks::tasks::task_manager::TaskEvent;
use sb_turn::agents::orchestrator_write_gate::{forget_questions, note_waiting_person};
use sb_values::tasks::interruption::{SUPERSEDED_BY_RETRY, mark_system_interruption};
use w10_itg3_chat_write_support::gate::*;
use w10_itg3_chat_write_support::*;

fn path_of(path: &str) -> Value {
    input(&[("path", path)])
}

fn write_of(path: &str, content: &str) -> Value {
    input(&[("path", path), ("content", content)])
}

async fn delete(r: &Gate, path: &str, extra: Extra) {
    r.call("file_delete", path_of(path), extra).await;
}

fn node(r: &Gate, node: &str) -> Extra {
    Extra::delegated(format!("{}:{node}", r.task_run_id))
}

#[test]
fn asks_the_sender_from_a_supervisor_node() {
    run(async {
        let r = gate(GateOptions::default());
        delete(&r, "notes/a.txt", node(&r, "n1")).await;

        assert_eq!(r.asked(), 1);
        assert_eq!(r.request(0).chat_id, CHAT);
        assert_eq!(r.request(0).user_id.as_deref(), Some(SENDER));
        r.run.close().await;
    });
}

#[test]
fn puts_the_questions_of_one_task_one_at_a_time() {
    run(async {
        let open = Rc::new(Cell::new(0));
        let most = Rc::new(Cell::new(0));
        let answer: Answer = {
            let (open, most) = (open.clone(), most.clone());
            Rc::new(move || {
                let (open, most) = (open.clone(), most.clone());
                sb_rt::start(async move {
                    open.set(open.get() + 1);
                    most.set(most.get().max(open.get()));
                    sb_rt::sleep(20.0).await;
                    open.set(open.get() - 1);
                    Ok(js("Yes"))
                })
            })
        };
        let r = Rc::new(gate(GateOptions {
            setup: Setup {
                answer: Some(answer),
                ..Setup::default()
            },
            ..GateOptions::default()
        }));
        let calls = ["a", "b"].map(|name| {
            let r = r.clone();
            sb_rt::start(async move {
                delete(&r, &format!("notes/{name}.txt"), node(&r, name)).await;
            })
        });
        for call in calls {
            call.await;
        }

        assert_eq!(r.asked(), 2);
        assert_eq!(most.get(), 1);
        Rc::into_inner(r).unwrap().run.close().await;
    });
}

#[test]
fn asks_nothing_more_after_a_no_from_a_node_either_and_lets_what_is_approved_go_on() {
    run(async {
        let r = gate(GateOptions {
            setup: answered("No"),
            ..GateOptions::default()
        });
        delete(&r, "notes/a.txt", Extra::default()).await;
        delete(&r, "notes/b.txt", node(&r, "n1")).await;
        r.call(
            "file_write",
            write_of("notes/new.txt", "new"),
            Extra::default(),
        )
        .await;
        r.call(
            "shell_exec",
            input(&[("command", "dotnet build")]),
            Extra::default(),
        )
        .await;

        assert_eq!(r.asked(), 1);
        assert_eq!(r.deletes.get(), 2);
        r.run.close().await;
    });
}

#[test]
fn lets_a_lineage_that_got_no_go_on_once_its_sender_has_switched_autonomous_mode_on() {
    run(async {
        let r = gate(GateOptions {
            setup: Setup {
                autonomous_in_profile: true,
                ..answered("No")
            },
            ..GateOptions::default()
        });
        delete(&r, "notes/a.txt", Extra::default()).await;
        r.profiles
            .as_ref()
            .unwrap()
            .set_autonomous_mode(SENDER, true, Some(sb_rt::date_now() + 3_600_000.0))
            .await
            .unwrap();
        delete(&r, "notes/a.txt", node(&r, "n1")).await;

        assert_eq!(r.asked(), 1);
        assert_eq!(r.deletes.get(), 1);
        r.run.close().await;
    });
}

#[test]
fn does_not_put_a_question_for_a_run_that_is_already_cancelled() {
    run(async {
        let r = gate(GateOptions::default());
        let cancelled = AbortController::new();
        cancelled.abort(AbortReason::Aborted);
        let extra = Extra {
            signal: Some(cancelled.signal().clone()),
            ..Extra::default()
        };
        delete(&r, "notes/a.txt", extra).await;

        assert_eq!(r.asked(), 0);
        assert_eq!(r.deletes.get(), 0);
        r.run.close().await;
    });
}

#[test]
fn denies_on_a_hub_chat_whose_channel_cannot_ask() {
    run(async {
        let r = gate(GateOptions::default());
        r.channel.hub_cannot_ask.set(true);
        delete(&r, "notes/a.txt", Extra::default()).await;

        assert_eq!(r.asked(), 0);
        assert_eq!(r.deletes.get(), 0);
        r.run.close().await;
    });
}

/// `{ delegate: vi.fn(async () => ({ content: "reviewed", metadata: {} })) }`.
#[derive(Default)]
struct Reviewer(Cell<usize>);

impl Delegator for Reviewer {
    fn delegate(
        self: Rc<Self>,
        _: DelegationRequest,
    ) -> LocalFuture<'static, Result<DelegationResult, AppError>> {
        self.0.set(self.0.get() + 1);
        Box::pin(std::future::ready(Ok(DelegationResult {
            content: "reviewed".into(),
            worker_result: None,
            metadata: DelegationResultMetadata {
                model: String::new(),
                tier: ModelTier::Cheap,
                cost_usd: 0.0,
                duration_ms: 0.0,
                tools_used: Vec::new(),
                escalated: false,
                escalated_from: None,
                commit: None,
            },
        })))
    }
}

// Handing work over writes nothing; the sub-agent's writes are judged themselves.
#[test]
fn does_not_ask_about_handing_work_to_a_sub_agent_also_after_a_no() {
    run(async {
        let r = gate(GateOptions {
            setup: answered("No"),
            ..GateOptions::default()
        });
        let delegate = Rc::new(Reviewer::default());
        let kind = DelegationTypeConfig {
            name: "code_review".to_owned(),
            tier: ModelTier::Cheap,
            timeout_ms: 60_000.0,
            max_iterations: 5.0,
            system_prompt: None,
        };
        let parent = || DelegationParent::Id(AgentId::from("agent-1"));
        let single: Rc<dyn ITool> = Rc::new(DelegationTool::new(
            kind.clone(),
            delegate.clone(),
            parent(),
            0.0,
        ));
        let swarm: Rc<dyn ITool> = Rc::new(SwarmTool::new(
            vec![kind],
            delegate.clone(),
            parent(),
            0.0,
            3.0,
        ));
        assert_eq!(single.name(), "delegate_code_review");
        assert_eq!(swarm.name(), "swarm_tasks");
        delete(&r, "notes/a.txt", Extra::default()).await;
        r.call_with(single, input(&[("task", "review")]), Extra::default())
            .await;
        let tasks = ["a", "b"].map(|task| input(&[("task", task)])).to_vec();
        let given = Value::Object(object(&[("tasks", Value::Array(tasks))]));
        r.call_with(swarm, given, Extra::default()).await;

        assert_eq!(r.asked(), 1);
        assert_eq!(delegate.0.get(), 3);
        r.run.close().await;
    });
}

#[test]
fn names_the_tool_when_the_write_has_no_path() {
    run(async {
        let r = gate(GateOptions {
            setup: answered("No"),
            ..GateOptions::default()
        });
        r.call_with(Stub::writing("git_push").0, input(&[]), Extra::default())
            .await;

        assert_eq!(
            text(&r.request(0).question),
            "Confirm git push of the current branch to remote `origin`?"
        );
        r.run.close().await;
    });
}

// Trust earned by yes answers.

#[derive(Clone, Copy, PartialEq)]
enum End {
    Completed,
    Failed,
}

/// A task of this sender that deletes these loose files and ends as said.
async fn task_of(r: &Gate, names: &[&str], end: End, user: &str) -> Task {
    let id = r.task(user);
    for name in names {
        r.existing(&format!("loose/{name}.txt"));
        delete(r, &format!("loose/{name}.txt"), Extra::run(&id)).await;
    }
    match end {
        End::Completed => r.tasks.complete(&id, &js("Done.")).unwrap(),
        End::Failed => r.tasks.fail(&id, &js("broke")).unwrap(),
    }
    r.tasks.get_status(&id).unwrap().unwrap()
}

async fn completes(r: &Gate, names: &[&str]) -> Task {
    task_of(r, names, End::Completed, SENDER).await
}

async fn fails(r: &Gate, names: &[&str]) -> Task {
    task_of(r, names, End::Failed, SENDER).await
}

/// How many questions a completed task of these files puts.
async fn asked_by(r: &Gate, names: &[&str]) -> usize {
    let before = r.asked();
    completes(r, names).await;
    r.asked() - before
}

#[test]
fn approves_after_three_yes_answers_in_completed_tasks_and_says_so_in_the_result() {
    run(async {
        let r = gate(GateOptions::default());
        completes(&r, &["1", "2", "3"]).await;
        // What the channel is sent is the event's text, not the stored row.
        let sent: Rc<RefCell<Vec<String>>> = Rc::default();
        let heard = sent.clone();
        r.tasks.on("task:completed", move |event| {
            if let TaskEvent::Completed { result, .. } = event {
                heard.borrow_mut().push(text(result));
            }
            Ok(())
        });
        let before = r.asked();
        let done = completes(&r, &["4"]).await;

        assert_eq!(r.asked() - before, 0);
        assert!(text(done.result.as_ref().unwrap()).contains("Approved without asking"));
        assert!(
            sent.borrow()
                .last()
                .unwrap()
                .contains("Approved without asking")
        );
        r.run.close().await;
    });
}

#[test]
fn counts_no_yes_of_a_task_that_failed_and_a_failure_starts_the_count_again() {
    run(async {
        let r = gate(GateOptions::default());
        completes(&r, &["1", "2"]).await;
        fails(&r, &["3"]).await;
        assert_eq!(asked_by(&r, &["4", "5", "6"]).await, 3);
        r.run.close().await;
    });
}

/// A task that deletes one loose file under a yes and stops blocked.
async fn blocked(r: &Gate, name: &str) -> String {
    let id = r.task(SENDER);
    r.existing(&format!("loose/{name}.txt"));
    delete(r, &format!("loose/{name}.txt"), Extra::run(&id)).await;
    r.tasks.block(&id, &js("needs another try")).unwrap();
    id
}

#[test]
fn counts_the_yes_of_a_task_that_blocked_once_its_retry_completes() {
    run(async {
        let r = gate(GateOptions::default());
        for name in ["1", "2", "3"] {
            let id = blocked(&r, name).await;
            let retry = r.tasks.retry_task(&id).unwrap().unwrap();
            r.tasks.complete(&retry.id, &js("Done.")).unwrap();
        }
        assert_eq!(asked_by(&r, &["4"]).await, 0);
        r.run.close().await;
    });
}

#[test]
fn counts_nothing_for_a_blocked_task_whose_retry_failed_and_starts_again() {
    run(async {
        let r = gate(GateOptions::default());
        completes(&r, &["1", "2"]).await;
        let id = blocked(&r, "3").await;
        let retry = r.tasks.retry_task(&id).unwrap().unwrap();
        r.tasks.fail(&retry.id, &js("broke")).unwrap();
        // Still at two without the failure, so one more yes would have been enough.
        completes(&r, &["4"]).await;
        assert_eq!(asked_by(&r, &["5"]).await, 1);
        r.run.close().await;
    });
}

#[test]
fn is_not_lost_when_retry_sets_a_blocked_task_aside() {
    run(async {
        let r = gate(GateOptions::default());
        completes(&r, &["1", "2", "3"]).await;
        let id = blocked(&r, "4").await;
        r.tasks.fail(&id, &js(SUPERSEDED_BY_RETRY)).unwrap();
        assert_eq!(asked_by(&r, &["5"]).await, 0);
        r.run.close().await;
    });
}

async fn takes_for_a_yes(answer: &str) {
    let r = gate(GateOptions::default());
    r.channel.answer_with(answering(answer));
    completes(&r, &["1", "2", "3"]).await;
    assert_eq!(asked_by(&r, &["4"]).await, 0);
    r.run.close().await;
}

#[test]
fn takes_a_typed_yes_for_a_yes() {
    run(async { takes_for_a_yes("yes").await });
}

#[test]
fn takes_a_typed_capital_y_for_a_yes() {
    run(async { takes_for_a_yes("Y").await });
}

#[test]
fn takes_a_typed_evet_for_a_yes() {
    run(async { takes_for_a_yes("Evet").await });
}

#[test]
fn says_why_it_asks_in_a_sentence_that_reads() {
    run(async {
        let r = gate(GateOptions::default());
        completes(&r, &["1"]).await;
        let details = text(r.request(0).details.as_ref().unwrap());
        assert!(
            details.contains("Why this is asked: deletes loose/1.txt"),
            "{details}"
        );
        r.run.close().await;
    });
}

#[test]
fn starts_the_count_again_after_a_no() {
    run(async {
        let r = gate(GateOptions::default());
        completes(&r, &["1", "2"]).await;
        r.channel.answer_once(answering("No"));
        completes(&r, &["3"]).await;
        assert_eq!(asked_by(&r, &["4", "5", "6"]).await, 3);
        r.run.close().await;
    });
}

// The count is read while a task runs, so only the task after next shows it.
async fn counts_from_zero_after(a_no: bool) {
    let r = gate(GateOptions::default());
    completes(&r, &["1", "2"]).await;
    if a_no {
        r.channel.answer_once(answering("No"));
        completes(&r, &["3"]).await;
    } else {
        fails(&r, &["3"]).await;
    }
    completes(&r, &["4"]).await;
    assert_eq!(asked_by(&r, &["5"]).await, 1);
    r.run.close().await;
}

#[test]
fn counts_from_zero_after_a_failed_task() {
    run(async { counts_from_zero_after(false).await });
}

#[test]
fn counts_from_zero_after_a_no() {
    run(async { counts_from_zero_after(true).await });
}

#[test]
fn is_not_lost_when_a_restart_or_a_shutdown_interrupts_a_task() {
    run(async {
        let r = gate(GateOptions::default());
        completes(&r, &["1", "2", "3"]).await;
        // Recovery writes the interruption as an error, then pauses the task.
        let id = r.task(SENDER);
        r.existing("loose/4.txt");
        delete(&r, "loose/4.txt", Extra::run(&id)).await;
        r.tasks
            .fail(
                &id,
                &mark_system_interruption(&js("Task interrupted by system restart.")),
            )
            .unwrap();

        assert_eq!(asked_by(&r, &["5"]).await, 0);
        r.run.close().await;
    });
}

#[test]
fn is_each_persons_own() {
    run(async {
        let r = gate(GateOptions::default());
        completes(&r, &["1", "2", "3"]).await;
        let before = r.asked();
        task_of(&r, &["4"], End::Completed, "sender-2").await;
        assert_eq!(r.asked() - before, 1);
        r.run.close().await;
    });
}

#[test]
fn covers_three_files_of_a_task_after_three_yes_answers_ten_after_ten() {
    run(async {
        let r = gate(GateOptions::default());
        completes(&r, &["1", "2", "3"]).await;
        assert_eq!(asked_by(&r, &["4", "5", "6", "7"]).await, 1);
        // Four answers so far; six more make ten.
        for i in 0..6 {
            r.channel.asked.borrow_mut().clear();
            let names = ["a", "b", "c", "d"].map(|letter| format!("{letter}{i}"));
            completes(&r, &names.each_ref().map(String::as_str)).await;
        }
        let names: Vec<String> = (0..10).map(|i| format!("z{i}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        assert_eq!(asked_by(&r, &names).await, 0);
        r.run.close().await;
    });
}

#[test]
fn is_never_earned_by_a_push() {
    run(async {
        let r = gate(GateOptions::default());
        for _ in 0..4 {
            let id = r.task(SENDER);
            r.call_with(Stub::writing("git_push").0, input(&[]), Extra::run(&id))
                .await;
            r.tasks.complete(&id, &js("Done.")).unwrap();
        }

        assert_eq!(r.asked(), 4);
        r.run.close().await;
    });
}

#[test]
fn is_kept_beside_the_tasks_across_a_restart() {
    run(async {
        let first = gate(GateOptions::default());
        completes(&first, &["1", "2", "3"]).await;

        forget_questions();
        let second = setup(Setup {
            restart: Some(first.temp.clone()),
            ..Setup::default()
        });
        let task = second
            .tasks
            .submit(
                CHAT,
                "telegram",
                &js("delete the old notes"),
                SubmitOptions {
                    user_id: Some(SENDER.to_owned()),
                    ..SubmitOptions::default()
                },
            )
            .unwrap();
        note_waiting_person(&second.chat_work, &task.id, None, None, Some(SENDER)).unwrap();
        put(&first.dir, "notes/a.txt", "before\n");
        second.settled(&task.id).await;

        assert_eq!(second.asked(), 0);
        assert_eq!(second.deletes.get(), 1);
        second.close().await;
        first.run.close().await;
    });
}

// A rerun outside the task manager (`/retry` of a blocked task).

fn use_task_manager(r: &Run) {
    let manager: Rc<dyn TaskControl> = r.tasks.clone();
    r.orch.set_task_manager(manager);
}

async fn session_released(r: &Run) {
    wait_for("the session's turn to end", || {
        !r.orch.session_locked_for_tests(CHAT)
    })
    .await;
}

async fn rerun_after(answer: &str) -> Run {
    let r = setup(answered(answer));
    r.send().await;
    r.settle_only().await;
    let id = r.only().id;
    r.storage.update_blocked(&id, &js("blocked")).unwrap();

    r.model.reset_script();
    put(&r.dir, "notes/a.txt", "before\n");
    use_task_manager(&r);
    assert!(matches!(
        r.orch.resubmit_blocked_task(&id, Some(SENDER)),
        Resubmission::Submitted
    ));
    assert!(r.orch.session_locked_for_tests(CHAT));
    session_released(&r).await;
    r
}

#[test]
fn keeps_the_no_of_the_task_it_reruns() {
    run(async {
        let r = rerun_after("No").await;

        assert_eq!(r.asked(), 1);
        assert_eq!(r.deletes.get(), 0);
        r.close().await;
    });
}

#[test]
fn keeps_the_no_when_a_checkpoint_of_one_of_its_nodes_is_continued() {
    run(async {
        let r = setup(answered("No"));
        r.send().await;
        r.settle_only().await;
        let task = r.only();

        r.model.reset_script();
        put(&r.dir, "notes/a.txt", "before\n");
        // A node saves its checkpoints under its own run id.
        let id = format!("{}:n1", task.id);
        let mut store = TaskCheckpointStore::new(
            r.db.clone(),
            sb_js::path::join(&[&r.dir, "task-checkpoints.db"]),
        );
        store.initialize().unwrap();
        let store = Rc::new(store);
        let checkpoint = object(&[
            ("taskId", Value::from(id.as_str())),
            ("chatId", Value::from(CHAT)),
            ("userId", Value::from(SENDER)),
            ("channelType", Value::from("telegram")),
            ("lastUserMessage", Value::from("delete the old notes")),
            ("stage", Value::from("rolling")),
            ("timestamp", Value::Number(sb_rt::date_now())),
            ("touchedFiles", Value::Array(Vec::new())),
        ]);
        store
            .save(&Checkpoint::from_object(checkpoint))
            .await
            .unwrap();
        r.orch.set_task_checkpoint_store(store);
        let orch = r.orch.clone();
        let chat = CHAT.to_owned();
        let asker = Some(SENDER.to_owned());
        let resumed = sb_rt::start(orch.continue_from_checkpoint(chat, Some(id), asker)).await;
        let ReplayStart::Resumed { carried } = resumed else {
            panic!("not resumed");
        };
        wait_for("the replay's model calls", || r.model.chats.get() > 3).await;
        carried.await.unwrap();
        session_released(&r).await;

        assert_eq!(r.asked(), 1);
        assert_eq!(r.deletes.get(), 0);
        r.close().await;
    });
}

#[test]
fn asks_its_sender_after_a_yes() {
    run(async {
        let r = rerun_after("Yes").await;

        assert_eq!(r.asked(), 2);
        assert_eq!(r.deletes.get(), 2);
        r.close().await;
    });
}

// `/autonomous trust`.

async fn command(r: &Gate, args: &[&str]) -> String {
    let before = r.channel.sent_text.borrow().len();
    let deps = AutonomousCommandDeps {
        channel: r.channel.clone(),
        dm_policy: None,
        user_profile_store: None,
        identity_key: "key".to_owned(),
        default_enabled: false,
        default_hours: 24.0,
        heartbeat_loop: None,
        chat_work: r.chat_work.clone(),
    };
    let args = args.iter().map(|arg| (*arg).to_owned()).collect();
    run_autonomous_command(
        Rc::new(deps),
        CHAT.to_owned(),
        args,
        Some(SENDER.to_owned()),
    )
    .await
    .unwrap();
    r.channel.sent_text.borrow()[before].1.clone()
}

#[test]
fn shows_what_the_senders_own_yes_answers_earned_and_reset_clears_it() {
    run(async {
        let r = gate(GateOptions::default());
        assert_eq!(command(&r, &["trust"]).await, "No trust earned yet.");
        let id = r.task(SENDER);
        for name in ["1", "2", "3"] {
            r.existing(&format!("loose/{name}.txt"));
            delete(&r, &format!("loose/{name}.txt"), Extra::run(&id)).await;
        }
        r.tasks.complete(&id, &js("Done.")).unwrap();

        // `/deleting files nothing keeps a copy of.*3 yes in a row, approved up to 3 files/`
        let shown = command(&r, &["trust"]).await;
        assert!(
            shown.lines().any(|line| {
                line.split_once("deleting files nothing keeps a copy of")
                    .is_some_and(|(_, after)| {
                        after.contains("3 yes in a row, approved up to 3 files")
                    })
            }),
            "{shown}"
        );
        assert!(
            command(&r, &["trust", "reset"])
                .await
                .contains("Trust reset")
        );
        assert_eq!(command(&r, &["trust"]).await, "No trust earned yet.");
        r.run.close().await;
    });
}
