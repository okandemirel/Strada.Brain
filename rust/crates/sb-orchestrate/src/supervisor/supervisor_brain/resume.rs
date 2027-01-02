//! A resume of a plan whose every step is already completed.

use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::config::subsystem_config_types::{VerificationConfig, VerificationMode};
use sb_contracts::goals::types::{GoalStatus, GoalTree};
use sb_contracts::supervisor::supervisor_types::{
    NodeResult, NodeStatus, SupervisorContext, SupervisorResult,
};
use sb_goals::goals::goal_storage::NodeUpdate;
use sb_js::JsString;
use sb_js::number::{js_max, round};
use sb_log::logger::{Meta, get_logger_safe};
use sb_rt::{Task, race, set_timeout, start};

use crate::supervisor::result_aggregator::{ResultAggregator, VerifyFn};
use crate::supervisor::stopped_plan_summary::{StoppedPlan, describe_unapproved_steps};
use crate::supervisor::supervisor_brain::SupervisorBrain;
use crate::supervisor::supervisor_brain::dag::{OrderedIds, dependent_closure};
use crate::supervisor::supervisor_brain::pipeline::{
    listener_of, make_partial_result, stopped_plan,
};
use crate::supervisor::text::{head, join, js};

use sb_agent::agents::liveness_hub::{LIVENESS_HEARTBEAT_MS, with_liveness_heartbeat};

/// Floor for the resume re-verification deadline.
pub(crate) const RESUME_VERIFY_MIN_MS: f64 = 120_000.0;

/// Refuses every verification asked for after the batch deadline: the race that gave up does not
/// cancel the aggregator.
pub fn stop_after_deadline<N: 'static, R: Clone + 'static>(
    verify: Rc<dyn Fn(N) -> Task<Result<R, AppError>>>,
    deadline_passed: Rc<dyn Fn() -> bool>,
) -> Rc<dyn Fn(N) -> Task<Result<R, AppError>>> {
    Rc::new(move |node| {
        if deadline_passed() {
            let refused = Task::pending();
            refused.settle(Err(AppError::new(
                "resume re-verification deadline passed before this node was verified",
            )));
            return refused;
        }
        verify(node)
    })
}

/// The result of a tree whose every leaf is completed: the plan is done, not empty.
pub fn completed_plan_on_resume(tree: Option<&GoalTree>) -> Option<SupervisorResult> {
    let tree = tree?;
    let parents: HashSet<&str> = tree
        .nodes
        .iter()
        .filter_map(|(_, node)| node.parent_id.as_deref())
        .collect();
    let leaves: Vec<_> = tree
        .nodes
        .iter()
        .filter(|(id, _)| **id != tree.root_id && !parents.contains(id.as_str()))
        .map(|(_, node)| node)
        .collect();
    if leaves.is_empty() || leaves.iter().any(|n| n.status != GoalStatus::Completed) {
        return None;
    }
    let node_results: Vec<NodeResult> = leaves
        .iter()
        .map(|n| NodeResult {
            node_id: n.id.clone(),
            status: NodeStatus::Ok,
            output: n.result.clone().unwrap_or_default(),
            blocked_reason: None,
            artifacts: Vec::new(),
            tool_results: Vec::new(),
            provider: "resume".to_string(),
            model: "saved-plan".to_string(),
            cost: 0.0,
            duration: js_max(
                0.0,
                n.completed_at.unwrap_or(n.updated_at) - n.started_at.unwrap_or(n.created_at),
            ),
            terminal_key: None,
            infrastructure_fault: None,
        })
        .collect();
    let lines: Vec<JsString> = leaves
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let more = if n.task.len() > 160 { "…" } else { "" };
            js!(i + 1, ". ", &head(&n.task, 160), more)
        })
        .collect();
    let count = leaves.len() as f64;
    Some(SupervisorResult {
        success: true,
        partial: false,
        output: js!(
            "All ",
            leaves.len(),
            " planned steps were already completed before this resume; nothing was left to run.\n\n",
            &join(&lines, "\n")
        ),
        total_nodes: count,
        succeeded: count,
        failed: 0.0,
        blocked: 0.0,
        skipped: 0.0,
        total_cost: 0.0,
        total_duration: node_results
            .iter()
            .fold(0.0, |max, r| js_max(max, r.duration)),
        node_results,
        verification: None,
    })
}

impl SupervisorBrain {
    /// The saved results are verified again, every one of them, before a resume may count as done:
    /// a node's "completed" is persisted before the verifier runs.
    pub(crate) async fn resume_completed(
        &self,
        already_done: SupervisorResult,
        task: &JsString,
        context: &SupervisorContext,
        decomposed: &GoalTree,
        goal_root_id: &str,
    ) -> Result<SupervisorResult, AppError> {
        let mut meta = Meta::new();
        meta.insert("goalRootId", goal_root_id);
        meta.insert("steps", already_done.total_nodes);
        let Some(verify_node) = self.verify_node.clone() else {
            let _ = get_logger_safe().info(
                "Saved plan already complete on resume — nothing left to run (no verifier configured)",
                Some(meta),
            );
            return Ok(already_done);
        };

        let passed = Rc::new(Cell::new(false));
        let call: VerifyFn = {
            let context = context.clone();
            Rc::new(move |node| verify_node(node, context.clone()))
        };
        let guard = passed.clone();
        let verifier = Rc::new(ResultAggregator::new(
            VerificationConfig {
                mode: VerificationMode::Always,
                sampling_rate: 1.0,
                prefer_different_provider: true,
                max_verification_cost: f64::INFINITY,
            },
            Some(stop_after_deadline(call, Rc::new(move || guard.get()))),
            None,
        ));
        // A verifier that never settles must not hold the resume open while the heartbeat
        // reports liveness: the whole batch gets a deadline.
        let deadline_ms = js_max(
            RESUME_VERIFY_MIN_MS,
            self.config.node_timeout_ms * js_max(1.0, already_done.node_results.len() as f64),
        );
        let checked = already_done.node_results.clone();
        let aggregator = verifier.clone();
        let answered = start(with_liveness_heartbeat(
            context.envelope.chat_id.clone(),
            move || {
                let report =
                    start(async move { Some(aggregator.verify_with_report(checked).await) });
                let expired = Task::pending();
                let expire = expired.clone();
                set_timeout(deadline_ms, move || {
                    passed.set(true);
                    expire.settle(None);
                })
                .unref();
                let first = race(vec![report, expired]);
                async move { first.await.value }
            },
            listener_of(context),
            LIVENESS_HEARTBEAT_MS,
        ))
        .await;
        let Some(verified) = answered else {
            let mut meta = meta;
            meta.insert("deadlineMs", deadline_ms);
            let _ = get_logger_safe().warn(
                "Resume re-verification timed out — the saved plan is not counted as done",
                Some(meta),
            );
            return Ok(make_partial_result(
                Vec::new(),
                js!(
                    "The saved plan could not be re-verified within ",
                    round(deadline_ms / 1000.0),
                    " s, so it is not counted as done."
                ),
            ));
        };
        let (verified, report) = verified?;
        if context.signal.as_ref().is_some_and(|s| s.aborted()) {
            return Ok(make_partial_result(
                Vec::new(),
                "Aborted during resume re-verification".into(),
            ));
        }
        let plan: StoppedPlan = stopped_plan(task, decomposed);
        let mut synthesized = verifier.synthesize(verified.clone(), Some(&plan));
        synthesized.verification = Some(report);
        // Nobody looked is not approval: every saved node must have been approved.
        let unapproved = report.candidates - report.approved;
        if unapproved > 0.0 {
            let detail = describe_unapproved_steps(&verified, &plan);
            // A rejected step is no longer a completed checkpoint, nor is anything built on it.
            let not_ok = || verified.iter().filter(|r| r.status != NodeStatus::Ok);
            let rejected: OrderedIds = not_ok().map(|r| r.node_id.as_str()).collect();
            let tree = context.goal_tree.as_ref();
            for id in dependent_closure(tree, &rejected) {
                let node = tree.and_then(|t| t.nodes.get(&id));
                // `new Map`: the last result of an id is the one kept.
                let why = not_ok()
                    .rfind(|r| r.node_id == id)
                    .map(|r| head(&r.output, 500))
                    .unwrap_or_else(|| {
                        "a step this one depends on was rejected on resume; its input may have changed"
                            .into()
                    });
                if let Some(storage) = &self.goal_storage {
                    // Persistence is best effort; the returned result still says failed.
                    let _ = storage.update_node_status(
                        &id,
                        "failed",
                        NodeUpdate {
                            result: node.and_then(|n| n.result.clone()),
                            error: Some(why),
                            retry_count: node.and_then(|n| n.retry_count),
                            redecomposition_count: node.and_then(|n| n.redecomposition_count),
                            review_status: node
                                .and_then(|n| n.review_status.as_ref())
                                .map(|s| s.as_str().into()),
                            review_iterations: node.and_then(|n| n.review_iterations),
                        },
                    );
                }
            }
            synthesized.success = false;
            synthesized.partial = true;
            synthesized.output = js!(
                "The saved plan was re-verified on resume and ",
                unapproved,
                " of ",
                report.candidates,
                " step(s) did not pass: ",
                report.approved,
                " approved, ",
                report.flagged,
                " flagged, ",
                report.rejected,
                " rejected, ",
                report.not_verified,
                " not verified.\n",
                &detail
            );
            return Ok(synthesized);
        }
        meta.insert("approved", report.approved);
        meta.insert("rejected", report.rejected);
        meta.insert("flagged", report.flagged);
        meta.insert("success", synthesized.success);
        let _ = get_logger_safe().info(
            "Saved plan already complete on resume — re-verified before counting it done",
            Some(meta),
        );
        if synthesized.success {
            synthesized.output = js!(
                &already_done.output,
                "\n\nRe-verified on resume: ",
                report.approved,
                " of ",
                report.candidates,
                " step(s) approved."
            );
        }
        Ok(synthesized)
    }
}
