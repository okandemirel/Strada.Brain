//! `SupervisorBrain` and its `execute`.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use sb_agent::agents::liveness_hub::{
    LIVENESS_HEARTBEAT_MS, LivenessListener, with_liveness_heartbeat,
};
use sb_contracts::AppError;
use sb_contracts::config::subsystem_config_types::{
    SupervisorConfig, VerificationConfig, VerificationMode,
};
use sb_contracts::dashboard::workspace_events::{
    MonitorDag, MonitorTaskUpdate, SupervisorAborted, SupervisorActivated, SupervisorAssignment,
    SupervisorComplete, SupervisorPlanDag, SupervisorPlanReady, SupervisorVerifyDone,
    SupervisorVerifyStart, WorkspaceEvent, WorkspaceModeSuggest, goal_tree_to_dag_payload,
};
use sb_contracts::goals::types::{GoalNodes, GoalStatus, GoalTree};
use sb_contracts::supervisor::supervisor_types::{
    NodeResult, NodeStatus, SupervisorContext, SupervisorResult,
};
use sb_contracts::traits::NodeSupervisor;
use sb_goals::goals::decompose::decomposer::DecomposeOptions;
use sb_goals::goals::goal_storage::NodeUpdate;
use sb_goals::supervisor::supervisor_feedback::{
    PlanParams, SummaryTone, Verification, build_supervisor_abort_narrative,
    build_supervisor_activation_narrative, build_supervisor_canvas_plan,
    build_supervisor_canvas_summary_update, build_supervisor_completion_narrative,
    build_supervisor_plan_narrative, build_supervisor_verification_narrative,
};
use sb_goals::supervisor::supervisor_types::{TaggedGoalNode, Verdict, VerificationVerdict};
use sb_js::JsString;
use sb_js::number::js_max;
use sb_kernel::agent_core::control::create_child_budget_pool;
use sb_log::logger::{Meta, get_logger};
use sb_prompt::agents::orchestrator_text_utils::identity::resolve_conversation_scope;
use sb_providers::agents::providers::provider_identity::canonicalize_provider_name;
use sb_rt::{AbortSignal, Emit, Task, date_now, start};

use crate::supervisor::capability_matcher::CapabilityMatcher;
use crate::supervisor::node_model_choice::{NodeRun, is_critical_node};
use crate::supervisor::provider_assigner::ProviderAssigner;
use crate::supervisor::result_aggregator::{InScope, ResultAggregator, VerifyFn};
use crate::supervisor::stopped_plan_summary::StoppedPlan;
use crate::supervisor::supervisor_brain::dag::{
    OrderedIds, build_aligned_dag_tree, build_display_task_labels, build_visible_goal_tree,
    extract_leaf_nodes, invalidation_targets,
};
use crate::supervisor::supervisor_brain::policy::{calculate_adaptive_timeout, node_parallelism};
use crate::supervisor::supervisor_brain::resume::completed_plan_on_resume;
use crate::supervisor::supervisor_brain::telemetry::{record_provider_outcomes, report_update};
use crate::supervisor::supervisor_brain::verification::{VERIFY_TIMEOUT_MS, with_verify_deadline};
use crate::supervisor::supervisor_brain::{NodeStatusStore, SupervisorDecomposer};
use crate::supervisor::supervisor_dispatcher::{
    DispatcherConfig, DispatcherOptions, ExecuteNode, SupervisorDispatcher,
};
use crate::supervisor::supervisor_verification::{NodeVerifier, usage_sink};
use crate::supervisor::text::{head, js, trimmed};

const MAX_SUPERVISOR_NODES: usize = 50;

/// Runs one node; `signal` is the node's own.
pub type ExecuteNodeFn = Rc<
    dyn Fn(TaggedGoalNode, SupervisorContext, AbortSignal) -> Task<Result<NodeResult, AppError>>,
>;

pub struct SupervisorBrainOptions {
    pub config: SupervisorConfig,
    pub decomposer: Rc<dyn SupervisorDecomposer>,
    pub capability_matcher: Rc<CapabilityMatcher>,
    pub provider_assigner: Rc<ProviderAssigner>,
    pub event_emitter: Option<Rc<dyn Emit<WorkspaceEvent>>>,
    pub verify_node: Option<NodeVerifier>,
    pub goal_storage: Option<Rc<dyn NodeStatusStore>>,
}

pub struct SupervisorBrain {
    pub(crate) config: SupervisorConfig,
    decomposer: Rc<dyn SupervisorDecomposer>,
    capability_matcher: Rc<CapabilityMatcher>,
    provider_assigner: Rc<ProviderAssigner>,
    emitter: RefCell<Option<Rc<dyn Emit<WorkspaceEvent>>>>,
    pub(crate) verify_node: Option<NodeVerifier>,
    pub(crate) goal_storage: Option<Rc<dyn NodeStatusStore>>,
    execute_node: RefCell<Option<ExecuteNodeFn>>,
}

pub(crate) fn listener_of(context: &SupervisorContext) -> Option<LivenessListener> {
    let on_liveness = context.on_liveness.clone()?;
    Some(Rc::new(move || {
        on_liveness();
        Ok(())
    }))
}

pub(crate) fn stopped_plan(task: &JsString, tree: &GoalTree) -> StoppedPlan {
    StoppedPlan {
        request: task.clone(),
        nodes: tree
            .nodes
            .iter()
            .map(|(_, node)| (node.id.clone(), node.task.clone()))
            .collect(),
    }
}

/// A partial result from whatever results are there.
pub(crate) fn make_partial_result(
    node_results: Vec<NodeResult>,
    reason: JsString,
) -> SupervisorResult {
    let count =
        |wanted: NodeStatus| node_results.iter().filter(|r| r.status == wanted).count() as f64;
    // A node carrying a blockedReason stopped on a question, not an error.
    let blocked = node_results
        .iter()
        .filter(|r| {
            r.blocked_reason
                .as_ref()
                .is_some_and(|b| !trimmed(b).is_empty())
        })
        .count() as f64;
    SupervisorResult {
        success: false,
        partial: true,
        output: reason,
        total_nodes: node_results.len() as f64,
        succeeded: count(NodeStatus::Ok),
        failed: count(NodeStatus::Failed),
        blocked,
        skipped: count(NodeStatus::Skipped),
        total_cost: node_results.iter().fold(0.0, |sum, r| sum + r.cost),
        total_duration: node_results
            .iter()
            .fold(0.0, |max, r| js_max(max, r.duration)),
        node_results,
        verification: None,
    }
}

/// The index of an object key that JavaScript enumerates before the others.
fn array_index(key: &str) -> Option<u32> {
    let index: u32 = key.parse().ok()?;
    (index != u32::MAX && index.to_string() == key).then_some(index)
}

/// `assignments[node.id] = …` of an object, in the order its keys are read back.
fn assignments_of(nodes: &[TaggedGoalNode]) -> Vec<(String, SupervisorAssignment)> {
    let mut out: Vec<(String, SupervisorAssignment)> = Vec::new();
    for node in nodes {
        let assignment = SupervisorAssignment {
            provider: node
                .assigned_provider
                .clone()
                .unwrap_or_else(|| "unassigned".to_string()),
            model: node
                .assigned_model
                .clone()
                .unwrap_or_else(|| "unknown".to_string()),
        };
        match out.iter_mut().find(|(id, _)| *id == node.id) {
            Some(entry) => entry.1 = assignment,
            None => out.push((node.id.clone(), assignment)),
        }
    }
    out.sort_by_key(|(id, _)| match array_index(id) {
        Some(index) => (0, index),
        None => (1, 0),
    });
    out
}

impl SupervisorBrain {
    pub fn new(options: SupervisorBrainOptions) -> Self {
        Self {
            config: options.config,
            decomposer: options.decomposer,
            capability_matcher: options.capability_matcher,
            provider_assigner: options.provider_assigner,
            emitter: RefCell::new(options.event_emitter),
            verify_node: options.verify_node,
            goal_storage: options.goal_storage,
            execute_node: RefCell::default(),
        }
    }

    /// Set after bootstrap, when the workspace bus is there.
    pub fn set_event_emitter(&self, emitter: Rc<dyn Emit<WorkspaceEvent>>) {
        *self.emitter.borrow_mut() = Some(emitter);
    }

    /// Must be set before `execute`.
    pub fn set_execute_node(&self, execute_node: ExecuteNodeFn) {
        *self.execute_node.borrow_mut() = Some(execute_node);
    }

    pub(crate) fn emitter(&self) -> Option<Rc<dyn Emit<WorkspaceEvent>>> {
        self.emitter.borrow().clone()
    }

    fn wants(&self, task: &JsString, goal_tree: Option<&GoalTree>) -> bool {
        goal_tree.is_some() || self.decomposer.should_decompose(task)
    }

    /// The canvas summary of the run, under the run's scope.
    fn emit_summary(&self, root_id: &str, scope: &str, summary: &JsString, tone: SummaryTone) {
        self.emit(|| {
            let mut draw = build_supervisor_canvas_summary_update(root_id, summary, tone);
            draw.conversation_id = Some(scope.to_string());
            WorkspaceEvent::CanvasAgentDraw(draw)
        });
    }

    /// `None` when the task does not warrant decomposition; else a result, possibly partial.
    async fn run(
        &self,
        task: JsString,
        context: SupervisorContext,
    ) -> Result<Option<SupervisorResult>, AppError> {
        let planning_task = context
            .planning_prompt
            .as_ref()
            .map(trimmed)
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| task.clone());
        if !self.wants(&planning_task, context.goal_tree.as_ref()) {
            return Ok(None);
        }
        let Some(execute_node) = self.execute_node.borrow().clone() else {
            return Err(AppError::new(
                "SupervisorBrain: executeNode callback not set. Call setExecuteNode() before execute().",
            ));
        };
        let scope = resolve_conversation_scope(
            &context.envelope.chat_id,
            context.envelope.conversation_id.as_deref(),
        );
        let mut goal_root_id: Option<String> = None;
        let outcome = self
            .pipeline(
                &task,
                planning_task,
                &context,
                &scope,
                &mut goal_root_id,
                execute_node,
            )
            .await;
        match outcome {
            Ok(result) => Ok(Some(result)),
            Err(error) => self
                .abandon(&task, &context, &scope, goal_root_id, error)
                .await
                .map(Some),
        }
    }

    /// The `catch` of `execute`.
    async fn abandon(
        &self,
        task: &JsString,
        context: &SupervisorContext,
        scope: &str,
        goal_root_id: Option<String>,
        error: AppError,
    ) -> Result<SupervisorResult, AppError> {
        // `await import("../utils/logger.js")`
        start(async {}).await;
        let logger = get_logger()
            .map_err(|_| AppError::new("Logger not initialized. Call createLogger() first."))?;
        let cause = JsString::from(error.message.as_str());
        let mut meta = Meta::new();
        meta.insert("error", error.message.as_str());
        let _ = logger.warn("Supervisor pipeline error", Some(meta));
        let abort = build_supervisor_abort_narrative(task, &cause);
        let chat_id = &context.envelope.chat_id;
        self.emit_narrative(scope, &abort.narrative, abort.language.as_str(), None);
        self.emit_activity(scope, &abort.narrative, chat_id, "supervisor_aborted");
        self.emit(|| {
            WorkspaceEvent::SupervisorAborted(SupervisorAborted {
                reason: cause.clone(),
                completed_nodes: 0.0,
                partial_result: false,
                conversation_id: Some(scope.to_string()),
            })
        });
        self.emit_summary(
            goal_root_id.as_deref().unwrap_or(chat_id),
            scope,
            &abort.canvas_summary,
            SummaryTone::Error,
        );
        // Name the actual cause: callers classify a provider outage by its wording.
        Ok(make_partial_result(
            Vec::new(),
            js!("Task execution failed: ", &head(&cause, 300)),
        ))
    }

    async fn pipeline(
        &self,
        task: &JsString,
        planning_task: JsString,
        context: &SupervisorContext,
        scope: &str,
        goal_root_id: &mut Option<String>,
        execute_node: ExecuteNodeFn,
    ) -> Result<SupervisorResult, AppError> {
        let aborted = || context.signal.as_ref().is_some_and(AbortSignal::aborted);
        let chat_id = context.envelope.chat_id.clone();

        // No blanket "monitor:clear": it wiped the cards of a prior task of the conversation.
        self.emit(|| {
            WorkspaceEvent::SupervisorActivated(SupervisorActivated {
                task_id: chat_id.clone(),
                complexity: self.config.complexity_threshold.as_str().to_string(),
                node_count: 0.0,
            })
        });
        let activation = build_supervisor_activation_narrative(task);
        self.emit_narrative(
            scope,
            &activation.narrative,
            activation.language.as_str(),
            None,
        );
        self.emit_activity(
            scope,
            &activation.narrative,
            &chat_id,
            "supervisor_activated",
        );
        self.emit(|| {
            WorkspaceEvent::WorkspaceModeSuggest(WorkspaceModeSuggest {
                mode: "monitor".to_string(),
                reason: activation.narrative.clone(),
                conversation_id: Some(scope.to_string()),
            })
        });
        start(report_update(context.clone(), activation.markdown)).await;

        // Planning takes minutes: the task's watchdog keeps hearing from it, and it gets the
        // run's own signal.
        let decomposed = match &context.goal_tree {
            Some(tree) => tree.clone(),
            None => {
                let decomposer = self.decomposer.clone();
                let options = DecomposeOptions {
                    signal: context.signal.clone(),
                    on_usage: context.on_planning_usage.clone(),
                };
                let session = chat_id.clone();
                let planned_for = planning_task.clone();
                start(with_liveness_heartbeat(
                    chat_id.clone(),
                    move || {
                        let planned = decomposer.decompose_proactive(session, planned_for, options);
                        async move { planned.await }
                    },
                    listener_of(context),
                    LIVENESS_HEARTBEAT_MS,
                ))
                .await?
            }
        };
        let visible = build_visible_goal_tree(&decomposed, task);
        let root_id = decomposed.root_id.clone();
        *goal_root_id = Some(root_id.clone());
        // The DAG shares its ids with the per-node task updates.
        let dag_tree = build_aligned_dag_tree(&decomposed, visible.clone());

        // A cancelled decomposition still returns a tree: it must not be published.
        if aborted() {
            return Ok(make_partial_result(
                Vec::new(),
                "Aborted after decomposition".into(),
            ));
        }
        match &context.on_goal_decomposed {
            Some(publish) => publish(dag_tree)?,
            None => self.emit(|| {
                let dag = goal_tree_to_dag_payload(&dag_tree, Some(scope));
                WorkspaceEvent::MonitorDagInit(MonitorDag {
                    root_id: dag.root_id,
                    nodes: dag.nodes,
                    edges: dag.edges,
                    conversation_id: dag.conversation_id,
                })
            }),
        }

        let leaf_nodes = extract_leaf_nodes(&decomposed);
        if leaf_nodes.len() > MAX_SUPERVISOR_NODES {
            return Ok(make_partial_result(
                Vec::new(),
                js!(
                    "Task decomposed into ",
                    leaf_nodes.len(),
                    " sub-tasks, exceeding the limit of ",
                    MAX_SUPERVISOR_NODES,
                    ". Please break your request into smaller tasks."
                ),
            ));
        }
        if leaf_nodes.is_empty() {
            if let Some(done) = completed_plan_on_resume(context.goal_tree.as_ref()) {
                return self
                    .resume_completed(done, task, context, &decomposed, &root_id)
                    .await;
            }
            return Ok(make_partial_result(
                Vec::new(),
                "No sub-tasks after decomposition".into(),
            ));
        }

        let tagged = start(
            self.capability_matcher
                .clone()
                .match_nodes(leaf_nodes, usage_sink(context)),
        )
        .await;
        if aborted() {
            return Ok(make_partial_result(
                Vec::new(),
                "Aborted after capability matching".into(),
            ));
        }

        let node_run = NodeRun {
            task_run_id: context.envelope.task_run_id.clone(),
            chat_id: chat_id.clone(),
        };
        let assigned = self.provider_assigner.assign_nodes(
            &tagged,
            self.config.diversity_cap,
            Some(&node_run),
        )?;
        let labels = Rc::new(build_display_task_labels(&assigned, &visible));
        let visible_assigned: Vec<TaggedGoalNode> = assigned
            .iter()
            .map(|node| {
                let mut shown = node.clone();
                if let Some(label) = labels.get(&node.id) {
                    shown.node.task = label.clone();
                }
                shown
            })
            .collect();

        // The bridge reads a node's completed dependencies from the context's tree: each node
        // gets the tree as it is when it starts, and an ok node is recorded in it.
        let live_nodes: Rc<RefCell<GoalNodes>> = Rc::new(RefCell::new(decomposed.nodes.clone()));
        let width = node_parallelism(context, self.config.max_parallel_nodes);
        // Each node gets a slice of the run's budget, not the whole headroom.
        let budgets = context
            .run_budget
            .clone()
            .map(|budget| Rc::new(create_child_budget_pool(budget, width)));
        let dispatcher = Rc::new(SupervisorDispatcher::new(DispatcherOptions {
            on_liveness: context.on_liveness.clone(),
            execute_node: node_runner(
                execute_node,
                context.clone(),
                decomposed.clone(),
                live_nodes.clone(),
                budgets,
            ),
            config: DispatcherConfig {
                max_parallel_nodes: width,
                node_timeout_ms: calculate_adaptive_timeout(
                    self.config.node_timeout_ms,
                    assigned.len() as f64,
                    planning_task.len() as f64,
                    decomposed.plan_summary.as_ref(),
                ),
                max_failure_budget: self.config.max_failure_budget,
                turn_pace_ms: None,
                abandon_grace_ms: None,
            },
            event_emitter: self.emitter(),
            root_id: Some(root_id.clone()),
            conversation_id: Some(scope.to_string()),
            task_description: Some(task.clone()),
            display_task_labels: Some(labels),
        }));
        let waves = dispatcher.compute_waves(&assigned);

        self.emit(|| {
            WorkspaceEvent::SupervisorPlanReady(SupervisorPlanReady {
                dag: SupervisorPlanDag {
                    root_id: root_id.clone(),
                    node_count: assigned.len() as f64,
                },
                assignments: assignments_of(&assigned),
            })
        });
        let plan = build_supervisor_plan_narrative(PlanParams {
            task,
            node_count: assigned.len() as f64,
            nodes: &visible_assigned,
            total_waves: waves.len() as f64,
            fallback: decomposed
                .plan_summary
                .as_ref()
                .is_some_and(|s| *s == "Fallback single-step execution"),
        });
        self.emit_narrative(scope, &plan.narrative, plan.language.as_str(), None);
        self.emit_activity(scope, &plan.narrative, &chat_id, "supervisor_plan_ready");
        self.emit(|| {
            let mut draw =
                build_supervisor_canvas_plan(&root_id, &visible_assigned, &plan.canvas_summary);
            draw.conversation_id = Some(scope.to_string());
            WorkspaceEvent::CanvasAgentDraw(draw)
        });
        start(report_update(context.clone(), plan.markdown)).await;
        if aborted() {
            return Ok(make_partial_result(
                Vec::new(),
                "Aborted after provider assignment".into(),
            ));
        }

        let results = start(
            dispatcher
                .clone()
                .dispatch(assigned.clone(), context.signal.clone()),
        )
        .await;
        if aborted() {
            return Ok(make_partial_result(
                results,
                "Aborted during node execution".into(),
            ));
        }

        let verification_budget = results.iter().fold(0.0, |sum, r| sum + js_max(r.cost, 0.0));
        let critical: Rc<HashSet<String>> = Rc::new(
            assigned
                .iter()
                .filter(|node| is_critical_node(node))
                .map(|node| node.id.clone())
                .collect(),
        );
        let mode = self.config.verification_mode;
        let critical_only = mode == VerificationMode::CriticalOnly;
        let verify: Option<VerifyFn> = self
            .verify_node
            .clone()
            .map(|verify_node| verifier_of(verify_node, context.clone(), mode, critical.clone()));
        // The report's candidates are the ones the mode was going to look at.
        let in_scope: Option<InScope> = critical_only.then(|| {
            let critical = critical.clone();
            Rc::new(move |result: &NodeResult| critical.contains(&result.node_id)) as InScope
        });
        let aggregator = Rc::new(ResultAggregator::new(
            VerificationConfig {
                mode,
                sampling_rate: self.config.verification_budget_pct / 100.0,
                prefer_different_provider: true,
                max_verification_cost: if verification_budget > 0.0 {
                    verification_budget * (self.config.verification_budget_pct / 100.0)
                } else {
                    f64::INFINITY
                },
            },
            verify,
            in_scope,
        ));

        // Telemetry only when a verifier can look at something.
        let planned = mode != VerificationMode::Disabled
            && self.verify_node.is_some()
            && results.iter().any(|r| {
                r.status == NodeStatus::Ok && (!critical_only || critical.contains(&r.node_id))
            });
        if planned {
            self.emit(|| {
                WorkspaceEvent::SupervisorVerifyStart(SupervisorVerifyStart {
                    node_id: "aggregate".to_string(),
                    verifier_provider: "internal".to_string(),
                })
            });
            let verification = build_supervisor_verification_narrative(task);
            self.emit_narrative(
                scope,
                &verification.narrative,
                verification.language.as_str(),
                None,
            );
            self.emit_activity(
                scope,
                &verification.narrative,
                "aggregate",
                "supervisor_verify_start",
            );
            self.emit_summary(
                &root_id,
                scope,
                &verification.canvas_summary,
                SummaryTone::Active,
            );
            start(report_update(context.clone(), verification.markdown)).await;
        }
        let checked = aggregator.clone();
        let produced = results.clone();
        let (verified, report) =
            start(async move { checked.verify_with_report(produced).await }).await?;
        record_provider_outcomes(&self.provider_assigner, &assigned, &verified);
        let verdict = if report.verified == 0.0 {
            "not_verified"
        } else if report.rejected > 0.0 {
            "reject"
        } else if report.flagged > 0.0 {
            "flag_issues"
        } else {
            "approve"
        };

        let downgraded = |i: usize, r: &NodeResult| {
            results.get(i).is_some_and(|o| o.status == NodeStatus::Ok) && r.status != NodeStatus::Ok
        };
        for (i, node) in verified.iter().enumerate() {
            if !downgraded(i, node) {
                continue;
            }
            let status = if node.status == NodeStatus::Failed {
                "failed"
            } else {
                "skipped"
            };
            self.emit(|| {
                WorkspaceEvent::MonitorTaskUpdate(MonitorTaskUpdate {
                    root_id: root_id.clone(),
                    node_id: node.node_id.clone(),
                    status: status.to_string(),
                    completed_at: Some(date_now()),
                    conversation_id: Some(scope.to_string()),
                    error: None,
                    review_status: None,
                    agent_id: None,
                    phase: None,
                    progress: None,
                    elapsed: None,
                    started_at: None,
                    output: None,
                })
            });
            let said = head(&node.output, 200);
            let said = if said.is_empty() {
                "quality check failed".into()
            } else {
                said
            };
            self.emit_narrative(
                scope,
                &js!("Node rejected by verification: ", &said),
                "en",
                Some(&node.node_id),
            );
        }

        // A rejected node takes its completed dependents with it.
        let rejected: OrderedIds = verified
            .iter()
            .enumerate()
            .filter(|(i, r)| downgraded(*i, r))
            .map(|(_, r)| r.node_id.as_str())
            .collect();
        if !rejected.is_empty()
            && let Some(storage) = &self.goal_storage
        {
            // The live tree: the statuses as they are now, not as dispatched.
            let live = GoalTree {
                nodes: live_nodes.borrow().clone(),
                ..decomposed.clone()
            };
            for id in invalidation_targets(Some(&live), &rejected) {
                let Some(node) = live.nodes.get(&id) else {
                    continue;
                };
                let why = if rejected.has(&id) {
                    "rejected by verification"
                } else {
                    "a step this one depends on was rejected by verification; its input changed"
                };
                // The tree may have moved on; the rejection itself still stands.
                let _ = storage.update_node_status(
                    &id,
                    "failed",
                    NodeUpdate {
                        result: node.result.clone(),
                        error: Some(why.into()),
                        retry_count: node.retry_count,
                        redecomposition_count: node.redecomposition_count,
                        review_status: node.review_status.as_ref().map(|s| s.as_str().into()),
                        review_iterations: node.review_iterations,
                    },
                );
            }
        }

        let scope_of_report = if critical_only {
            "critical nodes"
        } else {
            "ok nodes"
        };
        if planned {
            self.emit(|| {
                WorkspaceEvent::SupervisorVerifyDone(SupervisorVerifyDone {
                    node_id: "aggregate".to_string(),
                    verdict: verdict.to_string(),
                    issues: Some(vec![js!(
                        report.verified,
                        " of ",
                        report.candidates,
                        " ",
                        scope_of_report,
                        " independently verified (approved ",
                        report.approved,
                        ", flagged ",
                        report.flagged,
                        ", rejected ",
                        report.rejected,
                        ")"
                    )]),
                })
            });
        }
        // The report travels with the result.
        let mut result = aggregator.synthesize(verified, Some(&stopped_plan(task, &decomposed)));
        result.verification = Some(report);

        self.emit(|| {
            WorkspaceEvent::SupervisorComplete(SupervisorComplete {
                total_nodes: result.total_nodes,
                succeeded: result.succeeded,
                failed: result.failed,
                blocked: Some(0.0),
                skipped: result.skipped,
                cost: result.total_cost,
                duration: result.total_duration,
            })
        });
        let completion = build_supervisor_completion_narrative(
            task,
            &result,
            Some(&Verification {
                verified: report.verified,
                candidates: report.candidates,
                scope_label: Some(
                    if critical_only {
                        "critical nodes"
                    } else {
                        "nodes"
                    }
                    .into(),
                ),
            }),
        );
        self.emit_narrative(
            scope,
            &completion.narrative,
            completion.language.as_str(),
            None,
        );
        self.emit_activity(
            scope,
            &completion.narrative,
            &chat_id,
            "supervisor_complete",
        );
        let tone = if result.failed > 0.0 {
            SummaryTone::Error
        } else {
            SummaryTone::Success
        };
        self.emit_summary(&root_id, scope, &completion.canvas_summary, tone);
        Ok(result)
    }
}

/// The dispatcher's `executeNode`: a budget slice for the node, and an ok node's output recorded.
fn node_runner(
    execute_node: ExecuteNodeFn,
    context: SupervisorContext,
    tree: GoalTree,
    live_nodes: Rc<RefCell<GoalNodes>>,
    budgets: Option<Rc<sb_kernel::agent_core::control::ChildBudgetPool>>,
) -> ExecuteNode {
    Rc::new(move |node, signal| {
        let execute_node = execute_node.clone();
        let (mut dispatched, tree) = (context.clone(), tree.clone());
        let (live_nodes, budgets) = (live_nodes.clone(), budgets.clone());
        start(async move {
            let budget = budgets.as_ref().map(|pool| pool.open());
            dispatched.goal_tree = Some(GoalTree {
                nodes: live_nodes.borrow().clone(),
                ..tree
            });
            if let Some(budget) = &budget {
                dispatched.node_budget = Some(budget.child_budget.clone());
            }
            let id = node.id.clone();
            let outcome = execute_node(node, dispatched, signal).await;
            // Closed when the node's run ends, also for one the dispatcher abandoned.
            if let Some(budget) = &budget {
                budget.close();
            }
            let result = outcome?;
            let previous = live_nodes.borrow().get(&id).cloned();
            if let Some(mut previous) = previous
                && result.status == NodeStatus::Ok
            {
                previous.status = GoalStatus::Completed;
                previous.result = Some(result.output.clone());
                previous.updated_at = date_now();
                live_nodes.borrow_mut().set(id, previous);
            }
            Ok(result)
        })
    })
}

/// What the aggregator calls for one node.
fn verifier_of(
    verify_node: NodeVerifier,
    context: SupervisorContext,
    mode: VerificationMode,
    critical: Rc<HashSet<String>>,
) -> VerifyFn {
    Rc::new(move |node: NodeResult| {
        if mode == VerificationMode::CriticalOnly && !critical.contains(&node.node_id) {
            // Not a verdict: nobody looked.
            let skipped = Task::pending();
            skipped.settle(Ok(VerificationVerdict {
                verdict: Verdict::Skipped,
                issues: Some(vec![
                    "not a critical node under critical-only verification".into(),
                ]),
                verifier_provider: canonicalize_provider_name(Some(&node.provider))
                    .unwrap_or_else(|| node.provider.clone()),
                independent: None,
                unanswered: None,
            }));
            return skipped;
        }
        let (verify_node, run_context) = (verify_node.clone(), context.clone());
        let call: VerifyFn = Rc::new(move |n| verify_node(n, run_context.clone()));
        with_verify_deadline(call, VERIFY_TIMEOUT_MS, context.signal.clone())(node)
    })
}

#[async_trait::async_trait(?Send)]
impl NodeSupervisor for SupervisorBrain {
    fn should_execute(&self, task: String, goal_tree: Option<GoalTree>) -> Result<bool, AppError> {
        Ok(self.wants(&JsString::from(task.as_str()), goal_tree.as_ref()))
    }

    async fn execute(
        &self,
        task: String,
        context: SupervisorContext,
    ) -> Result<Option<SupervisorResult>, AppError> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(fault) = test_edges::asked() {
            return Err(fault);
        }
        self.run(JsString::from(task.as_str()), context).await
    }
}

/// A fault a test puts at the door of `execute`, and how often the door was used (`vi.spyOn` of
/// `execute` in the original's tests). Never in a product build.
#[cfg(any(test, feature = "test-hooks"))]
pub mod test_edges {
    use std::cell::{Cell, RefCell};

    use sb_contracts::AppError;

    thread_local! {
        static FAULT: RefCell<Option<AppError>> = RefCell::default();
        static ASKED: Cell<usize> = Cell::default();
    }

    /// The next `execute` fails with `error`; the count starts over.
    pub fn fail_once(error: AppError) {
        FAULT.set(Some(error));
        ASKED.set(0);
    }

    /// How often `execute` was called since [`fail_once`].
    pub fn calls() -> usize {
        ASKED.get()
    }

    pub(super) fn asked() -> Option<AppError> {
        ASKED.set(ASKED.get() + 1);
        FAULT.take()
    }
}
