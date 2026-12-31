//! What the ported tests of the original reach on a prototype-built executor: its private
//! methods, its mission fields, and the methods they replace on the instance. Tests only.

use super::ports::ExecutorTasks;
use std::cell::RefCell;
use std::rc::Rc;

use hashlink::LinkedHashSet;
use sb_contracts::AppError;
use sb_contracts::goals::types::GoalTree;
use sb_contracts::tasks::orchestrator_contract::ProgressSink;
use sb_contracts::tasks::types::Task;
use sb_js::JsString;
use sb_rt::{AbortController, AbortReason, AbortSignal};

use super::mission_recovery::KeepAlive;
use super::scheduler::{BackgroundExecutor, QueueEntry};

type ReasonStub = Rc<dyn Fn(&JsString) -> bool>;
type RootStub = Rc<dyn Fn(&Task) -> String>;

/// Methods replaced on one instance. An empty field leaves the method as it is.
#[derive(Clone, Default)]
pub struct MethodStubs {
    pub all_providers_cooling_down_ms: Option<Rc<dyn Fn() -> f64>>,
    pub lineage_root_task_id: Option<RootStub>,
    pub is_lineage_cancelled: Option<bool>,
    /// `lineageTipOf = () => null`.
    pub no_lineage_tip: bool,
    pub budget_still_walls: Option<bool>,
    pub completed_node_count: Option<Rc<dyn Fn() -> Option<f64>>>,
    /// Called instead of the integration.
    pub integrate_milestone_branches: Option<Rc<dyn Fn()>>,
    /// `scheduleMissionKeepAlive` replaced: given the reason, answers what the method does.
    pub mission_keep_alive: Option<ReasonStub>,
}

#[derive(Default)]
pub(super) struct Stubbed(RefCell<MethodStubs>);

impl Stubbed {
    pub(super) fn get(&self) -> MethodStubs {
        self.0.borrow().clone()
    }
}

impl BackgroundExecutor {
    pub fn stub_methods(&self, set: impl FnOnce(&mut MethodStubs)) {
        set(&mut self.stubs.0.borrow_mut());
    }

    /// `scheduleMissionKeepAlive(task, reason, { spendAttempt, budgetWait })`.
    pub fn schedule_mission_keep_alive_for_tests(
        &self,
        task: &Task,
        reason: &str,
        spend_attempt: Option<bool>,
        budget_wait: bool,
    ) -> Result<bool, AppError> {
        self.schedule_mission_keep_alive(
            task,
            &JsString::from(reason),
            Some(KeepAlive {
                spend_attempt,
                budget_wait,
            }),
        )
    }

    pub fn schedule_keep_alive_rearm_for_tests(&self) {
        self.schedule_keep_alive_rearm();
    }

    pub fn auto_resume_blocked_goal_for_tests(
        &self,
        task: &Task,
        root_id: &str,
        succeeded: f64,
        node_outcomes: &[&str],
        stopped: &str,
    ) -> Result<(), AppError> {
        let outcomes: Vec<JsString> = node_outcomes.iter().map(|o| JsString::from(*o)).collect();
        self.auto_resume_blocked_goal(
            task,
            Some(root_id),
            succeeded,
            &outcomes,
            &JsString::from(stopped),
        )
    }

    pub fn settle_watchdog_abort_if_hung_for_tests(
        &self,
        task: &Task,
        external_signal: Option<&AbortSignal>,
        abort_reason: Option<&AbortReason>,
    ) -> Result<bool, AppError> {
        self.settle_watchdog_abort_if_hung(task, external_signal, abort_reason)
    }

    pub fn lineage_root_task_id_for_tests(&self, task: &Task) -> Result<String, AppError> {
        self.lineage_root_task_id(task)
    }

    /// `executeTask(entry)`, without the queue and its watchdog.
    pub async fn execute_task_for_tests(
        self,
        task: Task,
        signal: AbortSignal,
        on_progress: ProgressSink,
    ) -> Result<(), AppError> {
        self.execute_task(QueueEntry {
            task,
            signal,
            on_progress,
            external_signal: None,
            on_settling: None,
        })
        .await
    }

    /// `queue.push({ task, signal, onProgress })`: queued without the queue being run.
    pub fn push_queued_for_tests(
        &self,
        task: Task,
        signal: AbortSignal,
        on_progress: ProgressSink,
    ) {
        self.queue.borrow_mut().push(QueueEntry {
            task,
            signal,
            on_progress,
            external_signal: None,
            on_settling: None,
        });
    }

    /// `queue.splice(index, 1)`.
    pub fn remove_queued_for_tests(&self, index: usize) {
        self.queue.borrow_mut().remove(index);
    }

    pub fn find_next_runnable_index_for_tests(&self) -> Result<Option<usize>, AppError> {
        self.find_next_runnable_index()
    }

    pub fn mission_retries_for_tests(&self, key: &str) -> Option<f64> {
        self.mission.mission_retries.borrow().get(key).copied()
    }

    pub fn mission_retries_len_for_tests(&self) -> usize {
        self.mission.mission_retries.borrow().len()
    }

    /// The tracker `set_daemon_budget_tracker` was given.
    pub fn daemon_budget_tracker_for_tests(
        &self,
    ) -> Option<std::rc::Rc<sb_budget::daemon::budget::budget_tracker::BudgetTracker>> {
        self.daemon_budget_tracker.borrow().clone()
    }

    /// The manager `set_task_manager` was given.
    pub fn task_manager_for_tests(&self) -> Option<Rc<dyn ExecutorTasks>> {
        self.task_manager.borrow().clone()
    }

    /// Whether the campaign layer's design documents are wired.
    pub fn has_campaign_design_docs_for_tests(&self) -> bool {
        self.campaign_design_docs.borrow().is_some()
    }

    pub fn set_mission_retries_for_tests(&self, key: &str, spent: f64) {
        self.mission
            .mission_retries
            .borrow_mut()
            .insert(key.to_owned(), spent);
    }

    pub fn keep_alive_escalated_for_tests(&self) -> bool {
        self.mission.keep_alive_escalated.get()
    }

    pub fn set_keep_alive_escalated_for_tests(&self, escalated: bool) {
        self.mission.keep_alive_escalated.set(escalated);
    }

    pub fn reap_stuck_tasks_for_tests(&self) -> Result<(), AppError> {
        self.reap_stuck_tasks()
    }

    pub fn reap_lost_workspaces_for_tests(&self) -> Result<(), AppError> {
        self.reap_lost_workspaces()
    }

    /// The abort handle of the first run in flight.
    pub fn first_inflight_for_tests(&self) -> Option<AbortController> {
        self.inflight.borrow().values().next().cloned()
    }

    /// `emitGoalNarrative(task, tree, nodeId)`.
    pub fn emit_goal_narrative_for_tests(
        &self,
        task: &Task,
        tree: &GoalTree,
        node_id: Option<&str>,
    ) -> Result<(), AppError> {
        self.emit_narrative(task, tree, node_id)
    }

    /// `integrateMilestoneBranches(task, baseline)`; what it throws, as text.
    pub async fn integrate_milestone_branches_for_tests(
        &self,
        task: &Task,
        baseline: Option<&LinkedHashSet<String>>,
    ) -> Result<(), String> {
        self.integrate_milestone_branches(task, baseline)
            .await
            .map_err(|e| e.to_string())
    }

    pub async fn snapshot_integration_baseline_for_tests(&self) -> Option<LinkedHashSet<String>> {
        self.snapshot_integration_baseline().await
    }
}
