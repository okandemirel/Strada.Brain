//! `src/tasks/keepalive-rearm-after-retry.test.ts`: a mission whose keep-alive retry already
//! succeeded must not be re-armed.

#![allow(clippy::unwrap_used)]

mod executor_fakes;

use std::cell::Cell;
use std::rc::Rc;

use executor_fakes::{Fake, NoOrchestrator, advance, options, virtual_run, with};
use sb_contracts::AppError;
use sb_contracts::LocalFuture;
use sb_contracts::tasks::orchestrator_contract::IOrchestrator;
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_engine::agent_core::runner::agent_runner::{
    AgentRunRequest, AgentRunResult, AgentRunner, IOStrategy, RunnerMode, TerminalStatus,
};
use sb_js::jsre::RegExp;
use sb_rt::AbortController;
use sb_tasks::tasks::background_executor::{BackgroundExecutor, RunnerSource};

/// The run is the outage the smoke hit.
struct Outage;

impl RunnerSource for Outage {
    fn select(
        &self,
        _: &Rc<dyn IOrchestrator>,
        _: RunnerMode,
    ) -> Result<Rc<dyn AgentRunner>, AppError> {
        Ok(Rc::new(Outage))
    }
}

impl AgentRunner for Outage {
    fn run(
        &self,
        _: AgentRunRequest,
        _: Rc<dyn IOStrategy>,
    ) -> LocalFuture<'static, Result<AgentRunResult, AppError>> {
        Box::pin(async {
            Ok(AgentRunResult {
                status: TerminalStatus::parse("blocked").unwrap(),
                final_text: "".into(),
                final_summary: "The AI provider has been unreliable for this task.".into(),
                reason: Some("blocked:provider_unavailable".to_owned()),
                provider: "kimi".into(),
                model: None,
                catalog_version: "kimi:default".into(),
                assignment_version: 0.0,
                workspace_id: None,
                touched_files: Vec::new(),
                tool_trace: Vec::new(),
                verification_results: Vec::new(),
                review_findings: Vec::new(),
                artifacts: Vec::new(),
                usage: None,
                terminal_state: None,
                cancel_reason: None,
            })
        })
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

fn mission(id: &str, edit: impl FnOnce(&mut Task)) -> Task {
    with(id, |t| {
        t.title = "provider fallback".into();
        t.status = TaskStatus::Pending;
        t.prompt = "Run the provider fallback check and reply.".into();
        edit(t);
    })
}

fn root_of(fake: &Fake, id: &str) -> String {
    let mut row = fake.row(id);
    while let Some(parent) = row
        .as_ref()
        .and_then(|r| r.parent_id.clone())
        .and_then(|p| fake.row(&p))
    {
        row = Some(parent);
    }
    row.map_or_else(|| id.to_owned(), |r| r.id)
}

/// A task store with real retry lineage (parentId), whose retries complete.
fn task_store(rows: Vec<Task>) -> Rc<Fake> {
    let fake = Fake::new(rows);
    fake.stores.set(true);
    let seq = Cell::new(0);
    fake.handle(|h| {
        h.list_tasks = Some(Rc::new(|f, chat| {
            let rows = f.rows.borrow();
            rows.iter().filter(|r| r.chat_id == chat).cloned().collect()
        }));
        h.list_recoverable_tasks = Some(Rc::new(|f| {
            let rows = f.rows.borrow();
            rows.iter()
                .filter(|r| r.status == TaskStatus::Blocked)
                .cloned()
                .collect()
        }));
        h.find_lineage_root_id = Some(Rc::new(|f, id| Some(root_of(f, id))));
        h.find_latest_lineage_task = Some(Rc::new(|f, root| {
            let rows = f.rows.borrow().clone();
            let mut lineage: Vec<Task> = rows
                .into_iter()
                .filter(|r| root_of(f, &r.id) == root)
                .collect();
            lineage.sort_by(|a, b| b.created_at.total_cmp(&a.created_at));
            lineage.into_iter().next()
        }));
        // The keep-alive's retry: a continuation in the same lineage, which then succeeds.
        h.retry_task = Some(Rc::new(move |f, id| {
            let Some(parent) = f.row(id) else {
                return Ok(None);
            };
            seq.set(seq.get() + 1);
            let child = mission(&format!("task_retry_{}", seq.get()), |t| {
                t.parent_id = Some(parent.id.clone());
                t.prompt = parent.prompt.clone();
                t.status = TaskStatus::Completed;
                t.result = Some("provider fallback ok".into());
                t.created_at = sb_rt::date_now() + f64::from(seq.get());
            });
            f.rows.borrow_mut().push(child.clone());
            Ok(Some(child))
        }));
    });
    fake
}

/// `new BackgroundExecutor(..)` then `setTaskManager`, which arms the 90 s boot re-arm sweep.
fn boot(store: &Rc<Fake>) -> BackgroundExecutor {
    let mut opts = options(Rc::new(NoOrchestrator));
    opts.runners = Some(Rc::new(Outage));
    let executor = BackgroundExecutor::new(opts);
    executor.set_task_manager(store.clone());
    executor
}

fn blocked_with(store: &Fake, id: &str) -> Vec<String> {
    let blocks = store.calls_of("block").into_iter();
    blocks.filter(|c| c.id == id).map(|c| c.text).collect()
}

#[test]
fn does_not_re_arm_a_task_this_process_blocked_once_its_keep_alive_retry_has_completed() {
    virtual_run(async {
        let original = mission("task_original", |_| {});
        let store = task_store(vec![original.clone()]);
        let executor = boot(&store);

        executor
            .enqueue(
                original,
                AbortController::new().signal().clone(),
                Rc::new(|_| Ok(())),
            )
            .unwrap();
        advance(1_000.0).await;
        // The outage parks the mission with its keep-alive, as the smoke saw.
        let parked = store.row("task_original").unwrap();
        assert_eq!(parked.status, TaskStatus::Blocked);
        let result = parked.result.unwrap().to_string_lossy();
        assert!(
            RegExp::from_str(r"Auto-retry 1\/10 in ~30s", "")
                .unwrap()
                .test(&result.encode_utf16().collect::<Vec<_>>()),
            "{result}"
        );

        // The keep-alive fires and its retry completes.
        advance(35_000.0).await;
        assert_eq!(store.count("retry_task"), 1);

        // The boot sweep (90 s) and any retry it would arm (at most 60 s later).
        advance(200_000.0).await;
        assert_eq!(store.count("retry_task"), 1);
        assert!(
            !blocked_with(&store, "task_original")
                .iter()
                .any(|text| text.contains("re-armed after restart"))
        );
        executor.shutdown().await.unwrap();
    });
}

#[test]
fn after_a_real_restart_skips_a_blocked_task_whose_retry_in_the_lineage_completed() {
    virtual_run(async {
        // The previous process blocked the original and its retry completed; the row still says
        // blocked.
        let original = mission("task_original", |t| {
            t.status = TaskStatus::Blocked;
            t.result = Some("Transient failure — The AI provider has been unreliable for this task. Auto-retry 1/10 in ~30s.".into());
        });
        let retry = mission("task_retry", |t| {
            t.parent_id = Some("task_original".to_owned());
            t.status = TaskStatus::Completed;
            t.result = Some("provider fallback ok".into());
            t.created_at = 2.0;
        });
        let other = mission("task_other", |t| {
            t.chat_id = "cli-other".to_owned();
            t.prompt = "An unrelated mission that is still waiting.".into();
            t.status = TaskStatus::Blocked;
            t.result = Some(
                "Transient failure — All providers are in cooldown. Auto-retry 2/10 in ~60s."
                    .into(),
            );
        });
        let store = task_store(vec![original, retry, other]);
        let executor = boot(&store);

        advance(91_000.0 + 45_000.0).await;

        assert!(blocked_with(&store, "task_original").is_empty());
        // The sweep itself still works: a genuinely orphaned mission is re-armed.
        assert!(
            blocked_with(&store, "task_other")
                .iter()
                .any(|text| text.contains("re-armed after restart"))
        );
        executor.shutdown().await.unwrap();
    });
}

fn leaves_an_older_attempt_alone(status: TaskStatus, result: &'static str) {
    virtual_run(async move {
        let original = mission("task_original", |t| {
            t.status = TaskStatus::Blocked;
            t.result =
                Some("Transient failure — provider unavailable. Auto-retry 1/10 in ~30s.".into());
        });
        let newest = mission("task_newest", |t| {
            t.parent_id = Some("task_original".to_owned());
            t.status = status;
            t.result = Some(result.into());
            t.created_at = 2.0;
            t.updated_at = 2.0;
        });
        let store = task_store(vec![original, newest]);
        let executor = boot(&store);

        advance(300_000.0).await;

        assert_eq!(store.count("block"), 0);
        assert_eq!(store.count("retry_task"), 0);
        executor.shutdown().await.unwrap();
    });
}

#[test]
fn leaves_an_older_attempt_alone_when_the_newest_one_is_stopped_for_a_person_and_still_blocked() {
    leaves_an_older_attempt_alone(
        TaskStatus::Blocked,
        "MISSION STOPPED — needs you. Ten attempts did not get through.",
    );
}

#[test]
fn leaves_an_older_attempt_alone_when_the_newest_one_is_waiting_on_a_question() {
    leaves_an_older_attempt_alone(
        TaskStatus::Blocked,
        "Paused on a question for you. Reply here with your answer.",
    );
}

#[test]
fn leaves_an_older_attempt_alone_when_the_newest_one_is_stopped_and_recorded_as_failed() {
    leaves_an_older_attempt_alone(
        TaskStatus::Failed,
        "MISSION STOPPED — needs you. Ten attempts did not get through.",
    );
}
