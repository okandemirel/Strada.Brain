//! `src/tasks/background-executor.test.ts`: blocked worker results, budget attribution, the
//! goal:failed event, the inactivity watchdog, the reaper and shutdown.

#![allow(clippy::unwrap_used)]

mod bg;
mod executor_fakes;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use bg::{Lease, Leases, Mocks, commit_result, completed, js, wait_for};
use executor_fakes::{Fake, virtual_run};
use sb_budget::budget::budget_types::{BudgetSource, CostMetadata};
use sb_budget::daemon::budget::budget_tracker::{BudgetTracker, TrackerEntry, TrackerStorage};
use sb_contracts::agent_core::events::agent_event::ProgressInput;
use sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_contracts::agents::multi::workspace_lease_manager::{WorkspaceLease, WorkspaceLeaseKind};
use sb_contracts::agents::supervisor::supervisor_types::{
    WorkerRunMode, WorkerRunStatus, WorkerUsageEvent,
};
use sb_contracts::config::subsystem_config_types::DaemonBudgetConfig;
use sb_contracts::daemon::daemon_events::DaemonEvent;
use sb_contracts::daemon::daemon_types::TaskOrigin;
use sb_contracts::tasks::orchestrator_contract::IOrchestrator;
use sb_contracts::tasks::types::{
    TaskProgressKind, TaskProgressSignal, TaskProgressUpdate, TaskStatus,
};
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::runner::agent_runner::{AgentRunResult, TerminalStatus};
use sb_js::JsString;
use sb_rt::{AbortController, AbortReason, sleep};
use sb_tasks::tasks::background_executor::{
    BackgroundExecutor, LeaseSource, RunWallet, WorkerRunParams,
};
use sb_tasks::tasks::pending_question::{CAMPAIGN_QUESTION_NOTICE, GATE_QUESTION_NOTICE};
use sb_values::tasks::interruption::{SHUTDOWN_ABORT_REASON, system_interrupted};
use sb_workspace::agents::multi::workspace_lease_manager::WorkspaceLeaseRequest;

// ─── Helpers ────────────────────────────────────────────────────────────────

/// A `runWorkerTask` answer with this status, reason and visible text.
fn worker(status: TerminalStatus, reason: Option<&str>, text: &str) -> AgentRunResult {
    let mut result = bg::run_result(status, text);
    result.reason = reason.map(str::to_owned);
    result
}

fn blocked(reason: &str, text: &str) -> AgentRunResult {
    worker(TerminalStatus::Blocked, Some(reason), text)
}

/// An executor over a host without `evaluateSupervisorAdmission`.
fn plain(mocks: &Mocks, manager: &Rc<Fake>) -> BackgroundExecutor {
    bg::executor_with(mocks.options_without_admission(), manager)
}

/// `scheduleMissionKeepAlive` replaced by one that keeps the reason and answers true.
fn keep_reasons(executor: &BackgroundExecutor) -> Rc<RefCell<Vec<String>>> {
    let kept = Rc::new(RefCell::new(Vec::new()));
    let seen = kept.clone();
    executor.stub_methods(|m| {
        m.mission_keep_alive = Some(Rc::new(move |reason: &JsString| {
            seen.borrow_mut().push(reason.to_string_lossy());
            true
        }));
    });
    kept
}

fn settled(manager: &Fake) -> usize {
    manager.count("complete") + manager.count("fail")
}

fn shared_planning() -> sb_contracts::tasks::types::Task {
    bg::task_with(|t| t.force_shared_planning = Some(true))
}

/// The executor of a task whose lease commits as given, over a completing worker.
fn publishing(lease: &Rc<Lease>, manager: &Rc<Fake>) -> (Mocks, BackgroundExecutor) {
    let mocks = Mocks::new();
    mocks.runner.resolve_text("task done");
    let mut options = mocks.options();
    options.workspace_lease_manager = Some(Leases::of(lease));
    let executor = bg::executor_with(options, manager);
    (mocks, executor)
}

fn result_of(written: &[&str], conflicts: &[&str], removed: &[&str]) -> WorkspaceCommitResult {
    let owned = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect();
    let mut result = commit_result();
    result.written = owned(written);
    result.conflicts = owned(conflicts);
    result.removed = owned(removed);
    result
}

fn envelope_params(prompt: &str, task_run_id: &str, root: &str) -> WorkerRunParams {
    WorkerRunParams {
        mode: WorkerRunMode::Delegated,
        prompt: js(prompt),
        signal: AbortController::new().signal().clone(),
        on_progress: Rc::new(|_| Ok(())),
        chat_id: "chat1".into(),
        task_run_id: task_run_id.into(),
        channel_type: "web".into(),
        conversation_id: None,
        user_id: None,
        assigned_provider: None,
        assigned_model: None,
        attachments: None,
        user_content: None,
        on_usage: None,
        workspace_lease: None,
        workspace_source_root: Some(root.into()),
        workspace_policy: None,
        supervisor_mode: Some(sb_contracts::tasks::types::SupervisorMode::Off),
        goal_context: None,
        monitor_scope: None,
        child_budget: None,
    }
}

async fn envelope(
    executor: &BackgroundExecutor,
    mocks: &Mocks,
    params: WorkerRunParams,
) -> sb_tasks::tasks::background_executor::WorkerRunOutput {
    let orchestrator: Rc<dyn IOrchestrator> = Rc::new(bg::Orchestrator {
        admitter: Some(mocks.admit.clone()),
    });
    executor
        .clone()
        .run_worker_envelope(orchestrator, params)
        .await
        .unwrap()
}

/// A lease whose root differs from its path, as `{ path, leaseRoot }`.
struct Rooted {
    root: String,
    path: String,
    commit: WorkspaceCommitResult,
    releases: Cell<usize>,
}

struct RootedSource(Rc<Rooted>);

impl LeaseSource for RootedSource {
    fn acquire_lease(
        &self,
        _: WorkspaceLeaseRequest,
    ) -> LocalFuture<'static, Result<Rc<dyn WorkspaceLease>, AppError>> {
        let lease: Rc<dyn WorkspaceLease> = self.0.clone();
        Box::pin(std::future::ready(Ok(lease)))
    }
    fn dispose(&self) -> LocalFuture<'static, Result<(), AppError>> {
        Box::pin(std::future::ready(Ok(())))
    }
}

#[async_trait::async_trait(?Send)]
impl WorkspaceLease for Rooted {
    fn id(&self) -> String {
        "lease-kept".into()
    }
    fn kind(&self) -> WorkspaceLeaseKind {
        WorkspaceLeaseKind::TempCopy
    }
    fn source_root(&self) -> String {
        self.root.clone()
    }
    fn lease_root(&self) -> String {
        self.root.clone()
    }
    fn path(&self) -> String {
        self.path.clone()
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
        Ok(self.commit.clone())
    }
    async fn release(&self) -> Result<(), AppError> {
        self.releases.set(self.releases.get() + 1);
        Ok(())
    }
}

/// A lease folder under a fresh temporary root, with these files.
fn lease_dir(
    name: &str,
    files: &[(&str, &str)],
    commit: WorkspaceCommitResult,
) -> (sb_replay::TempDir, Rc<Rooted>) {
    let root = sb_replay::TempDir::new().unwrap();
    let path = root.join(name);
    for (file, text) in files {
        let full = std::path::Path::new(&path).join(file);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, text).unwrap();
    }
    let lease = Rc::new(Rooted {
        root: root.path().to_owned(),
        path,
        commit,
        releases: Cell::new(0),
    });
    (root, lease)
}

fn read(lease: &Rooted, file: &str) -> Option<String> {
    std::fs::read_to_string(format!("{}/{file}", lease.path)).ok()
}

fn exists(lease: &Rooted, file: &str) -> bool {
    std::path::Path::new(&format!("{}/{file}", lease.path)).exists()
}

/// The host and executor of a task run whose lease is `lease`.
fn over_rooted(lease: &Rc<Rooted>, manager: Option<&Rc<Fake>>) -> (Mocks, BackgroundExecutor) {
    let mocks = Mocks::new();
    mocks.runner.resolve_text("task done");
    let mut options = mocks.options();
    options.workspace_lease_manager = Some(Rc::new(RootedSource(lease.clone())));
    let executor = BackgroundExecutor::new(options);
    if let Some(manager) = manager {
        executor.set_task_manager(manager.clone());
    }
    (mocks, executor)
}

// ─── Blocked worker results ─────────────────────────────────────────────────

#[test]
fn a_transient_block_is_continued_not_parked_for_ever_codex_2026_09_11_m_1() {
    virtual_run(async {
        let mocks = Mocks::new();
        mocks
            .runner
            .resolve(blocked("blocked:provider_unavailable", ""));
        let manager = bg::manager();
        let executor = BackgroundExecutor::new(mocks.options_without_admission());
        let kept = keep_reasons(&executor);
        executor.set_task_manager(manager.clone());

        bg::enqueue(&executor, bg::test_task());
        wait_for("the keep-alive", || !kept.borrow().is_empty()).await;
        assert_eq!(*kept.borrow(), ["blocked:provider_unavailable"]);

        assert_eq!(manager.count("block"), 0);
        assert_eq!(manager.count("fail"), 0);
    });
}

#[test]
fn a_worker_learns_its_deletions_were_declined_so_it_stops_repeating_them_measured_live_2026_09_12()
{
    virtual_run(async {
        let lease = Lease::new("lease-d", "/tmp/strada-workspaces/task-d");
        lease.commits_as(result_of(
            &["Assets/A.cs"],
            &[],
            &[
                "Assets/Art/Generated/lantern_frame.png.meta",
                "Assets/Scenes/Greenhouse.unity",
            ],
        ));
        let mocks = Mocks::new();
        mocks.runner.resolve_text("Done");
        let mut options = mocks.options_without_admission();
        options.workspace_lease_manager = Some(Leases::of(&lease));
        let executor = BackgroundExecutor::new(options);

        let result = envelope(
            &executor,
            &mocks,
            envelope_params("Do the thing", "task_decl", "/tmp/parent-workspace"),
        )
        .await;

        let output = result.output.to_string_lossy();
        assert!(output.contains("PUBLICATION NOTE"), "{output}");
        assert!(output.contains("lantern_frame.png.meta"), "{output}");
        assert!(
            output.contains("instead of deleting them again"),
            "{output}"
        );
        // A declined deletion is by design: the run still succeeded.
        assert_eq!(
            result.worker_result.unwrap().status,
            WorkerRunStatus::Completed
        );
    });
}

#[test]
fn a_task_whose_workspace_did_not_publish_is_failed_and_its_lease_kept_codex_2026_09_11_o_1_o_2() {
    virtual_run(async {
        let releases = Rc::new(Cell::new(0));
        let run = async |commit: Result<WorkspaceCommitResult, AppError>| -> Rc<Fake> {
            let lease = Lease::new("lease-y", "/tmp/strada-workspaces/task-y");
            lease.commit_with(move || std::future::ready(commit.clone()));
            let released = releases.clone();
            lease.release_with(move || {
                released.set(released.get() + 1);
                Ok(())
            });
            let manager = bg::manager();
            let (_mocks, executor) = publishing(&lease, &manager);
            // forceSharedPlanning makes the TASK own the lease, so the commit is the outer
            // path's.
            bg::enqueue(&executor, shared_planning());
            wait_for("a terminal", || settled(&manager) > 0).await;
            manager
        };

        // The commit threw: the work exists only in the lease.
        let threw = run(Err(AppError::new("EIO"))).await;
        assert!(threw.count("fail") > 0);
        assert!(
            threw.texts("fail")[0]
                .to_lowercase()
                .contains("publication failed")
        );
        assert_eq!(releases.get(), 0);

        // Everything conflicted and nothing was written: the project has none of it.
        let conflicted = run(Ok(result_of(&[], &["Assets/Player.cs"], &[]))).await;
        assert!(conflicted.count("fail") > 0);
        assert_eq!(releases.get(), 0);

        // A clean publication completes and releases.
        let clean = run(Ok(result_of(&["Assets/Player.cs"], &[], &[]))).await;
        assert!(clean.count("complete") > 0);
        assert_eq!(releases.get(), 1);

        // ...and a DECLINED DELETION reaches the person here too.
        let declined = run(Ok(result_of(
            &["Assets/Player.cs"],
            &[],
            &["Assets/Old.cs"],
        )))
        .await;
        assert!(declined.count("complete") > 0);
        assert!(declined.texts("complete")[0].contains("PUBLICATION NOTE"));
        assert!(declined.texts("complete")[0].contains("Assets/Old.cs"));
    });
}

#[test]
fn a_task_is_announced_completed_only_after_its_work_is_published_codex_2026_09_12_p_6() {
    virtual_run(async {
        let run = async |lost: bool| -> (Rc<Fake>, Vec<String>) {
            let lease = Lease::new("lease-p6", "/tmp/strada-workspaces/task-p6");
            let manager = bg::manager();
            let order = Rc::new(RefCell::new(Vec::<String>::new()));
            {
                let order = order.clone();
                let manager = manager.clone();
                lease.commit_with(move || {
                    let order = order.clone();
                    let manager = manager.clone();
                    async move {
                        if !lost {
                            sleep(20.0).await; // publication takes time
                        }
                        assert_eq!(settled(&manager), 0, "announced before the commit");
                        order.borrow_mut().push("commit".into());
                        if lost {
                            return Err(AppError::new("EIO"));
                        }
                        Ok(result_of(&["Assets/Player.cs"], &[], &[]))
                    }
                });
            }
            let (_mocks, executor) = publishing(&lease, &manager);
            bg::enqueue(&executor, shared_planning());
            wait_for("a terminal", || settled(&manager) > 0).await;
            bg::settle().await;
            let mut order = order.borrow().clone();
            order.extend(
                manager
                    .calls
                    .borrow()
                    .iter()
                    .filter(|c| c.method == "complete" || c.method == "fail")
                    .map(|c| c.method.to_owned()),
            );
            (manager, order)
        };

        let (published, order) = run(false).await;
        assert!(published.count("complete") > 0);
        assert_eq!(order, ["commit", "complete"]);

        // ...and a publication that failed leaves exactly ONE terminal: the failure.
        let (lost, order) = run(true).await;
        assert_eq!(lost.count("complete"), 0);
        assert_eq!(order, ["commit", "fail"]);
    });
}

#[test]
fn a_conflict_that_could_not_be_preserved_is_a_publication_loss_not_a_success_codex_2026_09_12_q_8()
{
    virtual_run(async {
        let lease = Lease::new("lease-q8", "/tmp/strada-workspaces/task-q8");
        lease.commits_as(result_of(&["Assets/A.cs"], &["Assets/B.cs"], &[]));
        let manager = bg::manager();
        let (_mocks, executor) = publishing(&lease, &manager);
        bg::enqueue(&executor, shared_planning());

        wait_for("a terminal", || settled(&manager) > 0).await;

        assert_eq!(manager.count("complete"), 0);
        assert!(manager.texts("fail")[0].contains("ONLY in the workspace"));
        assert_eq!(lease.releases.get(), 0); // the lease is kept for salvage
    });
}

#[test]
fn a_lease_kept_for_salvage_drops_its_engine_cache_and_keeps_its_work_2026_11_18() {
    virtual_run(async {
        let (_root, lease) = lease_dir(
            "task-kept",
            &[
                ("Library/cache.bin", "cache"),
                ("Assets/B.cs", "class B {}"),
            ],
            result_of(&["Assets/A.cs"], &["Assets/B.cs"], &[]),
        );
        let manager = bg::manager();
        let (_mocks, executor) = over_rooted(&lease, Some(&manager));
        bg::enqueue(&executor, shared_planning());

        wait_for("a terminal", || settled(&manager) > 0).await;
        wait_for("the cache to go", || !exists(&lease, "Library")).await;

        assert_eq!(lease.releases.get(), 0);
        assert!(!exists(&lease, "Library"));
        assert_eq!(read(&lease, "Assets/B.cs").as_deref(), Some("class B {}"));
    });
}

#[test]
fn a_worker_envelopes_kept_lease_drops_its_engine_cache_too_2026_11_18() {
    virtual_run(async {
        let (_root, lease) = lease_dir(
            "task-node",
            &[
                ("Library/cache.bin", "cache"),
                ("Assets/B.cs", "class B {}"),
            ],
            result_of(&[], &["Assets/B.cs"], &[]),
        );
        let (mocks, executor) = over_rooted(&lease, None);
        mocks.runner.resolve_text("ok");

        envelope(
            &executor,
            &mocks,
            envelope_params("node", "task_kept:node1", "/tmp/parent-workspace"),
        )
        .await;

        assert_eq!(lease.releases.get(), 0);
        assert!(!exists(&lease, "Library"));
        assert_eq!(read(&lease, "Assets/B.cs").as_deref(), Some("class B {}"));
    });
}

const FRAME: &str = "Recordings/playmode/frame_s00_00012.png";
const MARKER: &str = "Recordings/playmode/.strada-recording";

fn recorder_frame_envelope(marked: bool) {
    virtual_run(async move {
        let mut files = vec![(FRAME, "frame")];
        if marked {
            files.push((MARKER, "Written by Strada.MCP\n"));
        }
        let mut commit = result_of(&["Assets/A.cs"], &[FRAME], &[]);
        commit.quarantined = 1.0;
        let (_root, lease) = lease_dir("task-node", &files, commit);
        let (mocks, executor) = over_rooted(&lease, None);
        mocks.runner.resolve_text("ok");

        envelope(
            &executor,
            &mocks,
            envelope_params("node", "task_rec:node1", "/tmp/parent-workspace"),
        )
        .await;

        if marked {
            assert!(lease.releases.get() > 0);
        } else {
            assert_eq!(lease.releases.get(), 0);
        }
    });
}

#[test]
fn a_worker_envelope_releases_a_lease_whose_only_conflict_is_a_recorder_frame_by_the_recorders_marker()
 {
    recorder_frame_envelope(true);
}

#[test]
fn a_worker_envelope_keeps_a_lease_whose_only_conflict_is_a_recorder_frame_by_the_recorders_marker()
{
    recorder_frame_envelope(false);
}

#[test]
fn a_task_lease_whose_only_conflict_is_a_marked_recorder_frame_completes_and_is_released() {
    virtual_run(async {
        let mut commit = result_of(&["Assets/A.cs"], &[FRAME], &[]);
        commit.quarantined = 1.0;
        let (_root, lease) = lease_dir(
            "task-rec",
            &[(FRAME, "frame"), (MARKER, "Written by Strada.MCP\n")],
            commit,
        );
        let manager = bg::manager();
        let (_mocks, executor) = over_rooted(&lease, Some(&manager));
        bg::enqueue(&executor, shared_planning());

        wait_for("a terminal", || settled(&manager) > 0).await;

        assert_eq!(manager.count("fail"), 0);
        assert!(manager.count("complete") > 0);
    });
}

#[test]
fn a_cancel_that_lands_while_the_workspace_publishes_is_still_a_cancel_codex_2026_09_12_q_8() {
    virtual_run(async {
        let cancel = AbortController::new();
        let lease = Lease::new("lease-q8b", "/tmp/strada-workspaces/task-q8b");
        {
            // The cancel arrives while the commit is still running.
            let cancel = cancel.clone();
            lease.commit_with(move || {
                cancel.abort(AbortReason::Other("This operation was aborted".into()));
                std::future::ready(Ok(result_of(&["Assets/A.cs"], &[], &[])))
            });
        }
        let manager = bg::manager();
        let (_mocks, executor) = publishing(&lease, &manager);
        executor
            .enqueue(
                shared_planning(),
                cancel.signal().clone(),
                Rc::new(|_| Ok(())),
            )
            .unwrap();

        // The lease published and was released, and nothing was written over the cancel.
        wait_for("the release", || lease.releases.get() > 0).await;
        sleep(50.0).await;

        assert_eq!(settled(&manager), 0);
    });
}

#[test]
fn an_escalated_keep_alive_is_not_overwritten_by_the_block_that_triggered_it_codex_2026_09_11_o_14()
{
    virtual_run(async {
        let mocks = Mocks::new();
        mocks
            .runner
            .resolve(blocked("blocked:provider_unavailable", ""));
        let manager = bg::manager();
        let executor = BackgroundExecutor::new(mocks.options_without_admission());
        let replaced = executor.clone();
        executor.stub_methods(|m| {
            m.mission_keep_alive = Some(Rc::new(move |_: &JsString| {
                replaced.set_keep_alive_escalated_for_tests(true);
                false
            }));
        });
        executor.set_task_manager(manager.clone());

        bg::enqueue(&executor, bg::test_task());
        wait_for("the escalation", || {
            executor.keep_alive_escalated_for_tests()
        })
        .await;
        bg::settle().await;

        assert_eq!(manager.count("block"), 0);
        assert_eq!(manager.count("complete"), 0);
    });
}

#[test]
fn a_block_that_is_waiting_on_a_person_is_parked_not_retried_codex_2026_09_11_m_1() {
    virtual_run(async {
        let mocks = Mocks::new();
        mocks.runner.resolve(blocked(
            "Paused on a question: which palette should the HUD use?",
            "",
        ));
        let manager = bg::manager();
        let executor = BackgroundExecutor::new(mocks.options_without_admission());
        let kept = keep_reasons(&executor);
        executor.set_task_manager(manager.clone());

        bg::enqueue(&executor, bg::test_task());
        wait_for("the block", || manager.count("block") > 0).await;

        assert!(kept.borrow().is_empty());
    });
}

fn a_run_that_asked(reason: &'static str) {
    virtual_run(async move {
        // Longer than the 160 characters a "Transient failure" kept of it.
        let question = "**Clarification needed:** the design names two progression systems and they cannot both be built\n\n\
            Which one unlocks new tree species in the orchard game?\n\n\
            1. Seeds earned per harvest *(recommended)*\n2. A fixed order tied to the season number";
        let mocks = Mocks::new();
        mocks.runner.resolve(blocked(reason, question));
        let manager = bg::manager();
        let executor = plain(&mocks, &manager);

        bg::enqueue(
            &executor,
            bg::task_with(|t| t.origin = Some(TaskOrigin::User)),
        );
        wait_for("the block", || manager.count("block") > 0).await;
        bg::settle().await;

        assert_eq!(manager.ids("block"), ["task_test123"]);
        assert_eq!(manager.texts("block"), [question]);
        let notices = manager.calls_of("append_task_notice");
        assert!(notices.iter().any(|c| c.id == "task_test123"
            && c.text
                == "Paused on a question for you. Reply here with your answer and the work continues."));
    });
}

#[test]
fn a_run_that_asked_waits_for_the_answer_with_the_whole_question_shown_not_retried_blocked_question()
 {
    a_run_that_asked("blocked:question");
}

#[test]
fn a_run_that_asked_waits_for_the_answer_with_the_whole_question_shown_not_retried_blocked_ask_user()
 {
    a_run_that_asked("blocked:ask_user");
}

#[test]
fn a_campaign_sprints_question_asks_for_no_reply_since_the_campaign_resubmits_it() {
    virtual_run(async {
        let mocks = Mocks::new();
        mocks
            .runner
            .resolve(blocked("blocked:question", "Which one?"));
        let manager = bg::manager();
        let executor = plain(&mocks, &manager);

        bg::enqueue(
            &executor,
            bg::task_with(|t| {
                t.origin = Some(TaskOrigin::User);
                t.campaign_id = Some("campaign-1".into());
            }),
        );
        wait_for("the notice", || manager.count("append_task_notice") > 0).await;

        assert!(manager.calls_of("append_task_notice").iter().any(|c| {
            c.id == "task_test123"
                && c.text
                    == "Paused on a question. This campaign sprint does not wait for a reply; a retried attempt is told to decide for itself."
        }));
    });
}

fn a_campaign_sprint_asked_to_resume(reason: &'static str) {
    virtual_run(async move {
        let mocks = Mocks::new();
        mocks
            .runner
            .resolve(worker(TerminalStatus::Failed, Some(reason), "stopped"));
        let manager = bg::manager();
        let executor = plain(&mocks, &manager);

        bg::enqueue(
            &executor,
            bg::task_with(|t| {
                t.origin = Some(TaskOrigin::User);
                t.campaign_id = Some("campaign-1".into());
            }),
        );
        wait_for("the failure", || manager.count("fail") > 0).await;
        bg::settle().await;

        assert_eq!(manager.ids("append_task_notice"), ["task_test123"]);
        assert_eq!(
            manager.texts("append_task_notice"),
            [CAMPAIGN_QUESTION_NOTICE]
        );
    });
}

#[test]
fn a_campaign_sprint_asked_to_resume_blocked_ask_user_is_not_told_to_reply() {
    a_campaign_sprint_asked_to_resume("blocked:ask_user");
}

#[test]
fn a_campaign_sprint_asked_to_resume_blocked_ask_user_after_repeated_gate_failures_is_not_told_to_reply()
 {
    a_campaign_sprint_asked_to_resume("blocked:ask_user after repeated gate failures");
}

#[test]
fn a_persons_own_run_stopped_by_a_gate_is_asked_for_guidance_not_for_an_answer() {
    virtual_run(async {
        let mocks = Mocks::new();
        mocks.runner.resolve(worker(
            TerminalStatus::Failed,
            Some("blocked:ask_user after repeated gate failures"),
            "stopped",
        ));
        let manager = bg::manager();
        let executor = plain(&mocks, &manager);

        bg::enqueue(
            &executor,
            bg::task_with(|t| t.origin = Some(TaskOrigin::User)),
        );
        wait_for("the failure", || manager.count("fail") > 0).await;
        bg::settle().await;

        assert_eq!(manager.ids("append_task_notice"), ["task_test123"]);
        assert_eq!(manager.texts("append_task_notice"), [GATE_QUESTION_NOTICE]);
    });
}

#[test]
fn a_daemons_own_question_promises_no_reply_that_would_be_read() {
    virtual_run(async {
        let mocks = Mocks::new();
        mocks
            .runner
            .resolve(blocked("blocked:question", "Which one?"));
        let manager = bg::manager();
        let executor = plain(&mocks, &manager);

        bg::enqueue(
            &executor,
            bg::task_with(|t| t.origin = Some(TaskOrigin::Daemon)),
        );
        wait_for("the block", || manager.count("block") > 0).await;
        bg::settle().await;

        assert_eq!(manager.ids("block"), ["task_test123"]);
        assert_eq!(manager.texts("block"), ["Which one?"]);
        assert_eq!(manager.count("append_task_notice"), 0);
    });
}

#[test]
fn a_retried_block_keeps_the_measured_condition_not_the_bare_tag_codex_2026_09_17_3() {
    virtual_run(async {
        let mocks = Mocks::new();
        mocks.runner.resolve(blocked(
            "blocked",
            "NOT DELIVERED — save/load was never verified",
        ));
        let manager = bg::manager();
        let executor = BackgroundExecutor::new(mocks.options_without_admission());
        let kept = keep_reasons(&executor);
        executor.set_task_manager(manager.clone());

        bg::enqueue(&executor, bg::test_task());
        wait_for("the keep-alive", || !kept.borrow().is_empty()).await;
        bg::settle().await;
        let kept = kept.borrow().clone();
        assert_eq!(kept.len(), 1);

        assert!(kept[0].contains("NOT DELIVERED"), "{kept:?}");
        assert_ne!(kept[0], "blocked");
    });
}

#[test]
fn marks_the_root_task_blocked_when_a_worker_returns_blocked() {
    virtual_run(async {
        let mocks = Mocks::new();
        let mut result = blocked("Need a fresh diagnosis", "Checkpoint");
        result.final_summary = js("Need a fresh diagnosis");
        mocks.runner.resolve(result);
        let manager = bg::manager();
        let executor = plain(&mocks, &manager);

        bg::enqueue(&executor, bg::test_task());

        wait_for("the block", || {
            manager
                .calls_of("block")
                .iter()
                .any(|c| c.id == "task_test123" && c.text == "Need a fresh diagnosis")
        })
        .await;
        assert_eq!(manager.count("complete"), 0);
        assert_eq!(manager.count("fail"), 0);
    });
}

#[test]
fn blocks_with_the_question_the_worker_asked_not_the_tag_for_asking() {
    virtual_run(async {
        let question = "UNITY_PROJECT_PATH points at Orchardkeep but the open editor has Tidewell loaded. Which should I build?";
        let mocks = Mocks::new();
        mocks.runner.resolve(blocked("blocked:ask_user", question));
        let manager = bg::manager();
        let executor = plain(&mocks, &manager);

        bg::enqueue(&executor, bg::test_task());

        wait_for("the block", || {
            manager
                .calls_of("block")
                .iter()
                .any(|c| c.id == "task_test123" && c.text == question)
        })
        .await;
    });
}

#[test]
fn marks_decomposed_tasks_blocked_when_a_child_worker_returns_blocked() {
    virtual_run(async {
        let text = "Verifier loop needs external diagnosis";
        let mocks = Mocks::new();
        let mut result = blocked(text, text);
        result.touched_files = vec!["Assets/Game/GameController.cs".into()];
        mocks.runner.resolve(result);
        let manager = bg::manager();
        let executor = plain(&mocks, &manager);

        bg::enqueue(
            &executor,
            bg::task_with(|t| t.goal_tree = Some(bg::goal_tree())),
        );

        wait_for("the block", || {
            manager
                .calls_of("block")
                .iter()
                .any(|c| c.id == "task_test123" && c.text.contains(text))
        })
        .await;
        assert_eq!(manager.count("complete"), 0);
    });
}

// ─── Agent budget attribution and daemon budget tracking ────────────────────

type Recorded = (f64, BudgetSource, CostMetadata);

#[derive(Default)]
struct Unified {
    records: RefCell<Vec<Recorded>>,
}

impl RunWallet for Unified {
    fn reserve_if_affordable(
        &self,
        _: f64,
        _: BudgetSource,
        _: Option<&str>,
    ) -> Result<Option<String>, AppError> {
        Ok(Some("attribution-reservation".into()))
    }
    fn release(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn get_task_reservation_usd(&self) -> Result<f64, AppError> {
        Ok(0.25)
    }
    fn is_global_exceeded(&self, _: Option<&str>) -> Result<bool, AppError> {
        Err(AppError::new("isGlobalExceeded is not a function"))
    }
    fn answers_can_spend(&self) -> bool {
        false
    }
    fn can_spend(&self, _: f64, _: BudgetSource, _: Option<&str>) -> Result<bool, AppError> {
        Err(AppError::new("canSpend is not a function"))
    }
    fn record_cost(
        &self,
        cost: f64,
        source: BudgetSource,
        metadata: &CostMetadata,
    ) -> Result<(), AppError> {
        self.records
            .borrow_mut()
            .push((cost, source, metadata.clone()));
        Ok(())
    }
}

/// `runBackgroundTask` that reports one usage of 100k in and 50k out.
fn reporting_usage(mocks: &Mocks) {
    mocks.runner.answer_with(|run| async move {
        if let Some(on_usage) = &run.request.on_usage {
            on_usage(WorkerUsageEvent {
                provider: "claude".into(),
                model: None,
                input_tokens: 100_000.0,
                output_tokens: 50_000.0,
                cache_creation_input_tokens: None,
                cache_read_input_tokens: None,
            })?;
        }
        Ok(completed("task done"))
    });
}

#[test]
fn an_agents_task_spends_the_agents_allowance_not_ordinary_chat_spend() {
    virtual_run(async {
        let mocks = Mocks::new();
        reporting_usage(&mocks);
        let executor = BackgroundExecutor::new(mocks.options());
        let unified = Rc::new(Unified::default());
        executor.set_unified_budget_manager(unified.clone());
        let manager = bg::manager();
        executor.set_task_manager(manager.clone());

        bg::enqueue(
            &executor,
            bg::task_with(|t| t.agent_id = Some("agent_7".into())),
        );
        wait_for("complete", || manager.count("complete") > 0).await;

        assert!(unified.records.borrow().iter().any(|(_, source, m)| {
            *source == BudgetSource::Agent
                && m.agent_id.as_deref() == Some("agent_7")
                && m.tokens_in == Some(100_000.0)
                && m.tokens_out == Some(50_000.0)
        }));
        // Guard: a task with no agent is still chat spend.
        unified.records.borrow_mut().clear();
        bg::enqueue(&executor, bg::test_task());
        wait_for("a recorded cost", || !unified.records.borrow().is_empty()).await;
        assert_eq!(unified.records.borrow()[0].1, BudgetSource::Chat);
    });
}

#[derive(Default)]
struct Tracked(RefCell<Vec<TrackerEntry>>);

impl TrackerStorage for Tracked {
    fn insert_budget_entry(&self, entry: TrackerEntry) -> Result<(), AppError> {
        self.0.borrow_mut().push(entry);
        Ok(())
    }
    fn sum_budget_since(&self, _: f64) -> Result<f64, AppError> {
        Ok(0.0)
    }
    fn sum_budget_for_source(&self, _: &str, _: f64) -> Result<f64, AppError> {
        Ok(0.0)
    }
    fn set_daemon_state(&self, _: &str, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn get_daemon_state(&self, _: &str) -> Result<Option<String>, AppError> {
        Ok(None)
    }
}

#[test]
fn records_cost_for_daemon_origin_tasks_from_background_usage_callbacks() {
    virtual_run(async {
        let mocks = Mocks::new();
        reporting_usage(&mocks);
        let executor = BackgroundExecutor::new(mocks.options());
        let tracked = Rc::new(Tracked::default());
        executor.set_daemon_budget_tracker(Rc::new(BudgetTracker::new(
            tracked.clone(),
            DaemonBudgetConfig {
                daily_budget_usd: None,
                warn_pct: 0.8,
                limit_scope: None,
            },
        )));
        let manager = bg::manager();
        executor.set_task_manager(manager.clone());

        bg::enqueue(
            &executor,
            bg::task_with(|t| {
                t.origin = Some(TaskOrigin::Daemon);
                t.trigger_name = Some("nightly-review".into());
            }),
        );

        wait_for("complete", || manager.count("complete") > 0).await;

        assert_eq!(manager.count("fail"), 0);
        assert!(tracked.0.borrow().iter().any(|e| {
            e.model.as_deref() == Some("claude")
                && e.tokens_in == Some(100_000.0)
                && e.tokens_out == Some(50_000.0)
                && e.trigger_name.as_deref() == Some("nightly-review")
        }));
    });
}

// ─── goal:failed event emission ─────────────────────────────────────────────

#[test]
fn emits_goal_failed_event_when_direct_worker_fails_and_task_has_goal_tree() {
    virtual_run(async {
        let tree = bg::goal_tree();
        let root = tree.root_id.clone();
        let mocks = Mocks::new();
        mocks.runner.reject("Node failed");

        let events = Rc::new(RefCell::new(Vec::<(String, DaemonEvent)>::new()));
        let bus = sb_rt::Bus::<DaemonEvent>::new(|_| {}, sb_rt::date_now);
        for name in ["goal:started", "goal:complete", "goal:failed"] {
            let events = events.clone();
            let listener: sb_rt::BusListener<DaemonEvent> = Rc::new(move |event| {
                events.borrow_mut().push((name.to_owned(), event.clone()));
                sb_rt::Handled::Done(Ok(()))
            });
            bus.on(name, &listener);
        }
        let mut options = mocks.options();
        options.daemon_event_bus = Some(bus);
        let manager = bg::manager();
        let executor = bg::executor_with(options, &manager);

        bg::enqueue(&executor, bg::task_with(|t| t.goal_tree = Some(tree)));

        wait_for("the failure", || {
            manager
                .calls_of("fail")
                .iter()
                .any(|c| c.id == "task_test123" && c.text == "Node failed")
        })
        .await;
        bg::settle().await;

        assert_eq!(manager.count("complete"), 0);

        // goal:failed came through the catch path (the task has a tree).
        let events = events.borrow();
        assert!(events.iter().any(|(name, event)| {
            name == "goal:failed"
                && matches!(event, DaemonEvent::GoalFailed(e)
                    if e.root_id == root
                        && e.error.to_string_lossy() == "Node failed"
                        && e.failure_count.is_finite()
                        && e.timestamp.is_finite())
        }));
        // goal:complete was not emitted.
        assert!(events.iter().all(|(name, _)| name != "goal:complete"));
    });
}

// ─── Task inactivity timeout ────────────────────────────────────────────────

/// `runBackgroundTask` that rejects with `message` when its signal aborts, after `note`.
fn hanging_on_abort(mocks: &Mocks, message: &'static str, note: impl Fn() + 'static) {
    let note: Rc<dyn Fn()> = Rc::new(note);
    mocks.runner.answer_with(move |run| {
        let stopped: sb_rt::Task<()> = sb_rt::Task::pending();
        let signal = run.signal();
        {
            let stopped = stopped.clone();
            let note = note.clone();
            signal.add_listener(move |_| {
                note();
                stopped.settle(());
                Ok(())
            });
        }
        async move {
            stopped.await;
            Err(AppError::new(message))
        }
    });
}

fn inactivity_executor(
    mocks: &Mocks,
    timeout: f64,
    stream: Option<f64>,
    manager: &Rc<Fake>,
) -> BackgroundExecutor {
    let mut options = mocks.options();
    options.task_inactivity_timeout_ms = Some(timeout);
    options.stream_initial_timeout_ms = stream;
    bg::executor_with(options, manager)
}

#[test]
fn aborts_a_task_that_reports_no_progress_within_the_inactivity_window() {
    virtual_run(async {
        let mocks = Mocks::new();
        let saw_abort = Rc::new(Cell::new(false));
        {
            let saw = saw_abort.clone();
            hanging_on_abort(&mocks, "aborted", move || saw.set(true));
        }
        let manager = bg::manager();
        let executor = inactivity_executor(&mocks, 120.0, None, &manager);

        bg::enqueue(&executor, bg::test_task());

        let started = sb_rt::date_now();
        wait_for("the abort", || saw_abort.get()).await;
        assert!(sb_rt::date_now() - started < 3000.0);
    });
}

#[test]
fn emits_a_terminal_block_when_the_inactivity_watchdog_aborts_a_hung_task_bug_7() {
    virtual_run(async {
        let mocks = Mocks::new();
        hanging_on_abort(&mocks, "This operation was aborted", || {});
        let manager = bg::manager();
        let executor = inactivity_executor(&mocks, 120.0, None, &manager);

        // No external abort: the only thing that can stop this task is the watchdog.
        bg::enqueue(&executor, bg::test_task());

        wait_for("the block", || manager.count("block") > 0).await;
        bg::settle().await;
        assert_eq!(manager.count("block"), 1);
        assert!(
            manager.texts("block")[0]
                .to_lowercase()
                .contains("progress")
        );
        assert_eq!(manager.count("complete"), 0);
    });
}

#[test]
fn does_not_emit_a_terminal_when_the_user_cancels_external_abort_stays_silent() {
    virtual_run(async {
        let mocks = Mocks::new();
        hanging_on_abort(&mocks, "This operation was aborted", || {});
        let manager = bg::manager();
        // A large window, so only the external cancel can stop the task.
        let executor = inactivity_executor(&mocks, 100_000.0, None, &manager);

        let external = bg::enqueue(&executor, bg::test_task());
        sleep(30.0).await;
        external
            .controller
            .abort(AbortReason::Other("This operation was aborted".into()));

        sleep(60.0).await;
        assert_eq!(manager.count("block"), 0);
        assert_eq!(manager.count("fail"), 0);
        assert_eq!(manager.count("complete"), 0);
    });
}

/// Six updates 60ms apart, unless the signal aborts; the flag says whether it did.
fn ticking(mocks: &Mocks, update: TaskProgressUpdate) -> (Rc<Cell<bool>>, Rc<Cell<usize>>) {
    let aborted = Rc::new(Cell::new(false));
    let ticks = Rc::new(Cell::new(0));
    {
        let (aborted, ticks) = (aborted.clone(), ticks.clone());
        mocks.runner.answer_with(move |run| {
            let signal = run.signal();
            {
                let aborted = aborted.clone();
                signal.add_listener(move |_| {
                    aborted.set(true);
                    Ok(())
                });
            }
            let (ticks, update) = (ticks.clone(), update.clone());
            async move {
                for _ in 0..6 {
                    if signal.aborted() {
                        break;
                    }
                    sleep(60.0).await;
                    run.io
                        .on_event(ProgressInput::Update(update.clone()))
                        .unwrap();
                    ticks.set(ticks.get() + 1);
                }
                Ok(completed("done"))
            }
        });
    }
    (aborted, ticks)
}

#[test]
fn does_not_abort_a_long_running_task_that_keeps_reporting_progress_inactivity_resets() {
    virtual_run(async {
        let mocks = Mocks::new();
        let (aborted, ticks) = ticking(&mocks, TaskProgressUpdate::Text(js("working")));
        let manager = bg::manager();
        let executor = inactivity_executor(&mocks, 120.0, None, &manager);

        bg::enqueue(&executor, bg::test_task());

        wait_for("six ticks", || ticks.get() >= 6).await;
        assert!(!aborted.get());
    });
}

#[test]
fn enforces_the_inactivity_window_2x_the_stream_initial_timeout_ordering_invariant() {
    virtual_run(async {
        let mocks = Mocks::new();
        let aborted = Rc::new(Cell::new(false));
        {
            let aborted = aborted.clone();
            mocks.runner.answer_with(move |run| {
                let aborted = aborted.clone();
                run.signal().add_listener(move |_| {
                    aborted.set(true);
                    Ok(())
                });
                async move {
                    // Silent well past the requested 100ms, far under the floor.
                    sleep(300.0).await;
                    Ok(completed("done"))
                }
            });
        }
        let manager = bg::manager();
        let executor = inactivity_executor(&mocks, 100.0, Some(100_000.0), &manager);

        bg::enqueue(&executor, bg::test_task());

        sleep(380.0).await;
        assert_eq!(mocks.runner.count(), 1);
        assert!(!aborted.get());
    });
}

#[test]
fn re_arms_the_inactivity_window_on_heartbeat_updates_without_forwarding_them_to_the_ui_audit_8() {
    virtual_run(async {
        let mocks = Mocks::new();
        let heartbeat = TaskProgressUpdate::Signal(TaskProgressSignal {
            kind: TaskProgressKind::parse("heartbeat").unwrap(),
            message: js(""),
            user_summary: None,
            reason: None,
            files: None,
            tool_names: None,
            delegation_type: None,
        });
        let (aborted, ticks) = ticking(&mocks, heartbeat);
        let manager = bg::manager();
        let executor = inactivity_executor(&mocks, 120.0, None, &manager);
        let user = bg::enqueue(&executor, bg::test_task());

        wait_for("six ticks", || ticks.get() >= 6).await;
        assert!(!aborted.get()); // heartbeats kept it alive past the window
        let heartbeats = user
            .progress
            .borrow()
            .iter()
            .filter(
                |u| matches!(u, TaskProgressUpdate::Signal(s) if s.kind.as_str() == "heartbeat"),
            )
            .count();
        assert_eq!(heartbeats, 0);
    });
}

// ─── The reaper and shutdown ────────────────────────────────────────────────

/// A manager whose `listStuckExecuting` answers what `stuck` holds.
struct Stuck {
    fake: Rc<Fake>,
    stuck: RefCell<Vec<sb_contracts::tasks::types::Task>>,
}

impl sb_tasks::tasks::background_executor::ExecutorTasks for Stuck {
    fn update_status(&self, id: &str, status: TaskStatus) -> Result<(), AppError> {
        self.fake.update_status(id, status)
    }
    fn complete(&self, id: &str, result: &JsString) -> Result<(), AppError> {
        self.fake.complete(id, result)
    }
    fn fail(&self, id: &str, error: &JsString) -> Result<(), AppError> {
        self.fake.fail(id, error)
    }
    fn block(&self, id: &str, reason: &JsString) -> Result<(), AppError> {
        self.fake.block(id, reason)
    }
    fn append_task_notice(&self, id: &str, notice: &JsString) -> Result<(), AppError> {
        self.fake.append_task_notice(id, notice)
    }
    fn retry_goal_root(
        &self,
        id: &str,
    ) -> Result<Option<sb_contracts::tasks::types::Task>, AppError> {
        self.fake.retry_goal_root(id)
    }
    fn replan_goal_root(
        &self,
        id: &str,
        reasons: &[JsString],
    ) -> Result<Option<sb_contracts::tasks::types::Task>, AppError> {
        self.fake.replan_goal_root(id, reasons)
    }
    fn retry_task(&self, id: &str) -> Result<Option<sb_contracts::tasks::types::Task>, AppError> {
        self.fake.retry_task(id)
    }
    fn list_stuck_executing(
        &self,
        _: f64,
    ) -> Result<Vec<sb_contracts::tasks::types::Task>, AppError> {
        Ok(self.stuck.borrow().clone())
    }
    fn list_tasks(
        &self,
        chat: &str,
        limit: f64,
    ) -> Result<Vec<sb_contracts::tasks::types::Task>, AppError> {
        self.fake.list_tasks(chat, limit)
    }
    fn get_status(&self, id: &str) -> Result<Option<sb_contracts::tasks::types::Task>, AppError> {
        self.fake.get_status(id)
    }
}

fn stuck_manager() -> Rc<Stuck> {
    Rc::new(Stuck {
        fake: bg::manager(),
        stuck: RefCell::default(),
    })
}

fn one_slot(mocks: &Mocks) -> sb_tasks::tasks::background_executor::BackgroundExecutorOptions {
    let mut options = mocks.options_without_admission();
    options.concurrency_limit = Some(1.0);
    options
}

fn row(id: &str) -> sb_contracts::tasks::types::Task {
    bg::task_with(|t| t.id = id.to_owned())
}

#[test]
fn reaping_a_wedged_task_frees_its_concurrency_slot_and_conversation_lock() {
    virtual_run(async {
        let mocks = Mocks::new();
        hanging_on_abort(&mocks, "aborted", || {});
        let executor = BackgroundExecutor::new(one_slot(&mocks));
        let manager = stuck_manager();
        executor.set_task_manager(manager.clone());

        bg::enqueue(&executor, row("task_wedge"));
        wait_for("the first run", || mocks.runner.count() == 1).await;

        // The reaper sees a wedged row.
        let mut wedged = row("task_wedge");
        wedged.status = TaskStatus::Executing;
        *manager.stuck.borrow_mut() = vec![wedged];
        executor.reap_stuck_tasks_for_tests().unwrap();

        // With the slot freed, a follow-up task for the same chat must start.
        bg::enqueue(&executor, row("task_after"));
        wait_for("the second run", || mocks.runner.count() == 2).await;
        assert!(
            manager
                .fake
                .calls_of("fail")
                .iter()
                .any(|c| { c.id == "task_wedge" && c.text.contains("Reaped") })
        );
    });
}

#[test]
fn the_reaper_leaves_a_stale_row_from_a_previous_process_alone_recovery_owns_it_measured_2026_09_08_21_11()
 {
    virtual_run(async {
        let mocks = Mocks::new();
        let executor = BackgroundExecutor::new(one_slot(&mocks));
        let manager = stuck_manager();
        executor.set_task_manager(manager.clone());
        // A row this executor never ran: left "executing" by the process that died.
        let mut stale = row("task_from_before_boot");
        stale.status = TaskStatus::Executing;
        stale.updated_at = sb_rt::date_now() - 2.0 * 60.0 * 60_000.0;
        *manager.stuck.borrow_mut() = vec![stale];
        executor.reap_stuck_tasks_for_tests().unwrap();
        assert_eq!(manager.fake.count("fail"), 0);
        assert_eq!(manager.fake.count("block"), 0);
    });
}

#[test]
fn the_reapers_keep_alive_marker_survives_the_aborted_runs_own_settle_no_second_weaker_terminal() {
    virtual_run(async {
        let mocks = Mocks::new();
        let settled_runs = Rc::new(Cell::new(0));
        {
            let settled_runs = settled_runs.clone();
            hanging_on_abort(&mocks, "aborted", move || {
                settled_runs.set(settled_runs.get() + 1);
            });
        }
        let executor = BackgroundExecutor::new(one_slot(&mocks));
        let mut task = row("task_reaped");
        task.origin = Some(TaskOrigin::User);
        let manager = stuck_manager();
        manager
            .fake
            .handle(|h| h.get_status = Some(Rc::new(|_, _| None)));
        executor.set_task_manager(manager.clone());

        bg::enqueue(&executor, task.clone());
        wait_for("the run", || mocks.runner.count() == 1).await;

        let mut executing = task;
        executing.status = TaskStatus::Executing;
        *manager.stuck.borrow_mut() = vec![executing];
        executor.reap_stuck_tasks_for_tests().unwrap();

        // Let the aborted run's rejection reach the executor's catch and settle.
        wait_for("the abort", || settled_runs.get() > 0).await;
        sleep(50.0).await;

        assert!(
            manager
                .fake
                .calls_of("fail")
                .iter()
                .any(|c| { c.id == "task_reaped" && c.text.contains("Reaped") })
        );
        let blocks: Vec<String> = manager
            .fake
            .calls_of("block")
            .into_iter()
            .filter(|c| c.id == "task_reaped")
            .map(|c| c.text)
            .collect();
        // Exactly one terminal on the row, and it is the keep-alive's marker.
        assert_eq!(blocks.len(), 1, "{blocks:?}");
        let marker = blocks[0].split_once("Auto-retry 1/10 in ~").unwrap().1;
        let seconds = marker.split_once('s').unwrap().0;
        assert!(!seconds.is_empty() && seconds.bytes().all(|b| b.is_ascii_digit()));
        assert!(!blocks[0].contains("stopped before it finished"));
    });
}

#[test]
fn stamps_the_system_interruption_marker_on_a_shutdown_settle_and_on_nothing_else() {
    virtual_run(async {
        let blocked_on = async |reason: &'static str| -> String {
            let mocks = Mocks::new();
            hanging_on_abort(&mocks, "aborted", || {});
            let executor = BackgroundExecutor::new(one_slot(&mocks));
            let manager = bg::manager();
            manager.handle(|h| h.get_status = Some(Rc::new(|_, _| None)));
            executor.set_task_manager(manager.clone());
            let _external = bg::enqueue(
                &executor,
                bg::task_with(|t| t.origin = Some(TaskOrigin::User)),
            );
            wait_for("the run", || mocks.runner.count() == 1).await;
            executor
                .first_inflight_for_tests()
                .unwrap()
                .abort(AbortReason::Other(reason.into()));
            wait_for("the block", || manager.count("block") > 0).await;
            manager.texts("block")[0].clone()
        };

        let on_shutdown = blocked_on(SHUTDOWN_ABORT_REASON).await;
        assert!(system_interrupted(Some(&js(&on_shutdown))));
        // Any other abort is the task's own failure and carries no exemption.
        let on_other = blocked_on("the editor never answered").await;
        assert!(!system_interrupted(Some(&js(&on_other))));
        assert!(on_other.contains("the editor never answered"), "{on_other}");
    });
}

struct Disposing {
    events: Rc<RefCell<Vec<&'static str>>>,
    disposed: Rc<Cell<bool>>,
}

impl LeaseSource for Disposing {
    fn acquire_lease(
        &self,
        _: WorkspaceLeaseRequest,
    ) -> LocalFuture<'static, Result<Rc<dyn WorkspaceLease>, AppError>> {
        let lease = Lease::new("lease-1", "/tmp/lease-1");
        let events = self.events.clone();
        lease.commit_with(move || {
            events.borrow_mut().push("committed");
            std::future::ready(Ok(commit_result()))
        });
        let lease: Rc<dyn WorkspaceLease> = lease;
        Box::pin(std::future::ready(Ok(lease)))
    }
    fn dispose(&self) -> LocalFuture<'static, Result<(), AppError>> {
        self.disposed.set(true);
        self.events.borrow_mut().push("disposed");
        Box::pin(std::future::ready(Ok(())))
    }
}

#[test]
fn shutdown_aborts_in_flight_executions_and_settles_them_before_disposing_leases() {
    virtual_run(async {
        let events = Rc::new(RefCell::new(Vec::new()));
        let disposed = Rc::new(Cell::new(false));
        let mocks = Mocks::new();
        {
            let events = events.clone();
            hanging_on_abort(&mocks, "aborted", move || {
                events.borrow_mut().push("settled")
            });
        }
        let mut options = mocks.options_without_admission();
        options.workspace_lease_manager = Some(Rc::new(Disposing {
            events: events.clone(),
            disposed: disposed.clone(),
        }));
        let manager = bg::manager();
        let executor = bg::executor_with(options, &manager);

        bg::enqueue(&executor, bg::test_task());
        wait_for("the run", || mocks.runner.count() == 1).await;

        executor.clone().shutdown().await.unwrap();

        // The commit lands before the manager tears directories down.
        let events = events.borrow();
        let at = |name: &str| events.iter().position(|e| *e == name);
        assert!(at("settled").is_some(), "{events:?}");
        assert!(at("committed") > at("settled"), "{events:?}");
        assert!(at("disposed") > at("committed"), "{events:?}");
        assert!(disposed.get());
    });
}
