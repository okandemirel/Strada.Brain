//! One task run from admission to result: the worker run and its envelope, supervisor
//! admission, the task-scoped lease and the one terminal the run ends in.

use std::cell::RefCell;
use std::rc::Rc;

use hashlink::LinkedHashSet;
use sb_agent::agents::liveness_hub::subscribe_task_liveness;
use sb_agent::agents::orchestrator::{
    SupervisorAdmissionDecision, SupervisorAdmissionReason, SupervisorAdmissionRequest,
};
use sb_contracts::AppError;
use sb_contracts::agent_core::control::budget::ChildBudget;
use sb_contracts::agent_core::events::agent_event::{ProgressInput, agent_event_to_task_progress};
use sb_contracts::agents::agent_state::AgentState;
use sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_contracts::agents::multi::workspace_lease_manager::WorkspaceLease;
use sb_contracts::agents::providers::provider_core_interface::UserContent;
use sb_contracts::agents::supervisor::supervisor_types::{
    NodeWorkspaces, WorkerRunMode, WorkerRunResult, WorkerRunStatus, WorkerUsageEvent,
    WorkspacePolicy,
};
use sb_contracts::channels::channel_messages_interface::Attachment;
use sb_contracts::daemon::daemon_types::TaskOrigin;
use sb_contracts::goals::types::GoalTree;
use sb_contracts::supervisor::supervisor_types::{NodeStatus, SupervisorResult};
use sb_contracts::tasks::orchestrator_contract::{IOrchestrator, ProgressSink};
use sb_contracts::tasks::test_verdict::{TaskRunIntegrity, TaskTestVerdict};
use sb_contracts::tasks::types::{
    GoalContext, SupervisorMode, Task, TaskProgressKind, TaskProgressSignal, TaskProgressUpdate,
    TaskStatus, TaskUsageEvent, TaskWorkspacePolicy,
};
use sb_engine::agent_core::runner::agent_runner::{
    AgentRunRequest, IOStrategy, RunnerMode, to_worker_run_result,
};
use sb_goals::supervisor::supervisor_feedback::normalize_supervisor_progress_markdown;
use sb_js::JsString;
use sb_js::json::Value;
use sb_log::logger::{Level, MetaValue};
use sb_records::tasks::test_verdict::{
    SettledNode, SettledNodeStatus, TestEvidence, derive_test_verdict, run_integrity_of_nodes,
    run_integrity_of_run,
};
use sb_rt::{AbortController, AbortSignal, Thrown, date_now, start, yield_now};
use sb_values::agents::autonomy::terminal_outcome::RunStatus;
use sb_verify::agents::autonomy::run_design_doc::RunDesignDoc;
use sb_workspace::agents::multi::kept_lease::{KeptLease, keep_lease_for_salvage};
use sb_workspace::agents::multi::workspace_lease_manager::WorkspaceLeaseRequest;
use sb_workspace::tasks::publication::{
    LeaseCommitResult, PublicationVerdict, judge_publication, recorder_output_in,
};

use super::goal_projection::{conversation_scope, kickoff_progress_signal, monitor_scope, signal};
use super::log;
use super::mission_recovery::KeepAlive;
use super::ports::{SupervisorAdmitter, admitter_of};
use super::run_budget::Reserved;
use super::scheduler::{BackgroundExecutor, DesignDocs, DevKnowledgeHook, QueueEntry};
use super::supervision::{awaits_a_person, reason_text};
use crate::tasks::budget_wait::BUDGET_WAIT_MARKER;
use crate::tasks::node_outcome_summary::summarise_node_outcomes;
use crate::tasks::pending_question::{awaits_answer, question_notice_for};
use crate::tasks::terminal_message::terminal_message;

/// What the dev-knowledge completion hook is told of a settled run.
#[derive(Clone, Debug, PartialEq)]
pub struct DevKnowledgeNote {
    pub goal: JsString,
    pub success: bool,
    pub reason: Option<JsString>,
    pub task_run_id: String,
    pub touched_files: Vec<String>,
    pub iterations_used: f64,
    pub error_count: f64,
}

/// The parameters of one worker run.
pub struct WorkerRunParams {
    pub mode: WorkerRunMode,
    pub prompt: JsString,
    pub signal: AbortSignal,
    pub on_progress: ProgressSink,
    pub chat_id: String,
    pub task_run_id: String,
    pub channel_type: String,
    pub conversation_id: Option<String>,
    pub user_id: Option<String>,
    pub assigned_provider: Option<String>,
    pub assigned_model: Option<String>,
    pub attachments: Option<Vec<Attachment>>,
    pub user_content: Option<Option<UserContent>>,
    pub on_usage: Option<Rc<dyn Fn(WorkerUsageEvent)>>,
    pub workspace_lease: Option<Rc<dyn WorkspaceLease>>,
    pub workspace_source_root: Option<String>,
    /// "none": no lease at all, not even the fallback.
    pub workspace_policy: Option<TaskWorkspacePolicy>,
    pub supervisor_mode: Option<SupervisorMode>,
    pub goal_context: Option<GoalContext>,
    pub monitor_scope: Option<String>,
    /// A supervisor node's slice of the supervisor run's budget.
    pub child_budget: Option<ChildBudget>,
}

#[derive(Clone, Debug, Default)]
pub struct WorkerRunOutput {
    pub output: JsString,
    pub worker_result: Option<WorkerRunResult>,
}

fn joined(parts: &[&JsString]) -> JsString {
    JsString::from_units(
        parts
            .iter()
            .flat_map(|p| p.units().iter().copied())
            .collect(),
    )
}

/// `outcome.output + tail`.
fn with_tail(output: &JsString, tail: &str) -> JsString {
    joined(&[output, &tail.into()])
}

fn or_else(text: &JsString, fallback: &str) -> JsString {
    if text.is_empty() {
        fallback.into()
    } else {
        text.clone()
    }
}

fn not_initialized(error: sb_log::logger::NotInitialized) -> AppError {
    AppError::new(error.to_string())
}

fn info(message: &str, fields: log::Fields<'_>) -> Result<(), AppError> {
    log::strict(Level::Info, message, fields).map_err(not_initialized)
}

fn warn(message: &str, fields: log::Fields<'_>) -> Result<(), AppError> {
    log::strict(Level::Warn, message, fields).map_err(not_initialized)
}

fn heartbeat() -> TaskProgressUpdate {
    TaskProgressUpdate::Signal(TaskProgressSignal {
        kind: TaskProgressKind::Heartbeat,
        message: JsString::new(),
        user_summary: None,
        reason: None,
        files: None,
        tool_names: None,
        delegation_type: None,
    })
}

/// The words of the two publication paths' log lines.
struct CommitWords {
    committed: &'static str,
    deletions: &'static str,
    conflicts: &'static str,
    failed: &'static str,
    threw: &'static str,
    error: &'static str,
}

const WORKER_WORDS: CommitWords = CommitWords {
    committed: "Workspace lease committed",
    deletions: "Workspace lease deletions were not applied — the source keeps files the agent removed",
    conflicts: "Workspace lease had conflicting files — source kept, agent copy quarantined",
    failed: "Workspace lease commit could not process some files",
    threw: "the workspace commit threw before the worker's files reached the project",
    error: "Workspace lease commit failed — the lease is KEPT for salvage",
};

const TASK_WORDS: CommitWords = CommitWords {
    committed: "Task workspace committed",
    deletions: "Task workspace deletions were not applied — the project keeps files the agent removed",
    conflicts: "Task workspace had conflicting files — project kept, agent copy quarantined",
    failed: "Task workspace commit could not process some files",
    threw: "the workspace commit threw before the work reached the project",
    error: "Task workspace commit failed — the lease is KEPT for salvage",
};

fn kept(lease: &dyn WorkspaceLease) -> KeptLease {
    KeptLease {
        path: lease.path(),
        lease_root: lease.lease_root(),
    }
}

fn keep(lease: &dyn WorkspaceLease, message: &str, fields: &[(&str, &str)]) {
    let mut meta = sb_log::logger::Meta::new();
    for (name, value) in fields {
        meta.insert(*name, (*value).to_owned());
    }
    keep_lease_for_salvage(&kept(lease), message, meta);
}

fn first_twenty(files: &[String]) -> MetaValue {
    MetaValue::from(files.iter().take(20).cloned().collect::<Vec<_>>())
}

struct NoopIo {
    mode: RunnerMode,
    on_progress: ProgressSink,
    signal: AbortSignal,
}

impl IOStrategy for NoopIo {
    fn mode(&self) -> RunnerMode {
        self.mode
    }
    fn on_event(&self, event: ProgressInput) -> Result<(), Thrown> {
        (self.on_progress)(agent_event_to_task_progress(event));
        Ok(())
    }
    // Background and worker runs never deliver to a channel: the result carries the text.
    fn deliver_final(&self, _text: &JsString, _state: &AgentState) -> Result<(), Thrown> {
        Ok(())
    }
    fn external_signal(&self) -> AbortSignal {
        self.signal.clone()
    }
}

#[derive(Clone)]
struct TopLevelAdmission {
    decision: SupervisorAdmissionDecision,
    goal_tree: Option<GoalTree>,
    goal_started_at: f64,
}

impl TopLevelAdmission {
    fn direct(reason: SupervisorAdmissionReason) -> Self {
        Self {
            decision: SupervisorAdmissionDecision::DirectWorker(reason),
            goal_tree: None,
            goal_started_at: 0.0,
        }
    }
}

/// What the run has settled so far, shared by its body, its catch and its finally.
#[derive(Default)]
struct RunState {
    lease: Option<Rc<dyn WorkspaceLease>>,
    request_failed: bool,
    integrate_after_write_back: bool,
    /// The integration branches that existed before this run.
    baseline: Option<LinkedHashSet<String>>,
    /// A success that is not announced until its files are in the project.
    pending_completion: Option<JsString>,
    /// The goal-tree completion that travels with it.
    pending_goal_completion: Option<(GoalTree, f64, f64)>,
    active_goal_tree: Option<GoalTree>,
}

impl BackgroundExecutor {
    pub fn set_campaign_design_docs(&self, resolve: DesignDocs) {
        *self.campaign_design_docs.borrow_mut() = Some(resolve);
    }

    /// The GDD a task's runs are held to; `None` for a task that serves no campaign.
    pub(super) fn design_doc_for(&self, task: &Task) -> Option<RunDesignDoc> {
        let campaign_id = task.campaign_id.as_deref()?;
        let resolve = self.campaign_design_docs.borrow().clone()?;
        match resolve(campaign_id) {
            Ok(doc) => Some(doc),
            Err(error) => {
                // An unreadable campaign row must not stop the queue.
                log::log(
                    Level::Warn,
                    "Campaign GDD lookup failed",
                    &[
                        ("taskId", task.id.as_str().into()),
                        ("campaignId", campaign_id.into()),
                        ("error", error.message.into()),
                    ],
                );
                None
            }
        }
    }

    pub fn set_dev_knowledge_completion_hook(&self, hook: DevKnowledgeHook) {
        *self.dev_knowledge_hook.borrow_mut() = Some(hook);
    }

    /// Persist the settle-time test verdict on the task row. A run that wrote files and
    /// observed no test run records that; it is never a pass.
    fn record_test_verdict(
        &self,
        task_id: &str,
        verdict: TaskTestVerdict,
        files_written: usize,
        integrity: Option<TaskRunIntegrity>,
    ) {
        let unobserved = |verdict: TaskTestVerdict, detail: String| TaskTestVerdict {
            tests_green: None,
            detail: detail.as_str().into(),
            ..verdict
        };
        let base = if verdict.tests_green.is_some() {
            verdict
        } else if files_written > 0 {
            unobserved(
                verdict,
                format!("no test run observed ({files_written} file(s) written)"),
            )
        } else if verdict.asset_sourcing_blind.is_some() || integrity.is_some() {
            unobserved(verdict, "no test run observed".to_owned())
        } else {
            return;
        };
        let row = match integrity {
            Some(integrity) => TaskTestVerdict {
                run_integrity: Some(integrity),
                ..base
            },
            None => base,
        };
        if let Some(manager) = self.manager() {
            manager.set_verification(task_id, &row);
        }
    }

    async fn resolve_top_level_admission(
        self,
        task: Task,
        orchestrator: Rc<dyn IOrchestrator>,
        abort: AbortSignal,
        on_progress: ProgressSink,
        workspace_lease: Option<Rc<dyn WorkspaceLease>>,
    ) -> Result<TopLevelAdmission, AppError> {
        if task.supervisor_mode == Some(SupervisorMode::Off) && task.goal_tree.is_none() {
            return Ok(TopLevelAdmission::direct(
                SupervisorAdmissionReason::SupervisorOff,
            ));
        }
        let Some(admitter): Option<Rc<dyn SupervisorAdmitter>> = admitter_of(orchestrator.as_ref())
        else {
            return Ok(TopLevelAdmission::direct(
                SupervisorAdmissionReason::Unavailable,
            ));
        };

        let last_summary = Rc::new(RefCell::new(JsString::new()));
        let emit: Rc<dyn Fn(JsString)> = {
            let on_progress = on_progress.clone();
            Rc::new(move |summary: JsString| {
                let normalized = JsString::from_units(sb_js::trim_units(summary.units()).to_vec());
                if normalized.is_empty() || normalized == *last_summary.borrow() {
                    return;
                }
                *last_summary.borrow_mut() = normalized.clone();
                on_progress(TaskProgressUpdate::Signal(signal(
                    TaskProgressKind::Goal,
                    "Supervisor update".into(),
                    normalized,
                )));
            })
        };
        let goal: Rc<RefCell<Option<(GoalTree, f64)>>> = Rc::default();
        let failed: Rc<RefCell<Option<AppError>>> = Rc::default();

        let on_usage = self.build_usage_recorder(&task);
        let on_goal_decomposed: Rc<dyn Fn(GoalTree)> = {
            let (me, task, on_progress) = (self.clone(), task.clone(), on_progress.clone());
            let (goal, failed) = (goal.clone(), failed.clone());
            Rc::new(move |tree: GoalTree| {
                *goal.borrow_mut() = Some((tree.clone(), date_now()));
                if let Err(error) = me.begin_goal_execution(&task, &tree, &on_progress) {
                    failed.borrow_mut().get_or_insert(error);
                }
            })
        };
        let request = SupervisorAdmissionRequest {
            prompt: task.prompt.clone(),
            chat_id: task.chat_id.clone(),
            channel_type: Some(task.channel_type.clone()),
            conversation_id: task.conversation_id.clone(),
            user_id: task.user_id.clone(),
            signal: Some(abort),
            goal_tree: task.goal_tree.clone(),
            user_content: task.user_content.clone(),
            attachments: task.attachments.clone(),
            task_run_id: Some(task.id.clone()),
            on_usage,
            workspace_lease,
            workspace_policy: task.workspace_policy.map(|_| WorkspacePolicy::None),
            // Only an executor that can mint leases may promise one per node.
            node_workspaces: (self.workspace_lease_manager.is_some()
                && task.workspace_policy.is_none())
            .then_some(NodeWorkspaces::PerNode),
            on_goal_decomposed: Some(on_goal_decomposed),
            on_liveness: Some({
                let on_progress = on_progress.clone();
                Rc::new(move || on_progress(heartbeat()))
            }),
            on_activated: Some({
                let emit = emit.clone();
                Rc::new(move |activation| {
                    emit(normalize_supervisor_progress_markdown(&activation.markdown));
                    Box::pin(std::future::ready(Ok(())))
                })
            }),
            report_update: Some(Rc::new(move |markdown: JsString| {
                emit(normalize_supervisor_progress_markdown(&markdown));
                None
            })),
        };
        let decision = start(admitter.evaluate_supervisor_admission(request)).await?;
        // What `onGoalDecomposed` threw reaches the caller of the callback in the original.
        if let Some(error) = failed.borrow_mut().take() {
            return Err(error);
        }
        let (goal_tree, goal_started_at) = match goal.borrow_mut().take() {
            Some((tree, started)) => (Some(tree), started),
            None => (None, 0.0),
        };
        Ok(TopLevelAdmission {
            decision,
            goal_tree,
            goal_started_at,
        })
    }

    async fn execute_worker_run(
        self,
        orchestrator: Rc<dyn IOrchestrator>,
        params: WorkerRunParams,
        workspace_lease_retained: bool,
    ) -> Result<WorkerRunOutput, AppError> {
        // "delegated" is a supervisor node, anything else a worker; the exact mode is kept.
        let mode = if params.mode == WorkerRunMode::Delegated {
            RunnerMode::SupervisorNode
        } else {
            RunnerMode::Worker
        };
        let runner = self.runners.select(&orchestrator, mode)?;
        let io = Rc::new(NoopIo {
            mode,
            on_progress: params.on_progress,
            signal: params.signal,
        });
        let request = AgentRunRequest {
            prompt: params.prompt,
            worker_mode: Some(params.mode),
            chat_id: params.chat_id,
            channel_type: params.channel_type,
            conversation_id: params.conversation_id,
            user_id: params.user_id,
            instinct_owner: None,
            task_run_id: Some(params.task_run_id),
            attachments: params.attachments,
            user_content: params.user_content,
            assigned_provider: params.assigned_provider,
            assigned_model: params.assigned_model,
            parent_metric_id: None,
            workspace_lease: params.workspace_lease,
            workspace_lease_retained: Some(workspace_lease_retained),
            workspace_policy: params.workspace_policy,
            supervisor_mode: params.supervisor_mode,
            goal_context: params.goal_context,
            monitor_scope: params.monitor_scope,
            on_usage: params.on_usage,
            interactive_session: None,
            max_epochs: None,
            parent_clock_view: None,
            child_budget: params.child_budget,
        };
        let result = start(runner.run(request, io)).await?;
        Ok(WorkerRunOutput {
            output: result.final_text.clone(),
            worker_result: Some(to_worker_run_result(&result)),
        })
    }

    /// `await Promise.resolve().then(() => lease.commit()).then(handle).catch(..)`: what the
    /// publication lost, and what it has to say.
    async fn publish(
        &self,
        task_id: &str,
        lease: &Rc<dyn WorkspaceLease>,
        words: &CommitWords,
    ) -> PublicationVerdict {
        yield_now().await;
        let committing = {
            let lease = lease.clone();
            start(async move { lease.commit().await })
        };
        yield_now().await;
        let committed = committing.await;
        yield_now().await;
        let mut verdict = PublicationVerdict::default();
        let handled = committed
            .and_then(|raw| self.settle_commit(task_id, &lease.path(), &raw, words, &mut verdict));
        match handled {
            Ok(()) => {
                yield_now().await;
                yield_now().await;
            }
            Err(error) => {
                yield_now().await;
                verdict.loss = Some(format!("{} ({})", words.threw, error.message));
                log::log(
                    Level::Error,
                    words.error,
                    &[("error", error.message.into())],
                );
                yield_now().await;
            }
        }
        verdict
    }

    fn settle_commit(
        &self,
        task_id: &str,
        lease_path: &str,
        result: &WorkspaceCommitResult,
        words: &CommitWords,
        verdict: &mut PublicationVerdict,
    ) -> Result<(), AppError> {
        self.notify_workspace_committed(task_id, &result.written, &result.deleted);
        if !result.written.is_empty() {
            info(
                words.committed,
                &[
                    ("files", (result.written.len() as f64).into()),
                    ("conflicts", (result.conflicts.len() as f64).into()),
                    ("deletionsDeclined", (result.removed.len() as f64).into()),
                    ("deletionsApplied", (result.deleted.len() as f64).into()),
                ],
            )?;
        }
        if !result.removed.is_empty() {
            warn(
                words.deletions,
                &[
                    ("count", (result.removed.len() as f64).into()),
                    ("removed", first_twenty(&result.removed)),
                ],
            )?;
        }
        if !result.conflicts.is_empty() {
            // The agent's version is preserved, so nothing is lost to a race.
            let mut fields = vec![("conflicts", first_twenty(&result.conflicts))];
            if let Some(under) = &result.conflicts_quarantined_under {
                fields.push(("quarantinedUnder", under.as_str().into()));
            }
            warn(words.conflicts, &fields)?;
        }
        if !result.failed.is_empty() {
            warn(
                words.failed,
                &[
                    ("count", (result.failed.len() as f64).into()),
                    ("failed", first_twenty(&result.failed)),
                ],
            )?;
        }
        // One adjudicator for both publication paths.
        let raw = LeaseCommitResult {
            written: Some(result.written.clone()),
            conflicts: Some(result.conflicts.clone()),
            removed: Some(result.removed.clone()),
            failed: Some(result.failed.clone()),
            quarantined: Some(result.quarantined),
        };
        let owned = recorder_output_in(lease_path, &result.conflicts);
        *verdict =
            judge_publication(&raw, Some(&owned)).map_err(|e| AppError::new(e.to_string()))?;
        Ok(())
    }

    /// `await lease.release().catch(warn)`.
    async fn release_lease(&self, lease: &Rc<dyn WorkspaceLease>, failed: &str) {
        let releasing = {
            let lease = lease.clone();
            start(async move { lease.release().await })
        };
        if let Err(error) = releasing.await {
            log::log(Level::Warn, failed, &[("error", error.message.into())]);
        }
        yield_now().await;
    }

    /// One worker run in its own lease when the caller brought none.
    pub async fn run_worker_envelope(
        self,
        orchestrator: Rc<dyn IOrchestrator>,
        mut params: WorkerRunParams,
    ) -> Result<WorkerRunOutput, AppError> {
        let callers_lease = params.workspace_lease.is_some();
        let task_run_id = params.task_run_id.clone();
        let mut lease = params.workspace_lease.clone();
        if lease.is_none()
            && params.workspace_policy.is_none()
            && let Some(manager) = self.workspace_lease_manager.clone()
        {
            let source_root = params
                .workspace_source_root
                .clone()
                .filter(|root| !root.is_empty());
            let request = WorkspaceLeaseRequest {
                label: Some(format!("{}-worker-{task_run_id}", params.mode.as_str())),
                worker_id: Some(task_run_id.clone()),
                force_temp_copy: source_root.is_some(),
                source_root,
            };
            lease = Some(start(manager.acquire_lease(request)).await?);
        }
        let own = lease.clone().filter(|_| !callers_lease);
        // The reaper's handle on this run: a supervisor node's lease is watched under its run
        // id, which no task carries.
        let caller_signal = params.signal.clone();
        let reap = own.as_ref().map(|_| AbortController::new());
        if let (Some(reap), Some(lease)) = (&reap, &own) {
            params.signal = AbortSignal::any(&[caller_signal.clone(), reap.signal().clone()]);
            self.inflight_workspace_paths
                .borrow_mut()
                .insert(task_run_id.clone(), lease.path());
            self.inflight_workspace_runs
                .borrow_mut()
                .insert(task_run_id.clone(), reap.clone());
        }
        params.workspace_lease = lease;

        let ran = start(
            self.clone()
                .execute_worker_run(orchestrator, params, own.is_none()),
        )
        .await;

        // What publication lost, and what it declined.
        let mut verdict = PublicationVerdict::default();
        if let (Some(reap), Some(lease)) = (&reap, &own) {
            self.inflight_workspace_paths
                .borrow_mut()
                .remove(&task_run_id);
            let ours = self
                .inflight_workspace_runs
                .borrow()
                .get(&task_run_id)
                .is_some_and(|held| held.signal().ptr_eq(reap.signal()));
            if ours {
                self.inflight_workspace_runs
                    .borrow_mut()
                    .remove(&task_run_id);
            }
            // Commit before release: release deletes the lease directory.
            verdict = self.publish(&task_run_id, lease, &WORKER_WORDS).await;
            if let Some(loss) = &verdict.loss {
                // Not released: with the commit unfinished those bytes exist nowhere else.
                keep(
                    lease.as_ref(),
                    "Workspace lease NOT released — its work has not been published",
                    &[("workspace", &lease.path()), ("reason", loss)],
                );
            } else {
                self.release_lease(lease, "Workspace lease release failed")
                    .await;
            }
        }
        let mut settled = ran?;
        let lost = verdict.loss.as_ref().map(|loss| {
            format!("\n\nPUBLICATION FAILED: {loss}. The workspace is kept for salvage.")
        });
        // A reaped run did not finish, whatever it reports.
        if let Some(reap) = &reap
            && reap.signal().aborted()
            && !caller_signal.aborted()
        {
            let reaped = JsString::from(reason_text(reap.signal().reason().as_ref()).as_str());
            let tail = lost.unwrap_or_default();
            settled.output = joined(&[
                &settled.output,
                &"\n\nRUN STOPPED: ".into(),
                &reaped,
                &tail.as_str().into(),
            ]);
            if let Some(worker) = &mut settled.worker_result {
                worker.status = WorkerRunStatus::Failed;
                worker.reason = Some(reaped.slice(0, Some(300)));
            }
            return Ok(settled);
        }
        let Some(lost) = lost else {
            if let Some(note) = &verdict.note {
                settled.output =
                    with_tail(&settled.output, &format!("\n\nPUBLICATION NOTE: {note}"));
            }
            return Ok(settled);
        };
        settled.output = with_tail(&settled.output, &lost);
        if let Some(worker) = &mut settled.worker_result {
            let loss = verdict.loss.unwrap_or_default();
            worker.status = WorkerRunStatus::Failed;
            worker.reason = Some(
                JsString::from(format!("publication failed: {loss}").as_str()).slice(0, Some(300)),
            );
        }
        Ok(settled)
    }

    pub(super) async fn execute_task(self, entry: QueueEntry) -> Result<(), AppError> {
        let task = entry.task.clone();
        let abort = entry.signal.clone();
        let on_progress = entry.on_progress.clone();
        sb_log::get_logger().map_err(not_initialized)?;
        let orchestrator = task
            .orchestrator
            .clone()
            .unwrap_or_else(|| self.orchestrator.clone());
        // Every tool execution re-arms the inactivity window.
        orchestrator.set_liveness_callback({
            let on_progress = on_progress.clone();
            Rc::new(move || on_progress(heartbeat()))
        });
        let Some(manager) = self.manager() else {
            log::strict(
                Level::Error,
                "TaskManager not set on BackgroundExecutor",
                &[],
            )
            .map_err(not_initialized)?;
            return Ok(());
        };
        if abort.aborted() {
            return Ok(());
        }
        // A wave's tools run on other orchestrator instances; the hub relays them by chat.
        // Subscribed only past the early returns: the end of the run is what unsubscribes.
        let unsubscribe = subscribe_task_liveness(&task.chat_id, {
            let (me, id) = (self.clone(), task.id.clone());
            Rc::new(move || {
                if let Some(manager) = me.manager() {
                    // Liveness must never break the run.
                    let _ = manager.touch(&id);
                }
                Ok(())
            })
        });

        manager.update_status(&task.id, TaskStatus::Executing)?;
        on_progress(kickoff_progress_signal(&task));

        let scope = conversation_scope(&task);
        // A sub-goal of a parent goal joins the parent's monitor episode. Monitor only.
        let parent_scope = monitor_scope(&task);
        let is_root_run = parent_scope.as_ref().is_none_or(|parent| *parent == scope);
        let monitor = self.monitor_lifecycle.borrow().clone();
        if let Some(monitor) = &monitor {
            let prompt = task.prompt.to_string_lossy();
            if is_root_run {
                monitor.request_start(scope.clone(), prompt, None)?;
            } else {
                monitor.join_episode(scope.clone(), prompt, parent_scope.clone())?;
            }
        }

        let mut state = RunState::default();
        // Headroom is held before any cost is booked; released on cancel and at the end.
        let reserved = self.reserve_run_budget(&task);
        let cancel_listener =
            matches!(&reserved, Some(Reserved::Id(id)) if !id.is_empty()).then(|| {
                let (me, task) = (self.clone(), task.clone());
                abort.add_listener(move |_| {
                    me.release_run_budget(&task);
                    Ok(())
                })
            });

        let ran = if matches!(reserved, Some(Reserved::Refused)) {
            self.refuse_for_budget(&task, &mut state)
        } else {
            self.run_admitted(&entry, &orchestrator, &mut state).await
        };
        let caught = match ran {
            Ok(()) => Ok(()),
            Err(error) => self.caught_run_error(&entry, &mut state, &error),
        };

        // The run is over on every path: nothing keeps holding headroom.
        if let Some(listener) = cancel_listener {
            abort.remove_listener(listener);
        }
        self.release_run_budget(&task);
        unsubscribe();
        // Settling: the watchdog stops and the lost-workspace reaper forgets the lease.
        if let Some(settling) = &entry.on_settling {
            settling();
        }
        self.inflight_workspace_paths.borrow_mut().remove(&task.id);
        self.finish_run(&entry, &mut state).await?;
        // Read again: one that was set while the run was on still hears of its end.
        let monitor = self.monitor_lifecycle.borrow().clone();
        if let Some(monitor) = &monitor {
            if is_root_run {
                monitor.request_end(scope, Some(state.request_failed), None)?;
            } else {
                monitor.join_episode_end(scope, Some(state.request_failed), parent_scope)?;
            }
        }
        caught
    }

    /// The wallet cannot carry this run beside what is in flight: a budget wait, not a verdict
    /// about the work.
    fn refuse_for_budget(&self, task: &Task, state: &mut RunState) -> Result<(), AppError> {
        let waiting = JsString::from(
            format!("Task not started: the wallet cannot carry this run beside the work already in flight. {BUDGET_WAIT_MARKER}")
                .as_str(),
        );
        log::safe(
            Level::Warn,
            "A task run was refused for want of budget headroom",
            &[("taskId", task.id.as_str().into())],
        );
        state.request_failed = true;
        // An escalation already wrote the row's outcome.
        let wait = KeepAlive {
            spend_attempt: None,
            budget_wait: true,
        };
        if !self.schedule_mission_keep_alive(task, &waiting, Some(wait))?
            && !self.mission.keep_alive_escalated.get()
            && let Some(manager) = self.manager()
        {
            manager.block(&task.id, &waiting)?;
        }
        Ok(())
    }

    /// An aborted run's terminal: the watchdog's when no person cancelled.
    fn settle_aborted(&self, entry: &QueueEntry, state: &mut RunState) -> Result<(), AppError> {
        if self.settle_watchdog_abort_if_hung(
            &entry.task,
            entry.external_signal.as_ref(),
            entry.signal.reason().as_ref(),
        )? {
            state.request_failed = true;
        }
        Ok(())
    }

    async fn run_admitted(
        &self,
        entry: &QueueEntry,
        orchestrator: &Rc<dyn IOrchestrator>,
        state: &mut RunState,
    ) -> Result<(), AppError> {
        let task = &entry.task;
        let abort = &entry.signal;
        // supervisorMode "off": one agent, no plan, no task lease.
        let single_agent = task.supervisor_mode == Some(SupervisorMode::Off);
        let decompose = !single_agent
            && match &self.decomposer {
                Some(decomposer) => decomposer.should_decompose(&task.prompt),
                None => false,
            };
        let shared_planning = task.goal_tree.is_some()
            || (!single_agent && (task.force_shared_planning == Some(true) || decompose));
        if task.workspace_policy.is_none()
            && shared_planning
            && let Some(leases) = self.workspace_lease_manager.clone()
        {
            let request = WorkspaceLeaseRequest {
                label: Some(format!("task-{}", task.id)),
                worker_id: Some(task.id.clone()),
                force_temp_copy: false,
                source_root: None,
            };
            let lease = start(leases.acquire_lease(request)).await?;
            self.inflight_workspace_paths
                .borrow_mut()
                .insert(task.id.clone(), lease.path());
            state.lease = Some(lease);
        }
        // Before any agent runs: what exists now is not this run's to merge.
        if !single_agent {
            let me = self.clone();
            state.baseline = start(async move { me.snapshot_integration_baseline().await }).await;
        }
        let admission = start(self.clone().resolve_top_level_admission(
            task.clone(),
            orchestrator.clone(),
            abort.clone(),
            entry.on_progress.clone(),
            state.lease.clone(),
        ))
        .await?;

        match admission.decision {
            SupervisorAdmissionDecision::Supervisor(result) => self.settle_supervisor(
                entry,
                state,
                result,
                admission.goal_tree,
                admission.goal_started_at,
            ),
            SupervisorAdmissionDecision::DirectWorker(_) => {
                self.run_direct_worker(entry, orchestrator, state).await
            }
        }
    }

    fn settle_supervisor(
        &self,
        entry: &QueueEntry,
        state: &mut RunState,
        result: SupervisorResult,
        goal_tree: Option<GoalTree>,
        goal_started_at: f64,
    ) -> Result<(), AppError> {
        let task = &entry.task;
        state.active_goal_tree = goal_tree.clone();
        if let Some(tree) = &goal_tree {
            if result.success {
                // Not yet: the goal is announced complete with the task, after publication.
                state.pending_goal_completion =
                    Some((tree.clone(), date_now() - goal_started_at, result.succeeded));
            } else {
                let error = if result.partial {
                    "Goal execution blocked"
                } else {
                    "Goal execution failed"
                };
                self.fail_goal_execution(
                    task,
                    tree,
                    &error.into(),
                    result.failed + result.skipped,
                )?;
            }
        }
        if entry.signal.aborted() {
            return self.settle_aborted(entry, state);
        }

        let outcomes = summarise_node_outcomes(&result.node_results);
        info(
            "Task settling",
            &[
                ("taskId", task.id.as_str().into()),
                ("route", "supervisor".into()),
                ("success", result.success.into()),
                ("partial", result.partial.into()),
                ("nodes", result.total_nodes.into()),
                ("succeeded", result.succeeded.into()),
                ("failed", result.failed.into()),
                ("blocked", result.blocked.into()),
                ("skipped", result.skipped.into()),
                (
                    "outcomes",
                    MetaValue::Data(
                        outcomes
                            .iter()
                            .map(|o| o.clone().into())
                            .collect::<Vec<Value>>()
                            .into(),
                    ),
                ),
            ],
        )?;

        let mut artifacts: LinkedHashSet<String> = LinkedHashSet::new();
        for file in result.node_results.iter().flat_map(|n| &n.artifacts) {
            if !artifacts.contains(&file.path) {
                artifacts.insert(file.path.clone());
            }
        }
        let artifacts: Vec<String> = artifacts.into_iter().collect();
        // The mechanical test verdict, from what the tools printed. Best-effort.
        let evidence: Vec<TestEvidence> = result
            .node_results
            .iter()
            .flat_map(|n| &n.tool_results)
            .map(|tool| TestEvidence {
                content: tool.content.clone(),
                is_error: tool.is_error,
                tool_name: tool
                    .metadata
                    .as_ref()
                    .and_then(|m| m.get("toolName"))
                    .and_then(|name| name.as_str())
                    .map(JsString::to_string_lossy),
            })
            .collect();
        if let Ok(verdict) = derive_test_verdict(&evidence) {
            let nodes: Vec<SettledNode> = result
                .node_results
                .iter()
                .map(|n| SettledNode {
                    status: match n.status {
                        NodeStatus::Ok => SettledNodeStatus::Ok,
                        NodeStatus::Failed => SettledNodeStatus::Failed,
                        NodeStatus::Skipped => SettledNodeStatus::Skipped,
                        NodeStatus::Cancelled => SettledNodeStatus::Cancelled,
                    },
                    model: n.model.clone(),
                    terminal_key: n.terminal_key,
                    infrastructure_fault: n.infrastructure_fault == Some(true),
                })
                .collect();
            let unverified = result.verification.map(|v| v.not_verified);
            let integrity = run_integrity_of_nodes(&nodes, unverified);
            self.record_test_verdict(&task.id, verdict, artifacts.len(), integrity);
        }
        self.note_dev_knowledge(DevKnowledgeNote {
            goal: task.prompt.clone(),
            success: result.success,
            reason: (!result.success).then(|| {
                JsString::from(
                    format!(
                        "nodes failed:{} blocked:{}",
                        sb_js::number::number_to_string(result.failed),
                        sb_js::number::number_to_string(result.blocked)
                    )
                    .as_str(),
                )
            }),
            task_run_id: task.id.clone(),
            touched_files: artifacts,
            iterations_used: result.total_nodes,
            error_count: result.failed + result.blocked,
        });

        if result.success {
            state.pending_completion = Some(result.output);
            // Delivery includes integration, after the lease write-back.
            state.integrate_after_write_back = true;
            return Ok(());
        }
        let Some(manager) = self.manager() else {
            return Ok(());
        };
        let root_id = goal_tree
            .as_ref()
            .map(|tree| tree.root_id.to_string())
            .filter(|root| !root.is_empty());
        if result.partial && root_id.is_none() {
            state.request_failed = true;
            manager.block(&task.id, &result.output)?;
            // No tree ever formed: a planning-stage outage is a mission-level retry.
            let reason = or_else(&result.output, "supervisor run failed before planning");
            self.schedule_mission_keep_alive(task, &reason, None)?;
            return Ok(());
        }
        // A full failure takes the partial branch's way too: retry, replan, escalate.
        if let Some(root_id) = root_id {
            state.request_failed = true;
            return self.auto_resume_blocked_goal(
                task,
                Some(&root_id),
                result.succeeded,
                &outcomes,
                &result.output,
            );
        }
        // Keep-alive before a terminal fail.
        let reason = or_else(&result.output, "supervisor run failed");
        if self.schedule_mission_keep_alive(task, &reason, None)? {
            return Ok(());
        }
        state.request_failed = true;
        manager.fail(&task.id, &result.output)
    }

    fn note_dev_knowledge(&self, note: DevKnowledgeNote) {
        let hook = self.dev_knowledge_hook.borrow().clone();
        if let Some(hook) = hook {
            // The note write is best-effort.
            let _ = hook(note);
        }
    }

    async fn run_direct_worker(
        &self,
        entry: &QueueEntry,
        orchestrator: &Rc<dyn IOrchestrator>,
        state: &mut RunState,
    ) -> Result<(), AppError> {
        let task = &entry.task;
        if entry.signal.aborted() {
            return self.settle_aborted(entry, state);
        }
        let on_usage = self.build_usage_recorder(task).map(|record| {
            Rc::new(move |usage: WorkerUsageEvent| record(task_usage(usage)))
                as Rc<dyn Fn(WorkerUsageEvent)>
        });
        let params = WorkerRunParams {
            mode: WorkerRunMode::Background,
            prompt: task.prompt.clone(),
            signal: entry.signal.clone(),
            on_progress: entry.on_progress.clone(),
            chat_id: task.chat_id.clone(),
            task_run_id: task.id.clone(),
            channel_type: task.channel_type.clone(),
            conversation_id: task.conversation_id.clone(),
            user_id: task.user_id.clone(),
            assigned_provider: None,
            assigned_model: None,
            attachments: task.attachments.clone(),
            user_content: task.user_content.clone().map(Some),
            on_usage,
            workspace_lease: state.lease.clone(),
            workspace_source_root: None,
            workspace_policy: task.workspace_policy,
            supervisor_mode: Some(SupervisorMode::Off),
            goal_context: None,
            monitor_scope: None,
            child_budget: None,
        };
        let result = start(
            self.clone()
                .run_worker_envelope(orchestrator.clone(), params),
        )
        .await?;

        if entry.signal.aborted() {
            // Don't overwrite a cancel; the watchdog still emits its terminal.
            return self.settle_aborted(entry, state);
        }

        let worker = result.worker_result.as_ref();
        info(
            "Task settling",
            &[
                ("taskId", task.id.as_str().into()),
                (
                    "workerStatus",
                    worker
                        .map_or("(no worker result)", |w| w.status.as_str())
                        .into(),
                ),
                (
                    "reason",
                    worker
                        .and_then(|w| w.reason.as_ref())
                        .cloned()
                        .unwrap_or_else(|| "(none)".into())
                        .into(),
                ),
                ("outputLength", (result.output.len() as f64).into()),
            ],
        )?;

        let evidence: Vec<TestEvidence> = worker
            .map(|w| w.tool_trace.as_slice())
            .unwrap_or_default()
            .iter()
            .map(|trace| TestEvidence {
                content: trace.summary.clone(),
                is_error: Some(!trace.success),
                tool_name: Some(trace.tool_name.clone()),
            })
            .collect();
        if let Ok(verdict) = derive_test_verdict(&evidence) {
            let files: LinkedHashSet<&String> =
                worker.into_iter().flat_map(|w| &w.touched_files).collect();
            // No worker result means the run reported nothing to read.
            let integrity = worker.map(|w| {
                let status = match w.status {
                    WorkerRunStatus::Completed => RunStatus::Completed,
                    WorkerRunStatus::Failed => RunStatus::Failed,
                    WorkerRunStatus::Blocked => RunStatus::Blocked,
                };
                run_integrity_of_run(
                    status,
                    w.reason.as_ref().map(JsString::to_string_lossy).as_deref(),
                    w.model.as_deref(),
                )
            });
            self.record_test_verdict(&task.id, verdict, files.len(), integrity);
        }
        self.note_dev_knowledge(DevKnowledgeNote {
            goal: task.prompt.clone(),
            success: worker.is_none_or(|w| w.status == WorkerRunStatus::Completed),
            reason: worker.and_then(|w| w.reason.clone()),
            task_run_id: task.id.clone(),
            touched_files: worker.map(|w| w.touched_files.clone()).unwrap_or_default(),
            iterations_used: worker.map_or(0.0, |w| w.tool_trace.len() as f64),
            error_count: if worker.is_some_and(|w| w.status == WorkerRunStatus::Completed) {
                0.0
            } else {
                1.0
            },
        });

        let Some(manager) = self.manager() else {
            return Ok(());
        };
        match worker {
            Some(w) if w.status == WorkerRunStatus::Failed => {
                // Keep-alive before a terminal fail, as the supervisor branch does.
                let said = w.reason.clone().unwrap_or_else(|| result.output.clone());
                if self.schedule_mission_keep_alive(task, &said, None)? {
                    return Ok(());
                }
                state.request_failed = true;
                let message = terminal_message(
                    w.reason.as_ref(),
                    Some(&result.output),
                    &"Task failed".into(),
                );
                manager.fail(&task.id, &message)
            }
            Some(w) if w.status == WorkerRunStatus::Blocked => {
                let message = terminal_message(
                    w.reason.as_ref(),
                    Some(&result.output),
                    &"Task blocked".into(),
                );
                // A block is not always a question: a transient stop gets a continuation.
                let asked =
                    awaits_answer(w.reason.as_ref().map(JsString::to_string_lossy).as_deref());
                if !asked && !awaits_a_person(&message) {
                    if self.schedule_mission_keep_alive(task, &message, None)? {
                        return Ok(());
                    }
                    if self.mission.keep_alive_escalated.get() {
                        // The keep-alive already wrote what happened.
                        state.request_failed = true;
                        return Ok(());
                    }
                }
                state.request_failed = true;
                manager.announce_blocked_once(&task.id, &mut || {
                    manager.block(&task.id, &message)?;
                    if asked && task.origin != Some(TaskOrigin::Daemon) {
                        // Visibility is best-effort.
                        let notice = question_notice_for(task.campaign_id.as_deref(), false);
                        let _ = manager.append_task_notice(&task.id, &notice.into());
                    }
                    Ok(())
                })
            }
            _ => {
                state.pending_completion = Some(result.output);
                Ok(())
            }
        }
    }

    fn caught_run_error(
        &self,
        entry: &QueueEntry,
        state: &mut RunState,
        error: &AppError,
    ) -> Result<(), AppError> {
        let task = &entry.task;
        if entry.signal.aborted() {
            // A cancel stays silent; the watchdog emits its "no progress" terminal. The raw
            // abort error is not surfaced.
            return self.settle_aborted(entry, state);
        }
        let message = sb_log::sanitize_secrets(error.message.as_str())
            .map_err(|e| AppError::new(e.to_string()))?;
        log::strict(
            Level::Error,
            "Background task execution error",
            &[
                ("taskId", task.id.as_str().into()),
                ("error", message.to_string_lossy().into()),
            ],
        )
        .map_err(not_initialized)?;
        // The goal tree of the run that threw is failed first.
        let thrown = JsString::from(error.message.as_str());
        if let Some(tree) = state.active_goal_tree.as_ref().or(task.goal_tree.as_ref()) {
            self.fail_goal_execution(task, tree, &thrown, 0.0)?;
        }
        if self.schedule_mission_keep_alive(task, &message, None)? {
            return Ok(());
        }
        state.request_failed = true;
        match self.manager() {
            Some(manager) => manager.fail(&task.id, &message),
            None => Ok(()),
        }
    }

    /// Publication, integration and the one terminal, on every path out of the run.
    async fn finish_run(&self, entry: &QueueEntry, state: &mut RunState) -> Result<(), AppError> {
        let task = &entry.task;
        // Only a person's stop, or a reaper that already wrote the terminal, withholds the
        // run's own terminal.
        let stopped: Rc<dyn Fn() -> bool> = {
            let signal = entry
                .external_signal
                .clone()
                .unwrap_or_else(|| entry.signal.clone());
            let (me, id) = (self.clone(), task.id.clone());
            Rc::new(move || signal.aborted() || me.mission.reaped_inflight.borrow().contains(&id))
        };
        // Commit before release, also on abort and failure: publishing unwanted work is
        // recoverable, withholding wanted work is not.
        let mut verdict = PublicationVerdict::default();
        if let Some(lease) = &state.lease {
            verdict = self.publish(&task.id, lease, &TASK_WORDS).await;
        }
        if let Some(loss) = verdict.loss.clone() {
            // Not released, and not a completed task.
            if let Some(lease) = &state.lease {
                keep(
                    lease.as_ref(),
                    "Task workspace lease NOT released — its work has not been published",
                    &[("taskId", &task.id), ("reason", &loss)],
                );
            }
            state.request_failed = true;
            if let Some(tree) = &state.active_goal_tree
                && state.pending_goal_completion.take().is_some()
            {
                let error = format!("publication failed: {loss}");
                self.fail_goal_execution(task, tree, &error.as_str().into(), 0.0)?;
            }
            // A task that already reported a terminal outcome gets no second one.
            if state.pending_completion.is_some()
                && !stopped()
                && let Some(manager) = self.manager()
            {
                let failure =
                    format!("PUBLICATION FAILED: {loss}. The workspace is kept for salvage.");
                let _ = manager.fail(&task.id, &failure.as_str().into());
            }
        } else if let Some(lease) = &state.lease {
            self.release_lease(lease, "Task workspace lease release failed")
                .await;
        } else {
            yield_now().await;
        }
        // Merging on top of work that never landed would publish a half-finished tree.
        if state.integrate_after_write_back && verdict.loss.is_none() {
            let (me, task, baseline) = (self.clone(), task.clone(), state.baseline.take());
            start(async move {
                me.integrate_milestone_branches(&task, baseline.as_ref())
                    .await
            })
            .await
            .map_err(|e| AppError::new(e.to_string()))?;
        }
        // The one terminal, after publication and integration.
        if verdict.loss.is_none()
            && let Some(completion) = state.pending_completion.take()
        {
            if stopped() {
                info(
                    "Task was cancelled while its workspace was publishing — no completion recorded",
                    &[("taskId", task.id.as_str().into())],
                )?;
                state.request_failed = true;
            } else {
                let output = match &verdict.note {
                    Some(note) => with_tail(&completion, &format!("\n\nPUBLICATION NOTE: {note}")),
                    None => completion,
                };
                self.record_completion(
                    Rc::new(Completion {
                        task: task.clone(),
                        output,
                        goal: state.pending_goal_completion.take(),
                        stopped,
                    }),
                    0.0,
                )?;
            }
        }
        Ok(())
    }

    /// A completion that could not be written is retried: the run is not settled until it is.
    fn record_completion(&self, completion: Rc<Completion>, attempt: f64) -> Result<(), AppError> {
        let id = ("taskId", MetaValue::from(completion.task.id.as_str()));
        // Every attempt re-reads the abort: a cancel between two retries is the last word.
        if (completion.stopped)() {
            return info(
                "Task was cancelled before its completion could be recorded",
                &[id],
            );
        }
        let written = (|| {
            if let Some(manager) = self.manager() {
                manager.complete(&completion.task.id, &completion.output)?;
            }
            if let Some((tree, duration_ms, succeeded)) = &completion.goal {
                self.complete_goal_execution(&completion.task, tree, *duration_ms, *succeeded)?;
            }
            Ok::<(), AppError>(())
        })();
        if let Err(error) = written {
            warn(
                "Task completion could not be recorded after publication",
                &[
                    id,
                    ("attempt", attempt.into()),
                    ("error", error.message.into()),
                ],
            )?;
            if attempt >= 5.0 {
                return Ok(());
            }
            self.schedule(
                5_000.0 * (attempt + 1.0),
                None,
                Box::new(move |me| {
                    if let Err(error) = me.record_completion(completion, attempt + 1.0) {
                        sb_rt::uncaught(Thrown(error.message));
                    }
                }),
            );
        }
        Ok(())
    }
}

struct Completion {
    task: Task,
    output: JsString,
    goal: Option<(GoalTree, f64, f64)>,
    stopped: Rc<dyn Fn() -> bool>,
}

/// The worker's usage event as the task layer's.
fn task_usage(usage: WorkerUsageEvent) -> TaskUsageEvent {
    TaskUsageEvent {
        provider: usage.provider,
        model: usage.model,
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
        cache_creation_input_tokens: usage.cache_creation_input_tokens,
        cache_read_input_tokens: usage.cache_read_input_tokens,
    }
}
