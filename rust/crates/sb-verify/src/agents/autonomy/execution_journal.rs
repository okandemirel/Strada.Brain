//! `agents/autonomy/execution-journal.ts`: what a run has done, failed at and learned.

use std::collections::HashSet;

use sb_contracts::agent_core::routing::routing_types::PhaseOutcomeStatus;
use sb_contracts::agents::agent_state::{AgentPhase, AgentState, StepResult};
use sb_contracts::agents::providers::provider_core_interface::{ToolCall, ToolResult};
use sb_js::JsString;

use super::loop_recovery_review::{LoopRecoveryBrief, LoopRecoveryDecisionKind};
use super::review_text::{collapse_spaces, join, join_filled, js, trim, trim_end};
use super::verifier_pipeline::{VerifierPipelineDecision, VerifierPipelineResult};

const MAX_ENTRIES: usize = 120;
const MAX_FAILURES: u32 = 6;

#[derive(Clone, Copy, PartialEq, Eq)]
enum EntryKind {
    Plan,
    ToolBatch,
    Reflection,
    Verifier,
    Rollback,
    LoopRecovery,
    DelegatedDiagnosis,
}

/// What is read of an entry: the original's other members are never read.
struct Entry {
    kind: EntryKind,
    summary: JsString,
}

struct Branch {
    id: String,
    parent_id: Option<String>,
}

struct StrategyFailure {
    key: String,
    fingerprint: JsString,
    failures: u32,
    last_reason: JsString,
    last_seen_at: f64,
}

/// A `Set`: the order of first insertion.
#[derive(Default)]
struct OrderedSet {
    order: Vec<JsString>,
    seen: HashSet<JsString>,
}

impl OrderedSet {
    fn add(&mut self, value: JsString) {
        if self.seen.insert(value.clone()) {
            self.order.push(value);
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExecutionJournalSnapshot {
    pub branch_summary: Option<JsString>,
    pub verifier_summary: Option<JsString>,
    pub learned_insights: Vec<JsString>,
}

pub struct ToolBatch<'a> {
    pub phase: AgentPhase,
    pub tool_calls: &'a [ToolCall],
    pub tool_results: &'a [ToolResult],
    pub provider_name: Option<&'a str>,
    pub model_id: Option<&'a str>,
}

pub struct RecoveryBriefParams<'a> {
    pub fingerprint: &'a JsString,
    pub latest_reason: Option<&'a JsString>,
    pub touched_files: Option<&'a [JsString]>,
    pub recovery_episode: f64,
    pub available_delegations: &'a [JsString],
}

pub struct ExecutionJournal {
    entries: Vec<Entry>,
    branches: Vec<Branch>,
    strategy_failures: Vec<StrategyFailure>,
    current_branch_id: String,
    branch_counter: u32,
    last_stable_checkpoint: Option<JsString>,
    last_verifier_summary: Option<JsString>,
    last_required_actions: Vec<JsString>,
    project_world_summary: Option<JsString>,
    project_world_fingerprint: Option<JsString>,
    learned_insights: OrderedSet,
    recent_user_facing_progress: Vec<JsString>,
    recent_recovery_notes: Vec<JsString>,
}

/// Keep the last `most` items.
fn keep_last<T>(items: &mut Vec<T>, most: usize) {
    if items.len() > most {
        items.drain(..items.len() - most);
    }
}

fn last<T>(items: &[T], most: usize) -> &[T] {
    items
        .get(items.len().saturating_sub(most)..)
        .unwrap_or_default()
}

impl ExecutionJournal {
    pub fn new(_task_description: &JsString) -> Self {
        // The root branch's trigger is never read.
        Self {
            entries: Vec::new(),
            branches: vec![Branch {
                id: "root".into(),
                parent_id: None,
            }],
            strategy_failures: Vec::new(),
            current_branch_id: "root".into(),
            branch_counter: 0,
            last_stable_checkpoint: None,
            last_verifier_summary: None,
            last_required_actions: Vec::new(),
            project_world_summary: None,
            project_world_fingerprint: None,
            learned_insights: OrderedSet::default(),
            recent_user_facing_progress: Vec::new(),
            recent_recovery_notes: Vec::new(),
        }
    }

    /// Carries the insights and verifier state of a previous attempt forward.
    pub fn seed_from_snapshot(&mut self, previous: &ExecutionJournalSnapshot) {
        for insight in previous.learned_insights.iter().take(50) {
            if insight.len() <= 500 {
                self.learned_insights.add(insight.clone());
            }
        }
        if let Some(summary) = previous.verifier_summary.as_ref().filter(|s| !s.is_empty()) {
            self.last_verifier_summary = Some(summary.clone());
        }
    }

    pub fn record_plan(&mut self, plan: Option<&JsString>) {
        let summary = summarize_text(plan, 240);
        if summary.is_empty() {
            return;
        }
        self.push_entry(EntryKind::Plan, summary);
    }

    pub fn record_tool_batch(&mut self, params: &ToolBatch<'_>) {
        if params.tool_calls.is_empty() || params.tool_results.is_empty() {
            return;
        }
        let lines: Vec<JsString> = params
            .tool_calls
            .iter()
            .zip(params.tool_results)
            .map(|(call, result)| {
                let status = if result.is_error == Some(true) {
                    "FAIL "
                } else {
                    "OK "
                };
                js!(
                    status,
                    *call.name,
                    ": ",
                    summarize_text(Some(&result.content), 120)
                )
            })
            .take(4)
            .collect();
        let summary = join(&lines, " | ");
        if summary.is_empty() {
            return;
        }
        self.push_entry(EntryKind::ToolBatch, summary);
    }

    pub fn record_reflection(&mut self, decision: &str, text: Option<&JsString>) {
        let mut details = summarize_text(text, 180);
        if details.is_empty() {
            details = "no reflection details".into();
        }
        self.push_entry(EntryKind::Reflection, js!(decision, ": ", details));
    }

    pub fn record_verifier_result(&mut self, result: &VerifierPipelineResult) {
        self.record_verifier_result_as(result, &JsString::from(result.summary.as_str()));
    }

    /// [`Self::record_verifier_result`] with the summary as the original holds it: a cut may
    /// have split a surrogate pair, which `result.summary` cannot keep.
    pub fn record_verifier_result_as(
        &mut self,
        result: &VerifierPipelineResult,
        summary: &JsString,
    ) {
        let summary = summary.clone();
        self.last_verifier_summary = Some(summary.clone());
        self.last_required_actions = extract_required_actions(result.gate.as_ref());
        if result.decision == VerifierPipelineDecision::Approve {
            self.last_stable_checkpoint = Some(summary.clone());
        } else {
            self.learned_insights
                .add(js!("Verifier pipeline: ", summary));
            for action in self.last_required_actions.iter().take(3) {
                self.learned_insights.add(action.clone());
            }
        }
        let decision = sb_js::to_upper_case(result.decision.as_str());
        self.push_entry(EntryKind::Verifier, js!(decision, ": ", summary));
    }

    pub fn record_phase_outcome(
        &mut self,
        phase: &str,
        status: &PhaseOutcomeStatus,
        reason: &JsString,
    ) {
        let line = || js!(phase, ": ", summarize_text(Some(reason), 160));
        match status {
            PhaseOutcomeStatus::Approved => self.last_stable_checkpoint = Some(line()),
            PhaseOutcomeStatus::Replanned
            | PhaseOutcomeStatus::Failed
            | PhaseOutcomeStatus::Blocked => self.learned_insights.add(line()),
            _ => {}
        }
    }

    pub fn attach_project_world_context(&mut self, summary: &JsString, fingerprint: &JsString) {
        let summary = summarize_text(Some(summary), 220);
        let fingerprint = summarize_text(Some(fingerprint), 220);
        if summary.is_empty() || fingerprint.is_empty() {
            return;
        }
        self.project_world_summary = Some(summary);
        self.project_world_fingerprint = Some(fingerprint);
    }

    pub fn begin_replan(&mut self, state: &AgentState, reason: &JsString) {
        let failed_approach = summarize_approach(state);
        let anchored = |world: Option<&JsString>| {
            let world = world.map(|w| js!("world=", w)).unwrap_or_default();
            join_filled(&[world, failed_approach.clone()], " | ")
        };
        let key = fingerprint_approach(&anchored(self.project_world_fingerprint.as_ref()));
        let at = self.strategy_failures.iter().position(|f| f.key == key);
        let before = at
            .and_then(|i| self.strategy_failures.get(i))
            .map_or(0, |f| f.failures);
        let or_default = |max: i64, fallback: &str| {
            let text = summarize_text(Some(reason), max);
            if text.is_empty() {
                fallback.into()
            } else {
                text
            }
        };
        let memory = StrategyFailure {
            key,
            fingerprint: anchored(self.project_world_summary.as_ref()),
            failures: MAX_FAILURES.min(before + 1),
            last_reason: or_default(200, "replan requested"),
            last_seen_at: sb_rt::date_now(),
        };
        match at.and_then(|i| self.strategy_failures.get_mut(i)) {
            Some(slot) => *slot = memory,
            None => self.strategy_failures.push(memory),
        }

        self.learned_insights
            .add(js!("Avoid repeating this failed path: ", failed_approach));
        self.learned_insights.add(js!(
            "Replan trigger: ",
            or_default(160, "internal verifier requested a new approach")
        ));
        if let Some(world) = &self.project_world_summary {
            let anchor = js!("Project/world anchor: ", world);
            self.learned_insights.add(anchor);
        }

        self.branch_counter += 1;
        let id = format!("branch-{}", self.branch_counter);
        self.branches.push(Branch {
            id: id.clone(),
            parent_id: Some(std::mem::replace(&mut self.current_branch_id, id)),
        });
        self.push_entry(
            EntryKind::Rollback,
            js!("Replan branch opened. Failed path: ", failed_approach),
        );
    }

    pub fn get_learned_insights(&self) -> Vec<JsString> {
        last(&self.learned_insights.order, 8).to_vec()
    }

    pub fn record_user_facing_progress(&mut self, summary: &JsString) {
        let normalized = summarize_text(Some(summary), 180);
        if normalized.is_empty() {
            return;
        }
        self.recent_user_facing_progress.push(normalized);
        keep_last(&mut self.recent_user_facing_progress, 6);
    }

    pub fn record_loop_recovery_episode(
        &mut self,
        fingerprint: &JsString,
        decision: LoopRecoveryDecisionKind,
        summary: &JsString,
    ) {
        self.record_loop_recovery_episode_as(
            fingerprint,
            &JsString::from(decision.as_str()),
            summary,
        );
    }

    /// The same record for a decision no kind names: the reviewer's reply is not checked, and
    /// whatever it held is written as the original writes it.
    pub fn record_loop_recovery_episode_as(
        &mut self,
        fingerprint: &JsString,
        decision: &JsString,
        summary: &JsString,
    ) {
        let mut text = summarize_text(Some(summary), 200);
        if text.is_empty() {
            text = fingerprint.clone();
        }
        let line = js!("[", decision, "] ", text);
        self.recent_recovery_notes.push(line.clone());
        keep_last(&mut self.recent_recovery_notes, 4);
        self.learned_insights
            .add(js!("Avoid repeating loop fingerprint: ", fingerprint));
        self.learned_insights.add(js!("Recovery decision: ", line));
        self.push_entry(EntryKind::LoopRecovery, js!(fingerprint, " -> ", line));
    }

    pub fn record_delegated_diagnosis(&mut self, kind: &str, summary: &JsString) {
        let normalized = summarize_text(Some(summary), 220);
        if normalized.is_empty() {
            return;
        }
        self.learned_insights
            .add(js!("Delegated ", kind, " diagnosis: ", normalized));
        self.push_entry(EntryKind::DelegatedDiagnosis, js!(kind, ": ", normalized));
    }

    pub fn build_recovery_brief(&self, params: &RecoveryBriefParams<'_>) -> LoopRecoveryBrief {
        let batches: Vec<JsString> = self
            .entries
            .iter()
            .filter(|e| e.kind == EntryKind::ToolBatch)
            .map(|e| e.summary.clone())
            .collect();
        LoopRecoveryBrief {
            fingerprint: params.fingerprint.clone(),
            latest_reason: params.latest_reason.cloned(),
            verifier_summary: self.last_verifier_summary.clone(),
            required_actions: self.last_required_actions.iter().take(4).cloned().collect(),
            recent_tool_summaries: last(&batches, 3).to_vec(),
            touched_files: params
                .touched_files
                .unwrap_or_default()
                .iter()
                .take(5)
                .cloned()
                .collect(),
            recent_user_facing_progress: last(&self.recent_user_facing_progress, 3).to_vec(),
            recovery_episode: params.recovery_episode,
            available_delegations: params.available_delegations.to_vec(),
        }
    }

    pub fn snapshot(&self) -> ExecutionJournalSnapshot {
        let branch_summary = self.current_branch().map(|branch| {
            let labelled = |label: &str, value: Option<&JsString>| {
                value
                    .filter(|v| !v.is_empty())
                    .map(|v| js!(label, v))
                    .unwrap_or_default()
            };
            let parent = branch.parent_id.as_deref().map(JsString::from);
            join_filled(
                &[
                    js!("Branch ", branch.id),
                    labelled("parent ", parent.as_ref()),
                    labelled("stable checkpoint: ", self.last_stable_checkpoint.as_ref()),
                    labelled("world anchor: ", self.project_world_summary.as_ref()),
                ],
                " | ",
            )
        });
        ExecutionJournalSnapshot {
            branch_summary,
            verifier_summary: self.last_verifier_summary.clone(),
            learned_insights: self.get_learned_insights(),
        }
    }

    pub fn build_prompt_section(&self, phase: &AgentPhase) -> JsString {
        let mut lines: Vec<JsString> = Vec::new();
        if let Some(branch) = self.current_branch() {
            lines.push(js!("Current branch: ", branch.id));
            if let Some(parent) = &branch.parent_id {
                lines.push(js!("Parent branch: ", parent));
            }
        }
        if let Some(world) = &self.project_world_summary {
            lines.push(js!("Project/world anchor: ", world));
        }
        // An empty string is as good as none here, as in the original.
        let checkpoint = self
            .last_stable_checkpoint
            .as_ref()
            .filter(|s| !s.is_empty());
        let verifier = self
            .last_verifier_summary
            .as_ref()
            .filter(|s| !s.is_empty());
        let dashed = |lines: &mut Vec<JsString>, title: &str, items: &[JsString]| {
            if !items.is_empty() {
                lines.push(title.into());
                lines.extend(items.iter().map(|item| js!("- ", item)));
            }
        };
        if *phase == AgentPhase::Replanning {
            if let Some(checkpoint) = checkpoint {
                lines.push(js!("Last stable checkpoint: ", checkpoint));
            }
            if let Some(verifier) = verifier {
                lines.push(js!("Latest verifier result: ", verifier));
            }
            dashed(
                &mut lines,
                "Avoid repeating exhausted strategies:",
                &self.top_failed_strategies(),
            );
            let actions: Vec<JsString> =
                self.last_required_actions.iter().take(4).cloned().collect();
            dashed(&mut lines, "Required verifier actions:", &actions);
            dashed(
                &mut lines,
                "Recent loop recovery notes:",
                last(&self.recent_recovery_notes, 3),
            );
        } else if *phase == AgentPhase::Executing || *phase == AgentPhase::Reflecting {
            if let Some(verifier) = verifier {
                lines.push(js!("Verifier memory: ", verifier));
            }
            let recent: Vec<JsString> = last(&self.entries, 3)
                .iter()
                .map(|e| e.summary.clone())
                .collect();
            dashed(&mut lines, "Recent execution memory:", &recent);
            dashed(
                &mut lines,
                "Loop recovery memory:",
                last(&self.recent_recovery_notes, 2),
            );
        }
        if lines.is_empty() {
            return JsString::new();
        }
        js!("\n\n## Execution Journal\n", join(&lines, "\n"), "\n")
    }

    fn current_branch(&self) -> Option<&Branch> {
        self.branches
            .iter()
            .find(|b| b.id == self.current_branch_id)
    }

    fn top_failed_strategies(&self) -> Vec<JsString> {
        let mut sorted: Vec<&StrategyFailure> = self.strategy_failures.iter().collect();
        sorted.sort_by(|a, b| {
            b.failures
                .cmp(&a.failures)
                .then_with(|| b.last_seen_at.total_cmp(&a.last_seen_at))
        });
        sorted
            .iter()
            .take(3)
            .map(|f| {
                js!(
                    f.fingerprint,
                    " (failed ",
                    f.failures,
                    "x; last reason: ",
                    f.last_reason,
                    ")"
                )
            })
            .collect()
    }

    fn push_entry(&mut self, kind: EntryKind, summary: JsString) {
        self.entries.push(Entry { kind, summary });
        keep_last(&mut self.entries, MAX_ENTRIES);
    }
}

fn summarize_approach(state: &AgentState) -> JsString {
    let steps: Vec<JsString> = last(&state.step_results, 4)
        .iter()
        .map(format_step_result)
        .collect();
    let labelled = |label: &str, text: JsString| {
        if text.is_empty() {
            text
        } else {
            js!(label, text)
        }
    };
    let joined = join_filled(
        &[
            labelled("plan=", summarize_text(state.plan.as_ref(), 120)),
            labelled(
                "reflection=",
                summarize_text(state.last_reflection.as_ref(), 120),
            ),
            labelled("steps=", join(&steps, " -> ")),
        ],
        " | ",
    );
    if joined.is_empty() {
        "unclassified failed approach".into()
    } else {
        joined
    }
}

fn format_step_result(step: &StepResult) -> JsString {
    let outcome = if step.success { ":ok" } else { ":fail" };
    js!(step.tool_name, outcome)
}

fn fingerprint_approach(text: &JsString) -> String {
    // Every unit the pattern does not keep becomes a space, a lone surrogate among them.
    let lowered = sb_js::to_lower_case(&text.to_string_lossy());
    let mut out = String::new();
    let mut gap = false;
    for c in lowered.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if gap {
                out.push(' ');
                gap = false;
            }
            out.push(c);
        } else {
            gap = true;
        }
    }
    // `trim` drops the space a leading or trailing run became.
    let trimmed = out.trim_start();
    trimmed.get(..220).unwrap_or(trimmed).to_owned()
}

fn summarize_text(text: Option<&JsString>, max_length: i64) -> JsString {
    let Some(text) = text.filter(|t| !t.is_empty()) else {
        return JsString::new();
    };
    let normalized = trim(&collapse_spaces(text));
    if normalized.len() as i64 <= max_length {
        return normalized;
    }
    js!(
        trim_end(&normalized.slice(0, Some((max_length - 3).max(0)))),
        "..."
    )
}

fn extract_required_actions(gate: Option<&JsString>) -> Vec<JsString> {
    let Some(gate) = gate else {
        return Vec::new();
    };
    gate.units()
        .split(|&u| u == u16::from(b'\n'))
        .map(sb_js::trim_units)
        .filter(|line| line.starts_with(&[u16::from(b'-'), u16::from(b' ')]))
        .map(|line| {
            JsString::from_units(sb_js::trim_units(line.get(2..).unwrap_or_default()).to_vec())
        })
        .filter(|line| !line.is_empty())
        .take(6)
        .collect()
}
