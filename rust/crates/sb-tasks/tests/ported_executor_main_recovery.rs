//! `src/tasks/background-executor.test.ts`: the auto-resume bounds, the keep-alive on the
//! direct-worker route, and what a settle records about the test run and the run's end. The
//! original's mock goal storage answers nothing, so no goal storage is given unless a case
//! reads one.

#![allow(clippy::unwrap_used)]

mod bg;
mod executor_fakes;

use std::cell::RefCell;
use std::rc::Rc;

use bg::{Mocks, goal_tree, js, task_with};
use executor_fakes::{Fake, advance, health, virtual_run};
use sb_agent::agents::orchestrator::SupervisorAdmissionReason;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ToolResult;
use sb_contracts::agents::supervisor::supervisor_types::WorkerToolTrace;
use sb_contracts::daemon::daemon_types::TaskOrigin;
use sb_contracts::supervisor::supervisor_types::{
    FileChange, FileChangeAction, NodeResult, NodeStatus, SupervisorResult, VerificationReport,
};
use sb_contracts::tasks::test_verdict::TaskTestVerdict;
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_engine::agent_core::runner::agent_runner::{AgentRunResult, TerminalStatus};
use sb_goals::goals::goal_storage::GoalStorage;
use sb_js::JsString;
use sb_js::jsre::RegExp;
use sb_providers::agents::providers::provider_health::{ProviderHealthRegistry, SuccessKind};
use sb_replay::TempDir;
use sb_sqlite::Db;
use sb_tasks::tasks::background_executor::{
    BackgroundExecutor, ExecutorTasks, set_live_chain_member_names,
};
use sb_values::agents::autonomy::terminal_key::{RunIntegrity, RunIntegritySource, TerminalKey};

fn says(text: &str, pattern: &str) -> bool {
    RegExp::from_str(pattern, "")
        .unwrap()
        .test(&text.encode_utf16().collect::<Vec<_>>())
}

/// The `block` calls of one task.
fn blocks_of(manager: &Fake, id: &str) -> Vec<String> {
    manager
        .calls_of("block")
        .into_iter()
        .filter(|c| c.id == id)
        .map(|c| c.text)
        .collect()
}

fn notices_of(manager: &Fake, id: &str) -> Vec<String> {
    manager
        .calls_of("append_task_notice")
        .into_iter()
        .filter(|c| c.id == id)
        .map(|c| c.text)
        .collect()
}

/// `retryGoalRoot`, `replanGoalRoot` and `retryTask` answer nothing.
fn answering_nothing() -> Rc<Fake> {
    let manager = bg::manager();
    manager.handle(|h| {
        h.goal_root = Some(Rc::new(|_| Ok(None)));
        h.retry_task = Some(Rc::new(|_, _| Ok(None)));
    });
    manager
}

fn outage_result() -> SupervisorResult {
    let mut result = bg::supervisor_result("providers down", 0.0);
    result.success = false;
    result.partial = true;
    result
}

fn a_node(id: &str) -> NodeResult {
    NodeResult {
        node_id: id.into(),
        status: NodeStatus::Ok,
        output: JsString::new(),
        blocked_reason: None,
        artifacts: Vec::new(),
        tool_results: Vec::new(),
        provider: "p".into(),
        model: "unknown".into(),
        cost: 0.0,
        duration: 0.0,
        terminal_key: None,
        infrastructure_fault: None,
    }
}

fn node_with(id: &str, edit: impl FnOnce(&mut NodeResult)) -> NodeResult {
    let mut node = a_node(id);
    edit(&mut node);
    node
}

/// `buildResumableExecutor`: every admission settles partially with these nodes.
fn resumable(nodes: Vec<NodeResult>) -> (BackgroundExecutor, Rc<Fake>) {
    let mocks = Mocks::new();
    mocks.admit.answer_with(move |params| {
        if let Some(decomposed) = &params.on_goal_decomposed
            && let Err(error) = decomposed(params.goal_tree.clone().unwrap_or_else(goal_tree))
        {
            return std::future::ready(Err(error));
        }
        let mut result = bg::supervisor_result("partial", 0.0);
        result.success = false;
        result.partial = true;
        result.total_nodes = 2.0;
        result.failed = 1.0;
        result.node_results = nodes.clone();
        std::future::ready(Ok(bg::supervised(result)))
    });
    let manager = answering_nothing();
    (mocks.executor(&manager), manager)
}

fn goal_task(edit: impl FnOnce(&mut Task)) -> Task {
    task_with(|t| {
        t.goal_tree = Some(goal_tree());
        edit(t);
    })
}

fn user_goal_task() -> Task {
    goal_task(|t| t.origin = Some(TaskOrigin::User))
}

// ─── auto-resume bounds (measured loop of 2026-08-26) ───────────────────────

fn does_not_auto_resume_a_goal_whose_block_is_a_question(blocked_reason: &'static str) {
    virtual_run(async move {
        let (executor, manager) = resumable(vec![node_with("n1", |n| {
            n.status = NodeStatus::Failed;
            n.provider = "opencode".into();
            n.blocked_reason = Some(js(blocked_reason));
        })]);

        let _ = bg::enqueue(&executor, goal_task(|_| {}));

        bg::wait_for("block", || manager.count("block") > 0).await;
        // The settle pipeline finishes before any resume decision; give the
        // (buggy) loop a beat to fire if it were going to.
        advance(50.0).await;

        assert_eq!(manager.count("retry_goal_root"), 0);
        assert_eq!(manager.count("replan_goal_root"), 0);
        let notices = notices_of(&manager, "task_test123");
        assert!(
            notices.iter().any(|n| n.contains("Paused on a question")),
            "{notices:?}"
        );
    });
}

#[test]
fn does_not_auto_resume_a_goal_whose_block_is_a_question_for_a_person_blocked_ask_user() {
    does_not_auto_resume_a_goal_whose_block_is_a_question("blocked:ask_user");
}

#[test]
fn does_not_auto_resume_a_goal_whose_block_is_a_question_for_a_person_blocked_question_seeds_or_seasons()
 {
    does_not_auto_resume_a_goal_whose_block_is_a_question("blocked:question — Seeds or seasons?");
}

#[test]
fn settles_a_task_whose_workspace_vanished_under_it_then_keep_alive_resubmits() {
    virtual_run(async {
        let workspace = TempDir::new().unwrap();
        let path = workspace.path().to_owned();
        let mocks = Mocks::new();
        // The run never settles on its own.
        mocks
            .admit
            .answer_with(|_| std::future::pending::<bg::Admission>());
        mocks.runner.resolve_text("done");
        let lease = bg::Lease::new("lease-lost", &path);
        let mut options = mocks.options();
        options.workspace_lease_manager = Some(bg::Leases::of(&lease));

        let task = user_goal_task();
        let manager = bg::manager();
        manager.rows.borrow_mut().push(task.clone());
        let executor = bg::executor_with(options, &manager);

        let _ = bg::enqueue(&executor, task.clone());
        // Let the queue run: lease acquired, task in flight.
        advance(0.0).await;

        // The workspace vanishes under the running task.
        std::fs::remove_dir_all(&path).unwrap();

        // The next reaper tick (5 min) must settle it with the honest cause.
        advance(5.0 * 60_000.0 + 1_000.0).await;
        let failed = manager.calls_of("fail");
        assert!(
            failed
                .iter()
                .any(|c| c.id == task.id && c.text.contains("workspace directory is gone")),
            "{failed:?}"
        );
        assert_eq!(executor.mission_retries_len_for_tests(), 1);
        // No shutdown(): the run under test hangs by design.
    });
}

/// A registry whose live provider is cooling.
fn cooling_claude() -> ProviderHealthRegistry {
    let registry = health();
    registry.clear_provider_state("claude");
    registry.record_overloaded("claude", "503 cluster overload");
    registry
}

fn outage_executor(registry: &ProviderHealthRegistry) -> (BackgroundExecutor, Rc<Fake>) {
    let mocks = Mocks::new();
    mocks.admit.resolve(bg::supervised(outage_result()));
    let manager = answering_nothing();
    let mut options = mocks.options();
    options.provider_health = registry.clone();
    (bg::executor_with(options, &manager), manager)
}

#[test]
fn waits_out_an_all_provider_cooldown_instead_of_burning_a_doomed_retry() {
    virtual_run(async {
        // The live provider cooling AND a stale "chain(...)" alias entry marked healthy —
        // the alias must NOT read as an escape hatch.
        let registry = cooling_claude();
        let entry = registry.get_entry("claude").unwrap();
        assert!(entry.cooldown_until() > sb_rt::date_now());
        let remaining_ms = entry.cooldown_until() - sb_rt::date_now();
        registry.record_success("chain(claude→backup)", SuccessKind::Real);

        let (executor, manager) = outage_executor(&registry);
        let _ = bg::enqueue(&executor, user_goal_task());
        // Settle the task, then confirm the plain 30s backoff does NOT fire the retry —
        // the cooldown floor holds it.
        advance(0.0).await;
        bg::wait_for("block", || manager.count("block") > 0).await;
        advance(31_000.0).await;
        assert_eq!(manager.count("retry_task"), 0);

        // Past the cooldown (+1s margin), the retry finally goes out.
        advance(remaining_ms).await;
        assert_eq!(manager.count("retry_task"), 1);
        registry.clear_provider_state("claude");
        registry.clear_provider_state("chain(claude→backup)");
    });
}

#[test]
fn a_stale_registry_entry_for_a_de_configured_provider_does_not_read_as_available_capacity() {
    virtual_run(async {
        let registry = cooling_claude();
        registry.clear_provider_state("kimi");
        registry.record_success("kimi", SuccessKind::Real); // stale healthy entry, NOT in the chain
        set_live_chain_member_names(&["claude".to_owned()]);

        let (executor, manager) = outage_executor(&registry);
        let _ = bg::enqueue(&executor, user_goal_task());
        advance(0.0).await;
        bg::wait_for("block", || manager.count("block") > 0).await;
        // The stale "kimi" entry must not shrink the wait to the plain 30s backoff.
        advance(31_000.0).await;
        assert_eq!(manager.count("retry_task"), 0);
        set_live_chain_member_names(&[]);
        registry.clear_provider_state("claude");
        registry.clear_provider_state("kimi");
    });
}

/// A blocked row of a person's mission, as the store hands it back after a restart.
fn blocked_row(id: &str, edit: impl FnOnce(&mut Task)) -> Task {
    task_with(|t| {
        t.id = id.into();
        t.status = TaskStatus::Blocked;
        t.origin = Some(TaskOrigin::User);
        edit(t);
    })
}

/// A manager whose `listRecoverableTasks` answers these rows and `listTasks` nothing.
fn recoverable(rows: Vec<Task>) -> Rc<Fake> {
    let manager = answering_nothing();
    manager.handle(|h| {
        h.list_recoverable_tasks = Some(Rc::new(move |_| rows.clone()));
    });
    manager
}

#[test]
fn re_arm_keeps_one_keep_alive_per_mission_prompt_across_duplicate_lineages() {
    virtual_run(async {
        let mk = |id: &str, updated_at: f64| {
            blocked_row(id, |t| {
                t.prompt = js("Wire the greenhouse sprinkler timetable");
                t.updated_at = updated_at;
                t.result = Some(js(
                    "Transient failure — All providers are in cooldown. Auto-retry 1/10 in ~600s.",
                ));
            })
        };
        let newer = mk("task_newer", 2000.0);
        let older = mk("task_older", 1000.0);
        let manager = recoverable(vec![older.clone(), newer.clone()]);
        manager.rows.borrow_mut().extend([newer, older]);

        let _executor = Mocks::new().executor(&manager);
        advance(91_000.0).await;
        // Exactly ONE mission re-armed (the newer lineage), so exactly one block.
        assert_eq!(manager.ids("block"), ["task_newer"]);
        assert!(manager.texts("block")[0].contains("Auto-retry"));
        // A second mission would follow 45 s after the first; none does.
        advance(46_000.0).await;
        assert_eq!(manager.ids("block"), ["task_newer"]);
    });
}

#[test]
fn re_arms_keep_alives_orphaned_by_a_restart_blocked_auto_retry_tasks_90s_after_boot() {
    virtual_run(async {
        let parked = blocked_row("task_parked", |t| {
            t.result = Some(js(
                "Transient failure — All providers are in cooldown. Auto-retry 2/10 in ~465s.",
            ));
        });
        let ask_user = blocked_row("task_question", |t| {
            t.result = Some(js("Paused on a question for you."));
        });
        let manager = recoverable(vec![parked, ask_user]);

        let _executor = Mocks::new().executor(&manager);
        // Before the 90s boot-settle delay: nothing touched.
        advance(89_000.0).await;
        assert_eq!(manager.count("block"), 0);

        advance(2_000.0).await;
        // The parked Auto-retry mission is re-armed…
        assert!(
            blocks_of(&manager, "task_parked")
                .iter()
                .any(|r| r.contains("Auto-retry"))
        );
        // …the ask_user one is left for the person (no retry promise on it).
        assert_eq!(blocks_of(&manager, "task_question"), Vec::<String>::new());
    });
}

#[test]
fn re_arm_skips_a_blocked_task_whose_goal_tree_has_since_completed_measured_2026_09_10_resubmitted_on_every_boot_already_completed_each_time()
 {
    virtual_run(async {
        // The original's `getTreeStatus`, from a real store holding the two trees.
        let dir = TempDir::new().unwrap();
        let db = Db::spawn().unwrap();
        let mut goals = GoalStorage::new(db.clone(), dir.join("goals.db"))
            .with_strada_home(dir.path().to_owned());
        goals.initialize().unwrap();
        for (root, status) in [("goal_done", "completed"), ("goal_failed", "failed")] {
            let mut tree = goal_tree();
            tree.root_id = root.into();
            goals.upsert_tree(&tree, Some(status)).unwrap();
        }

        let finished = blocked_row("task_finished", |t| {
            t.chat_id = "chat-a".into();
            t.goal_root_id = Some("goal_done".into());
            t.prompt = js("mission A");
            t.result = Some(js(
                "Transient failure — keep-alive re-armed after restart. Auto-retry 3/10 in ~120s.",
            ));
        });
        let still_open = blocked_row("task_open", |t| {
            t.chat_id = "chat-b".into();
            t.goal_root_id = Some("goal_failed".into());
            t.prompt = js("mission B");
            t.result = Some(js(
                "Transient failure — All providers are in cooldown. Auto-retry 2/10 in ~465s.",
            ));
        });
        let manager = recoverable(vec![finished, still_open]);
        let mut options = Mocks::new().options();
        options.goal_storage = Some(Rc::new(goals));

        let _executor = bg::executor_with(options, &manager);
        advance(91_000.0).await;
        assert_eq!(blocks_of(&manager, "task_finished"), Vec::<String>::new());
        assert!(
            blocks_of(&manager, "task_open")
                .iter()
                .any(|r| r.contains("Auto-retry"))
        );
    });
}

#[test]
fn re_arm_resumes_a_mission_at_its_persisted_attempt_count_instead_of_a_fresh_ten_retry_budget() {
    virtual_run(async {
        let row = |id: &str, chat: &str, prompt: &str, result: &str| {
            blocked_row(id, |t| {
                t.chat_id = chat.into();
                t.prompt = js(prompt);
                t.result = Some(js(result));
            })
        };
        let parked = row(
            "task_parked8",
            "chat-a",
            "mission A",
            "Transient failure — worker crashed. Auto-retry 8/10 in ~600s.",
        );
        let capped = row(
            "task_capped",
            "chat-b",
            "mission B",
            "Transient failure — worker crashed. Auto-retry 10/10 in ~600s.",
        );
        let stopped = row(
            "task_stopped",
            "chat-c",
            "mission C",
            "Transient failure — worker crashed. Auto-retry 10/10 in ~600s.\n\nMISSION STOPPED — needs you. Persistently failing after 10 automatic retries.",
        );
        let manager = recoverable(vec![parked, capped, stopped]);

        let executor = Mocks::new().executor(&manager);
        // 90s boot settle + the 45s re-arm stagger for every candidate.
        advance(91_000.0 + 3.0 * 45_000.0).await;

        // 8 retries already spent → the backoff stays at its 600s cap and the count is NOT
        // back at a fresh budget. It does not ADVANCE either: the restart is not one of the
        // ten failures.
        let parked_block = blocks_of(&manager, "task_parked8")[0].clone();
        assert!(
            says(&parked_block, r"Auto-retry 9\/10 in ~\d+s"),
            "{parked_block}"
        );
        assert!(parked_block.contains("failure retries still at 8/10"));
        let after = parked_block.split('~').nth(1).unwrap();
        let seconds: f64 = after.split('s').next().unwrap().parse().unwrap();
        assert!(seconds >= 600.0);
        assert_eq!(
            executor.mission_retries_for_tests("mission:task_parked8"),
            Some(8.0)
        );

        // 10 already spent, and the process died before any of them escalated: a restart
        // may not be the verdict, so it is re-armed at the cap's backoff and the NEXT real
        // failure is what reports.
        assert!(
            blocks_of(&manager, "task_capped")
                .iter()
                .any(|r| r.contains("failure retries still at 10/10"))
        );
        assert!(
            !notices_of(&manager, "task_capped")
                .iter()
                .any(|n| n.contains("MISSION STOPPED"))
        );

        // An escalation a person owns is left exactly as it is.
        assert_eq!(blocks_of(&manager, "task_stopped"), Vec::<String>::new());
        assert_eq!(notices_of(&manager, "task_stopped"), Vec::<String>::new());
    });
}

#[test]
fn goal_auto_resume_defers_to_keep_alive_during_a_full_provider_outage_instead_of_spending_its_budget()
 {
    virtual_run(async {
        let registry = cooling_claude();
        assert!(registry.get_entry("claude").unwrap().cooldown_until() > sb_rt::date_now());
        let manager = answering_nothing();
        let mut options = Mocks::new().options();
        options.provider_health = registry.clone();
        let executor = bg::executor_with(options, &manager);

        let task = user_goal_task();
        executor
            .auto_resume_blocked_goal_for_tests(
                &task,
                "goal_outage_test",
                0.0,
                &["[node1] failed: provider call failed"],
                "",
            )
            .unwrap();

        // Neither tree-level lever fires; the mission keep-alive takes it with the outage
        // as the stated reason (cooldown-aware backoff downstream).
        assert_eq!(manager.count("retry_goal_root"), 0);
        assert_eq!(manager.count("replan_goal_root"), 0);
        assert!(
            blocks_of(&manager, &task.id)
                .iter()
                .any(|r| r.contains("All providers are in cooldown"))
        );
        registry.clear_provider_state("claude");
    });
}

#[test]
fn mission_keep_alive_catches_a_partial_settle_that_never_formed_a_goal_tree() {
    virtual_run(async {
        let mocks = Mocks::new();
        // Deliberately never decompose: the planning LLM call is what failed.
        let mut result = bg::supervisor_result(
            "An error occurred during task execution. Please try again.",
            0.0,
        );
        result.success = false;
        result.partial = true;
        mocks.admit.resolve(bg::supervised(result));
        let manager = answering_nothing();
        let executor = mocks.executor(&manager);

        let _ = bg::enqueue(&executor, user_goal_task());

        bg::wait_for("block", || manager.count("block") > 0).await;
        // The goal-level resume must stay silent (no tree), and the mission keep-alive
        // must have taken over instead (a retry timer was armed).
        assert_eq!(manager.count("retry_goal_root"), 0);
        assert_eq!(manager.count("replan_goal_root"), 0);
        assert_eq!(executor.mission_retries_len_for_tests(), 1);
        executor.clone().shutdown().await.unwrap();
    });
}

#[test]
fn keeps_the_retry_budget_across_replan_minted_goal_roots_in_the_same_lineage() {
    virtual_run(async {
        let (executor, manager) = resumable(vec![node_with("n1", |n| {
            n.status = NodeStatus::Failed;
            n.provider = "mock".into();
            n.output = js("compile exploded");
        })]);

        // The lineage: every settle's task links back to the same root task A, the way
        // retryGoalRoot/replanGoalRoot chain parentId in production. (A is returned
        // COMPLETED: an active-looking ancestor would make the executor's enqueue path
        // treat the new submission as a duplicate.)
        let root_task_id = "task_rootA";
        manager.handle(|h| {
            h.get_status = Some(Rc::new(move |_, id| {
                (id == root_task_id).then(|| {
                    task_with(|t| {
                        t.id = root_task_id.into();
                        t.status = TaskStatus::Completed;
                    })
                })
            }));
        });
        let linked = |id: &'static str| {
            goal_task(|t| {
                t.id = id.into();
                t.parent_id = Some(root_task_id.into());
            })
        };

        // Settle 1 (root A): first block → resume (retryGoalRoot ×1).
        let _ = bg::enqueue(&executor, goal_task(|t| t.id = root_task_id.into()));
        bg::wait_for("retry", || manager.count("retry_goal_root") == 1).await;

        // Settle 2 (fresh root B, same lineage): no progress → replan (×1).
        let _ = bg::enqueue(&executor, linked("task_b"));
        bg::wait_for("replan", || manager.count("replan_goal_root") == 1).await;

        // Settle 3 (fresh root C): still nothing → replan (×2, the cap).
        let _ = bg::enqueue(&executor, linked("task_c"));
        bg::wait_for("second replan", || manager.count("replan_goal_root") == 2).await;

        // Settle 4 (fresh root D): budget spent across the LINEAGE — stop.
        let _ = bg::enqueue(&executor, linked("task_d"));
        bg::wait_for("goal stopped", || {
            notices_of(&manager, "task_d")
                .iter()
                .any(|n| n.contains("Goal stopped"))
        })
        .await;
        advance(50.0).await;
        assert_eq!(manager.count("retry_goal_root"), 1);
        assert_eq!(manager.count("replan_goal_root"), 2);
    });
}

// ─── mission keep-alive on the direct-worker route ──────────────────────────

fn direct_executor(
    reason: SupervisorAdmissionReason,
    answer: Result<AgentRunResult, &'static str>,
) -> (BackgroundExecutor, Rc<Fake>) {
    let mocks = Mocks::new();
    mocks.admit.resolve(bg::direct(reason));
    match answer {
        Ok(result) => mocks.runner.resolve(result),
        Err(message) => mocks.runner.reject(message),
    }
    let manager = answering_nothing();
    (mocks.executor(&manager), manager)
}

fn failed_worker(reason: &str) -> AgentRunResult {
    let mut result = bg::run_result(TerminalStatus::Failed, "");
    result.reason = Some(reason.into());
    result
}

#[test]
fn a_worker_that_settles_failed_on_a_provider_blink_feeds_back_into_the_keep_alive_instead_of_a_terminal_fail()
 {
    virtual_run(async {
        let (executor, manager) = direct_executor(
            SupervisorAdmissionReason::Busy,
            Ok(failed_worker("All providers are in cooldown")),
        );

        let _ = bg::enqueue(
            &executor,
            task_with(|t| {
                t.id = "task_direct_failed".into();
                t.origin = Some(TaskOrigin::User);
            }),
        );

        bg::wait_for("block", || manager.count("block") > 0).await;
        let blocked = blocks_of(&manager, "task_direct_failed");
        assert!(
            blocked.iter().any(|r| says(
                r,
                r"All providers are in cooldown.*Auto-retry 1\/10 in ~\d+s"
            )),
            "{blocked:?}"
        );
        assert_eq!(manager.count("fail"), 0);
        assert_eq!(executor.mission_retries_len_for_tests(), 1);
        executor.clone().shutdown().await.unwrap();
    });
}

#[test]
fn a_run_that_throws_on_a_provider_blink_feeds_back_into_the_keep_alive_instead_of_a_terminal_fail()
{
    virtual_run(async {
        let (executor, manager) = direct_executor(
            SupervisorAdmissionReason::LowComplexity,
            Err("All providers failed or unavailable. All providers are in cooldown."),
        );

        let _ = bg::enqueue(
            &executor,
            task_with(|t| {
                t.id = "task_direct_threw".into();
                t.origin = Some(TaskOrigin::User);
            }),
        );

        bg::wait_for("block", || manager.count("block") > 0).await;
        let blocked = blocks_of(&manager, "task_direct_threw");
        assert!(
            blocked.iter().any(|r| says(
                r,
                r"All providers are in cooldown.*Auto-retry 1\/10 in ~\d+s"
            )),
            "{blocked:?}"
        );
        assert_eq!(manager.count("fail"), 0);
        executor.clone().shutdown().await.unwrap();
    });
}

#[test]
fn a_daemon_origin_worker_failure_still_fails_terminally_the_keep_alive_is_a_user_mission_contract()
{
    virtual_run(async {
        let (executor, manager) = direct_executor(
            SupervisorAdmissionReason::Busy,
            Ok(failed_worker("compile exploded")),
        );

        let _ = bg::enqueue(
            &executor,
            task_with(|t| {
                t.id = "task_daemon_failed".into();
                t.origin = Some(TaskOrigin::Daemon);
            }),
        );

        bg::wait_for("fail", || manager.count("fail") > 0).await;
        assert!(
            manager
                .calls_of("fail")
                .iter()
                .any(|c| c.id == "task_daemon_failed" && c.text.contains("compile exploded"))
        );
        assert_eq!(manager.count("block"), 0);
        executor.clone().shutdown().await.unwrap();
    });
}

// ─── what a settle records ──────────────────────────────────────────────────

/// The mock task manager with `setVerification`, which the shared fake does not keep.
struct Verdicts {
    inner: Rc<Fake>,
    verdicts: RefCell<Vec<(String, TaskTestVerdict)>>,
}

impl ExecutorTasks for Verdicts {
    fn update_status(&self, id: &str, status: TaskStatus) -> Result<(), AppError> {
        self.inner.update_status(id, status)
    }
    fn complete(&self, id: &str, result: &JsString) -> Result<(), AppError> {
        self.inner.complete(id, result)
    }
    fn fail(&self, id: &str, error: &JsString) -> Result<(), AppError> {
        self.inner.fail(id, error)
    }
    fn block(&self, id: &str, reason: &JsString) -> Result<(), AppError> {
        self.inner.block(id, reason)
    }
    fn append_task_notice(&self, id: &str, notice: &JsString) -> Result<(), AppError> {
        self.inner.append_task_notice(id, notice)
    }
    fn retry_goal_root(&self, root: &str) -> Result<Option<Task>, AppError> {
        self.inner.retry_goal_root(root)
    }
    fn replan_goal_root(&self, root: &str, reasons: &[JsString]) -> Result<Option<Task>, AppError> {
        self.inner.replan_goal_root(root, reasons)
    }
    fn retry_task(&self, id: &str) -> Result<Option<Task>, AppError> {
        self.inner.retry_task(id)
    }
    fn list_tasks(&self, chat: &str, limit: f64) -> Result<Vec<Task>, AppError> {
        self.inner.list_tasks(chat, limit)
    }
    fn get_status(&self, id: &str) -> Result<Option<Task>, AppError> {
        ExecutorTasks::get_status(&*self.inner, id)
    }
    fn set_verification(&self, id: &str, verdict: &TaskTestVerdict) {
        self.verdicts
            .borrow_mut()
            .push((id.to_owned(), verdict.clone()));
    }
}

fn judged(mocks: &Mocks) -> (BackgroundExecutor, Rc<Verdicts>) {
    let manager = Rc::new(Verdicts {
        inner: answering_nothing(),
        verdicts: RefCell::default(),
    });
    let executor = BackgroundExecutor::new(mocks.options());
    executor.set_task_manager(manager.clone());
    (executor, manager)
}

/// Runs the task to its completion and answers the one verdict it was given.
async fn completed_verdict(mocks: &Mocks, task: Task) -> (String, TaskTestVerdict) {
    let (executor, manager) = judged(mocks);
    let _ = bg::enqueue(&executor, task);
    bg::wait_for("complete", || manager.inner.count("complete") > 0).await;
    let verdicts = manager.verdicts.borrow().clone();
    assert_eq!(verdicts.len(), 1, "{verdicts:?}");
    executor.clone().shutdown().await.unwrap();
    verdicts.into_iter().next().unwrap()
}

fn detail(verdict: &TaskTestVerdict) -> String {
    verdict.detail.to_string_lossy()
}

fn named(id: &'static str) -> Task {
    task_with(|t| t.id = id.into())
}

fn worker(text: &str, touched: &[&str], trace: &[(&str, &str)]) -> AgentRunResult {
    let mut result = bg::completed(text);
    result.touched_files = touched.iter().map(|f| (*f).to_owned()).collect();
    result.tool_trace = trace
        .iter()
        .map(|(tool, summary)| WorkerToolTrace {
            tool_name: (*tool).into(),
            tool_call_id: None,
            success: true,
            summary: js(summary),
            timestamp: 0.0,
            workspace_id: None,
            args: None,
        })
        .collect();
    result
}

fn direct_mocks(result: AgentRunResult) -> Mocks {
    let mocks = Mocks::new();
    mocks
        .admit
        .resolve(bg::direct(SupervisorAdmissionReason::LowComplexity));
    mocks.runner.resolve(result);
    mocks
}

fn ledger_artifact() -> FileChange {
    FileChange {
        path: "Assets/Orchard/OrchardLedger.cs".into(),
        action: FileChangeAction::Modify,
    }
}

#[test]
fn supervisor_path_files_written_no_test_line_a_row_saying_no_test_run_was_observed() {
    virtual_run(async {
        let tool_result = |id: &str, content: &str| ToolResult {
            tool_call_id: id.into(),
            content: js(content),
            is_error: Some(false),
            metadata: None,
        };
        let mut result = bg::supervisor_result("sprint done", 1.0);
        result.node_results = vec![node_with("n1", |n| {
            n.output = js("wrote the orchard ledger");
            n.artifacts = vec![ledger_artifact()];
            n.tool_results = vec![
                tool_result("toolu_1", "wrote Assets/Orchard/OrchardLedger.cs"),
                tool_result("toolu_2", "compile green, 0 errors"),
            ];
        })];
        let mocks = Mocks::new();
        mocks.admit.resolve(bg::supervised(result));

        let task = goal_task(|t| t.id = "task_sup_notest".into());
        let (id, verdict) = completed_verdict(&mocks, task).await;
        assert_eq!(id, "task_sup_notest");
        assert_eq!(verdict.tests_green, None);
        assert!(detail(&verdict).contains("no test run observed"));
    });
}

#[test]
fn direct_worker_path_files_written_no_test_line_the_same_row() {
    virtual_run(async {
        let mocks = direct_mocks(worker(
            "all done, tests are green",
            &["Assets/Player.cs"],
            &[("file_write", "wrote Assets/Player.cs")],
        ));
        let (id, verdict) = completed_verdict(&mocks, named("task_worker_notest")).await;
        assert_eq!(id, "task_worker_notest");
        assert_eq!(verdict.tests_green, None);
        assert!(detail(&verdict).contains("no test run observed"));
    });
}

#[test]
fn a_run_that_wrote_no_files_makes_no_claim_about_tests_the_row_carries_only_how_the_run_ended() {
    virtual_run(async {
        let mocks = direct_mocks(worker(
            "here is the answer",
            &[],
            &[("file_read", "read README.md")],
        ));
        let (_, verdict) = completed_verdict(&mocks, named("task_worker_nofiles")).await;
        assert_eq!(verdict.tests_green, None);
        assert_eq!(detail(&verdict), "no test run observed");
        let run = verdict.run_integrity.unwrap().run;
        assert_eq!(run.terminal_keys, [TerminalKey::Done]);
        assert_eq!(run.worst, TerminalKey::Done);
        assert_eq!(run.source, RunIntegritySource::Spine);
    });
}

/// `settle(...)`: the first verdict of one run.
async fn settle(mocks: &Mocks, task: Task) -> TaskTestVerdict {
    let (executor, manager) = judged(mocks);
    let _ = bg::enqueue(&executor, task);
    bg::wait_for("verdict", || !manager.verdicts.borrow().is_empty()).await;
    executor.clone().shutdown().await.unwrap();
    let verdicts = manager.verdicts.borrow();
    verdicts[0].1.clone()
}

#[test]
fn a_real_test_line_still_wins_the_no_run_row_never_overwrites_a_verdict() {
    virtual_run(async {
        let mocks = direct_mocks(worker(
            "shipped",
            &["Assets/Player.cs"],
            &[(
                "unity_playmode_verify",
                "PlayMode verification FAILED — 3 of 40 tests failed",
            )],
        ));
        let verdict = settle(&mocks, named("task_worker_red")).await;
        assert_eq!(verdict.tests_green, Some(false));
        assert!(detail(&verdict).contains("3 of 40 tests failed"));
    });
}

fn supervised_run(nodes: Vec<NodeResult>, verification: Option<VerificationReport>) -> Mocks {
    let mut result = bg::supervisor_result("sprint done", nodes.len() as f64);
    result.node_results = nodes;
    result.verification = verification;
    let mocks = Mocks::new();
    mocks.admit.resolve(bg::supervised(result));
    mocks
}

async fn supervised_verdict(
    nodes: Vec<NodeResult>,
    verification: Option<VerificationReport>,
    id: &'static str,
) -> TaskTestVerdict {
    let mocks = supervised_run(nodes, verification);
    settle(&mocks, goal_task(|t| t.id = id.into())).await
}

fn ended(id: &str, key: TerminalKey, model: &str) -> NodeResult {
    node_with(id, |n| {
        n.terminal_key = Some(key);
        n.model = model.into();
    })
}

#[test]
fn supervisor_path_one_stuck_node_makes_the_runs_worst_key_task_stuck_with_the_models_that_worked()
{
    virtual_run(async {
        let mut wrote = ended("n1", TerminalKey::Done, "kimi-k2");
        wrote.artifacts = vec![ledger_artifact()];
        let verdict = supervised_verdict(
            vec![wrote, ended("n2", TerminalKey::TaskStuck, "glm-5")],
            None,
            "task_sup_stuck",
        )
        .await;
        let integrity = verdict.run_integrity.unwrap();
        assert_eq!(
            integrity.run,
            RunIntegrity {
                terminal_keys: vec![TerminalKey::Done, TerminalKey::TaskStuck],
                worst: TerminalKey::TaskStuck,
                source: RunIntegritySource::Spine,
                worker_models: vec!["kimi-k2".into(), "glm-5".into()],
                nodes: Some(2.0),
                unverified_nodes: None,
            }
        );
        assert_eq!(integrity.infrastructure_errors, None);
    });
}

#[test]
fn supervisor_path_a_node_that_never_ran_adds_no_key_a_cancelled_one_is_interrupted_a_keyless_failure_is_an_error()
 {
    virtual_run(async {
        let verdict = supervised_verdict(
            vec![
                ended("n1", TerminalKey::Done, "kimi-k2"),
                node_with("n2", |n| {
                    n.status = NodeStatus::Skipped;
                    n.output = js("Skipped: dependency failed");
                    n.model = "never-ran".into();
                }),
                node_with("n3", |n| {
                    n.status = NodeStatus::Cancelled;
                    n.model = "glm-5".into();
                }),
                node_with("n4", |n| {
                    n.status = NodeStatus::Failed;
                    n.model = String::new();
                }),
                // An ok node with no key adds none, but the model that did its work counts.
                node_with("n5", |n| n.model = "qwen-3".into()),
            ],
            None,
            "task_sup_mixed",
        )
        .await;
        let integrity = verdict.run_integrity.unwrap();
        assert_eq!(
            integrity.run.terminal_keys,
            [
                TerminalKey::Done,
                TerminalKey::Interrupted,
                TerminalKey::Error
            ]
        );
        assert_eq!(integrity.run.worst, TerminalKey::Error);
        assert_eq!(integrity.run.worker_models, ["kimi-k2", "glm-5", "qwen-3"]);
        assert_eq!(integrity.run.nodes, Some(5.0));
        assert_eq!(integrity.infrastructure_errors, None);
    });
}

#[test]
fn supervisor_path_an_error_thrown_around_a_node_is_counted_as_infrastructures() {
    virtual_run(async {
        let verdict = supervised_verdict(
            vec![
                ended("n1", TerminalKey::Done, "kimi-k2"),
                node_with("n2", |n| {
                    n.status = NodeStatus::Failed;
                    n.terminal_key = Some(TerminalKey::Error);
                    n.infrastructure_fault = Some(true);
                }),
            ],
            None,
            "task_sup_infra",
        )
        .await;
        let integrity = verdict.run_integrity.unwrap();
        assert_eq!(integrity.run.worst, TerminalKey::Error);
        assert_eq!(integrity.infrastructure_errors, Some(1.0));
    });
}

#[test]
fn supervisor_path_the_verifiers_unreviewed_count_rides_along_when_the_result_reports_it() {
    virtual_run(async {
        let verification = VerificationReport {
            candidates: 1.0,
            verified: 0.0,
            approved: 0.0,
            flagged: 0.0,
            rejected: 0.0,
            not_verified: 1.0,
            same_provider: None,
        };
        let verdict = supervised_verdict(
            vec![ended("n1", TerminalKey::Done, "kimi-k2")],
            Some(verification),
            "task_sup_unverified",
        )
        .await;
        assert_eq!(
            verdict.run_integrity.unwrap().run.unverified_nodes,
            Some(1.0)
        );
    });
}

#[test]
fn supervisor_path_a_run_with_no_node_that_ran_carries_no_integrity_rather_than_a_clean_finish() {
    virtual_run(async {
        let mut wrote = ended("n1", TerminalKey::Done, "kimi-k2");
        wrote.artifacts = vec![ledger_artifact()];
        let verdict = supervised_verdict(vec![wrote], None, "task_sup_control").await;
        assert!(verdict.run_integrity.is_some());

        let skipped = node_with("n1", |n| {
            n.status = NodeStatus::Skipped;
            n.artifacts = vec![ledger_artifact()];
        });
        let none = supervised_verdict(vec![skipped], None, "task_sup_none").await;
        assert_eq!(none.run_integrity, None);
    });
}

#[test]
fn direct_path_a_worker_that_stopped_on_a_loop_carries_task_stuck_and_its_model() {
    virtual_run(async {
        let mut result = worker(
            "I got stuck on this task after multiple approaches.",
            &["Assets/Player.cs"],
            &[],
        );
        result.final_summary = js("stuck");
        result.reason = Some("verdict-stop:loop-detected".into());
        result.model = Some("glm-5".into());
        let mocks = direct_mocks(result);
        let verdict = settle(&mocks, named("task_worker_stuck")).await;
        assert_eq!(verdict.tests_green, None);
        let integrity = verdict.run_integrity.unwrap();
        assert_eq!(
            integrity.run,
            RunIntegrity {
                terminal_keys: vec![TerminalKey::TaskStuck],
                worst: TerminalKey::TaskStuck,
                source: RunIntegritySource::Spine,
                worker_models: vec!["glm-5".into()],
                nodes: None,
                unverified_nodes: None,
            }
        );
        assert_eq!(integrity.infrastructure_errors, None);
    });
}
