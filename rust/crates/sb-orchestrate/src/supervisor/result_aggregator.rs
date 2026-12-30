//! `supervisor/result-aggregator.ts`: collect, verify, synthesize.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::config::subsystem_config_types::{VerificationConfig, VerificationMode};
use sb_contracts::supervisor::supervisor_types::{
    NodeResult, NodeStatus, SupervisorResult, VerificationReport,
};
use sb_goals::supervisor::supervisor_types::{Verdict, VerificationVerdict};
use sb_js::jsre::{self, RegExp};
use sb_js::number::js_max;
use sb_js::{JsString, sort_by};
use sb_rt::Task;

use crate::supervisor::stopped_plan_summary::{StoppedPlan, describe_stopped_plan};
use crate::supervisor::text::{join, js};

thread_local! {
    static REPORT_SHAPED_ISSUE_RE: RefCell<RegExp> = RefCell::new(jsre::fixed(
        r"output (is )?incomplete|meta-?statement|no (final )?(report|summary)|(output|response|report) (is )?(empty|missing)|did not (report|summari[sz]e)|only (a )?(status|meta)",
        "i",
    ));
    /// Words that carry no finding of their own once the phrase above is removed.
    static REPORT_FILLER_RE: RefCell<RegExp> = RefCell::new(jsre::fixed(
        r"^(?:task|node|output|response|report|summary|final|result|results|the|a|an|is|was|were|be|been|it|this|that|there|no|not|only|just|and|or|of|for|with|in|on|to|meta|statement|s)$",
        "i",
    ));
    static WORD_BREAK_RE: RefCell<RegExp> = RefCell::new(jsre::fixed(r"[^\p{L}\p{N}]+", "u"));
}

/// Is this issue about the report and nothing else? What the phrase leaves behind decides: a
/// remainder that names anything is a defect.
pub fn is_report_shaped_issue(issue: &JsString) -> bool {
    let text = issue.units();
    let Some(m) = REPORT_SHAPED_ISSUE_RE.with_borrow_mut(|re| {
        re.last_index = 0;
        re.exec(text)
    }) else {
        return false;
    };
    let mut rest = text.get(..m.index).unwrap_or_default().to_vec();
    rest.push(u16::from(b' '));
    rest.extend_from_slice(text.get(m.end..).unwrap_or_default());
    let words = WORD_BREAK_RE.with_borrow_mut(|re| {
        re.last_index = 0;
        jsre::try_split(&rest, re, None).unwrap_or_default()
    });
    REPORT_FILLER_RE.with_borrow_mut(|re| {
        words
            .into_iter()
            .map(Option::unwrap_or_default)
            .filter(|w| !w.is_empty())
            .all(|w| {
                re.last_index = 0;
                re.test(&w)
            })
    })
}

/// The verifier judged the report and the node's files landed: a flag, not a failure.
pub fn is_report_only_rejection(node: &NodeResult, issues: &[JsString]) -> bool {
    !node.artifacts.is_empty() && !issues.is_empty() && issues.iter().all(is_report_shaped_issue)
}

/// Categorized node results from the collect stage.
#[derive(Clone, Debug, Default)]
pub struct CollectedResults {
    pub succeeded: Vec<NodeResult>,
    pub failed: Vec<NodeResult>,
    pub blocked: Vec<NodeResult>,
    pub skipped: Vec<NodeResult>,
    /// Nodes stopped by a control-plane abort: excluded from the success/failure gate.
    pub cancelled: Vec<NodeResult>,
}

/// The verifier of one node. It returns a promise already made.
pub type VerifyFn = Rc<dyn Fn(NodeResult) -> Task<Result<VerificationVerdict, AppError>>>;
/// Which ok nodes the active mode is willing to verify at all.
pub type InScope = Rc<dyn Fn(&NodeResult) -> bool>;
/// `Math.random`, for sampling.
pub type Random = Rc<dyn Fn() -> f64>;

/// `Math.random()`: a double in [0, 1).
fn math_random() -> f64 {
    let mut bytes = [0_u8; 8];
    // The generator does not fail on a supported system; a zero samples the node.
    let _ = getrandom::fill(&mut bytes);
    (u64::from_le_bytes(bytes) >> 11) as f64 / (1_u64 << 53) as f64
}

/// Verifier "providers" that mean nobody answered.
const UNANSWERED_VERIFIER: [&str; 2] = ["timeout", "aborted"];

pub struct ResultAggregator {
    config: VerificationConfig,
    verify_fn: Option<VerifyFn>,
    in_scope: Option<InScope>,
    random: Random,
}

impl ResultAggregator {
    pub fn new(
        config: VerificationConfig,
        verify_fn: Option<VerifyFn>,
        in_scope: Option<InScope>,
    ) -> Self {
        Self {
            config,
            verify_fn,
            in_scope,
            random: Rc::new(math_random),
        }
    }

    /// The same with another `Math.random`.
    pub fn with_random(mut self, random: Random) -> Self {
        self.random = random;
        self
    }

    // ── Stage 1: Collect ────────────────────────────────────────────────────

    /// Categorize results by status.
    pub fn collect(&self, results: &[NodeResult]) -> CollectedResults {
        let mut collected = CollectedResults::default();
        for r in results {
            match r.status {
                NodeStatus::Ok => collected.succeeded.push(r.clone()),
                NodeStatus::Failed => {
                    if r.blocked_reason.as_ref().is_some_and(|b| !b.is_empty()) {
                        collected.blocked.push(r.clone());
                    } else {
                        collected.failed.push(r.clone());
                    }
                }
                NodeStatus::Skipped => collected.skipped.push(r.clone()),
                NodeStatus::Cancelled => collected.cancelled.push(r.clone()),
            }
        }
        collected
    }

    // ── Stage 2: Verify ─────────────────────────────────────────────────────

    /// Cross-validate results and say what was measured: the report carries the count of
    /// nodes a verifier actually judged.
    pub async fn verify_with_report(
        &self,
        results: Vec<NodeResult>,
    ) -> Result<(Vec<NodeResult>, VerificationReport), AppError> {
        let mode = self.config.mode;
        let mut approved = 0.0;
        let mut flagged = 0.0;
        let mut rejected = 0.0;
        let mut same_provider = 0.0;

        // `candidates` is the ok nodes eligible under the active mode.
        let mut candidates: Vec<usize> = Vec::new();
        for (i, r) in results.iter().enumerate() {
            if r.status == NodeStatus::Ok && self.in_scope.as_ref().is_none_or(|scope| scope(r)) {
                candidates.push(i);
            }
        }
        let count = candidates.len() as f64;

        let verify_fn = match &self.verify_fn {
            Some(f) if mode != VerificationMode::Disabled => f.clone(),
            _ => {
                let report = VerificationReport {
                    candidates: count,
                    verified: 0.0,
                    approved,
                    flagged,
                    rejected,
                    not_verified: count,
                    same_provider: None,
                };
                return Ok((results, report));
            }
        };

        let to_verify: Vec<usize> = match mode {
            VerificationMode::Always | VerificationMode::CriticalOnly => candidates,
            VerificationMode::Sampling => {
                let rate = js_max(0.0, sb_js::number::js_min(1.0, self.config.sampling_rate));
                candidates
                    .into_iter()
                    .filter(|_| (self.random)() < rate)
                    .collect()
            }
            VerificationMode::Disabled => Vec::new(),
        };

        // Cheapest first, so the budget covers the most nodes possible.
        let mut updated = results.clone();
        let mut spend = 0.0;
        let mut ordered: Vec<NodeResult> = to_verify
            .into_iter()
            .filter_map(|i| results.get(i).cloned())
            .collect();
        sort_by(&mut ordered, |a, b| {
            js_max(a.cost, 0.0) - js_max(b.cost, 0.0)
        });
        for node in ordered {
            let projected = spend + js_max(node.cost, 0.0) * 0.1;
            let max = self.config.max_verification_cost;
            if max.is_finite() && projected > max {
                continue;
            }
            spend = projected;
            let verdict = verify_fn(node.clone()).await?;

            // `sameProvider` is a share of `verified`.
            if verdict.independent == Some(false) && verdict.verdict != Verdict::Skipped {
                same_provider += 1.0;
            }
            match verdict.verdict {
                Verdict::Approve => approved += 1.0,
                Verdict::FlagIssues => flagged += 1.0,
                Verdict::Reject => rejected += 1.0,
                Verdict::Skipped => {}
            }

            let found = updated.iter().position(|r| r.node_id == node.node_id);
            let joined = verdict.issues.as_ref().map(|issues| join(issues, ", "));

            // A check that did not answer is not a check that passed.
            if verdict.verdict == Verdict::Skipped
                && (verdict.unanswered.is_some()
                    || UNANSWERED_VERIFIER.contains(&verdict.verifier_provider.as_str()))
                && let Some(slot) = found.and_then(|idx| updated.get_mut(idx))
            {
                let why = joined
                    .clone()
                    .unwrap_or_else(|| "the check did not answer".into());
                slot.output = js!(slot.output, "\n\n[NOT VERIFIED — ", why, "]");
            }

            let issues = verdict.issues.clone().unwrap_or_default();
            let details = || joined.clone().unwrap_or_else(|| "no details".into());
            if verdict.verdict == Verdict::Reject {
                if let Some(slot) = found.and_then(|idx| updated.get_mut(idx)) {
                    if is_report_only_rejection(slot, &issues) {
                        // The verifier judged the report; the node's files landed.
                        let landed = slot.artifacts.len();
                        slot.output = js!(
                            slot.output,
                            "\n\n[VERIFIER REJECTED THE REPORT — ",
                            landed,
                            " file(s) this node changed still stand; not positively verified: ",
                            details(),
                            "]"
                        );
                    } else {
                        slot.status = NodeStatus::Failed;
                        slot.output = js!("Verification rejected: ", details());
                    }
                }
            } else if verdict.verdict == Verdict::FlagIssues
                && !issues.is_empty()
                && let Some(slot) = found.and_then(|idx| updated.get_mut(idx))
            {
                // The node still passes, but the flags travel with its output.
                let lines: Vec<JsString> = issues.iter().map(|issue| js!("- ", issue)).collect();
                slot.output = js!(
                    slot.output,
                    "\n\n[VERIFIER FLAGS — unresolved; this node was NOT positively verified]\n",
                    join(&lines, "\n")
                );
            }
        }

        let verified = approved + flagged + rejected;
        let report = VerificationReport {
            candidates: count,
            verified,
            approved,
            flagged,
            rejected,
            not_verified: count - verified,
            same_provider: (same_provider > 0.0).then_some(same_provider),
        };
        Ok((updated, report))
    }

    // ── Conflict detection ──────────────────────────────────────────────────

    /// File paths that appear in artifacts of multiple ok nodes.
    pub fn detect_conflicts(&self, results: &[NodeResult]) -> Vec<String> {
        let mut counts: Vec<(&str, usize)> = Vec::new();
        for result in results.iter().filter(|r| r.status == NodeStatus::Ok) {
            for artifact in &result.artifacts {
                match counts.iter_mut().find(|(p, _)| *p == artifact.path) {
                    Some(entry) => entry.1 += 1,
                    None => counts.push((&artifact.path, 1)),
                }
            }
        }
        counts
            .into_iter()
            .filter(|(_, count)| *count > 1)
            .map(|(path, _)| path.to_owned())
            .collect()
    }

    // ── Stage 3: Synthesize ─────────────────────────────────────────────────

    /// A `SupervisorResult` from collected node results. `plan` names the steps in what the
    /// user reads when the run did not finish.
    pub fn synthesize(
        &self,
        results: Vec<NodeResult>,
        plan: Option<&StoppedPlan>,
    ) -> SupervisorResult {
        let c = self.collect(&results);
        let total_cost = results.iter().fold(0.0, |sum, r| sum + r.cost);
        let total_duration = results.iter().fold(0.0, |max, r| js_max(max, r.duration));

        let clean = c.failed.is_empty() && c.blocked.is_empty() && c.skipped.is_empty();
        // Cancelled nodes are excluded from the failure gate.
        let (success, partial, output, failed, skipped) = if clean {
            let outputs: Vec<JsString> = c.succeeded.iter().map(|r| r.output.clone()).collect();
            (true, !c.cancelled.is_empty(), join(&outputs, "\n\n"), 0, 0)
        } else {
            (
                false,
                !c.succeeded.is_empty() || !c.blocked.is_empty(),
                describe_stopped_plan(&results, plan),
                c.failed.len() + c.blocked.len(),
                c.skipped.len(),
            )
        };
        SupervisorResult {
            success,
            partial,
            output,
            total_nodes: results.len() as f64,
            succeeded: c.succeeded.len() as f64,
            failed: failed as f64,
            blocked: c.blocked.len() as f64,
            skipped: skipped as f64,
            total_cost,
            total_duration,
            node_results: results,
            verification: None,
        }
    }
}
