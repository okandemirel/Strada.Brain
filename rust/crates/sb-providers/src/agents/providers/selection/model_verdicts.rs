//! `agents/providers/selection/model-verdicts.ts`: verdicts per exact (seat, model) and kind of
//! work, and the labels they earn. A verdict judges the work of the model that served it.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, ExecutionRole, ExecutionTrace, ExecutionTraceSource, PhaseOutcome,
    PhaseOutcomeStatus, TaskType,
};
use sb_contracts::agents::providers::selection::run_evidence::{RunChanged, RunEvidence};
use sb_log::{Meta, get_logger_safe};

use super::model_roster::{DAY_MS, ModelRosterStore, VerdictRow};
use crate::agents::providers::dynamic_behavioral_profiles::{
    MAX_EFFECTIVE_SAMPLES, PROFILE_PRIOR_WEIGHT,
};
use crate::agents::providers::ordered::Map;
use crate::agents::providers::provider_behavioral_profiles::WorkloadType;
use crate::agents::providers::provider_identity::{is_chain_name, provider_record_key};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerdictLabel {
    Unproven,
    Strong,
    Good,
    Mixed,
    Weak,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VerdictRecord {
    pub n: f64,
    pub successes: f64,
    pub score: f64,
    pub label: VerdictLabel,
}

impl VerdictLabel {
    pub fn as_str(self) -> &'static str {
        match self {
            VerdictLabel::Unproven => "unproven",
            VerdictLabel::Strong => "strong",
            VerdictLabel::Good => "good",
            VerdictLabel::Mixed => "mixed",
            VerdictLabel::Weak => "weak",
        }
    }
}

/// The kind of work a task is.
pub fn task_type_to_workload(task: TaskType) -> WorkloadType {
    match task {
        TaskType::Planning => WorkloadType::Planning,
        TaskType::CodeGeneration | TaskType::Refactoring => WorkloadType::Implementation,
        TaskType::CodeReview => WorkloadType::Review,
        TaskType::SimpleQuestion | TaskType::Conversational => WorkloadType::Coordination,
        TaskType::Analysis => WorkloadType::Analysis,
        TaskType::DestructiveOperation | TaskType::Debugging => WorkloadType::Debugging,
    }
}

pub const VERDICT_WINDOW_MS: f64 = 30.0 * DAY_MS;
/// Fewer verdicts than this never make a label.
pub const MIN_LABELLED_VERDICTS: f64 = 5.0;
/// Runs whose worker is remembered for a verification that follows.
const REMEMBERED_RUNS: usize = 1000;

#[derive(Clone, Debug, PartialEq)]
pub struct ModelRecord {
    pub seat: String,
    pub model: String,
    /// By the kind of work, as the rows name it, in the order first seen.
    pub kinds: Vec<(String, VerdictRecord)>,
    /// Over all kinds, one verdict per run: for the roles nothing measures.
    pub pooled: VerdictRecord,
}

impl ModelRecord {
    /// `record.kinds[kind]`.
    pub fn kind(&self, kind: &str) -> Option<&VerdictRecord> {
        self.kinds.iter().find(|(k, _)| k == kind).map(|(_, v)| v)
    }
}

/// `successes`: newest first; only the newest [`MAX_EFFECTIVE_SAMPLES`] count.
pub fn record_of(verdicts: impl IntoIterator<Item = bool>) -> VerdictRecord {
    let counted: Vec<bool> = verdicts
        .into_iter()
        .take(MAX_EFFECTIVE_SAMPLES as usize)
        .collect();
    let n = counted.len() as f64;
    let successes = counted.iter().filter(|success| **success).count() as f64;
    let score = (successes + PROFILE_PRIOR_WEIGHT / 2.0) / (n + PROFILE_PRIOR_WEIGHT);
    let label = if n < MIN_LABELLED_VERDICTS {
        VerdictLabel::Unproven
    } else if score >= 0.75 {
        VerdictLabel::Strong
    } else if score >= 0.6 {
        VerdictLabel::Good
    } else if score <= 0.4 {
        VerdictLabel::Weak
    } else {
        VerdictLabel::Mixed
    };
    VerdictRecord {
        n,
        successes,
        score,
        label,
    }
}

fn is_work(source: ExecutionTraceSource, role: ExecutionRole, phase: ExecutionPhase) -> bool {
    // An omitted source reads as supervisor-strategy, so the role and the phase are checked too.
    matches!(
        source,
        ExecutionTraceSource::SupervisorStrategy
            | ExecutionTraceSource::ToolTurnAffinity
            | ExecutionTraceSource::Synthesis
    ) && role != ExecutionRole::Reviewer
        && !phase.as_str().ends_with("-review")
}

/// Success, failure, or nothing to count.
pub fn judged_outcome(outcome: &PhaseOutcome) -> Option<bool> {
    if !is_work(outcome.source, outcome.role, outcome.phase) || outcome.awaits_owner == Some(true) {
        return None;
    }
    match outcome.status {
        PhaseOutcomeStatus::Approved => Some(true),
        PhaseOutcomeStatus::Replanned | PhaseOutcomeStatus::Blocked => Some(false),
        PhaseOutcomeStatus::Failed => {
            // A synthesis also fails on the call itself: only an answered one has output tokens.
            let answered = outcome
                .telemetry
                .as_ref()
                .and_then(|t| t.output_tokens)
                .unwrap_or(0.0)
                > 0.0;
            (outcome.source != ExecutionTraceSource::Synthesis || answered).then_some(false)
        }
        PhaseOutcomeStatus::Continued => None,
    }
}

/// A reported success of `kind`, held against what the run showed; `None` says nothing.
pub fn judged_success(kind: &str, evidence: Option<&RunEvidence>) -> Option<bool> {
    let Some(evidence) = evidence else {
        return Some(true);
    };
    let admitted = if evidence.admits {
        (evidence.changed == RunChanged::No).then_some(false)
    } else {
        Some(true)
    };
    // Only work that leaves a change behind can be seen not to have happened.
    if kind != "implementation" && kind != "debugging" {
        return admitted;
    }
    if evidence.undone {
        return Some(false);
    }
    if admitted != Some(true) {
        return admitted;
    }
    if evidence.changed == RunChanged::Yes {
        return Some(true);
    }
    (evidence.changed == RunChanged::No && evidence.claims).then_some(false)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worker {
    pub seat: String,
    pub model: String,
}

#[derive(Clone)]
struct Filed {
    seat: String,
    model: String,
    kind: String,
}

#[derive(Default)]
struct Remembered {
    /// run → who did its latest work.
    workers: Map<String, Filed>,
    /// run → the kind of work it was assigned as.
    kinds: Map<String, WorkloadType>,
    /// run → what it showed when it finished.
    results: Map<String, RunEvidence>,
}

fn remember<V>(map: &mut Map<String, V>, run: &str, value: V) {
    map.delete(run);
    map.set(run.to_owned(), value);
    if map.len() > REMEMBERED_RUNS
        && let Some(oldest) = map.first_key()
    {
        map.delete(&oldest);
    }
}

pub struct ModelVerdicts {
    remembered: RefCell<Remembered>,
    roster: Rc<ModelRosterStore>,
    is_seat: Box<dyn Fn(&str) -> bool>,
    now: Rc<dyn Fn() -> f64>,
}

impl ModelVerdicts {
    pub fn new(
        roster: Rc<ModelRosterStore>,
        is_seat: Box<dyn Fn(&str) -> bool>,
        now: Rc<dyn Fn() -> f64>,
    ) -> Self {
        Self {
            remembered: RefCell::default(),
            roster,
            is_seat,
            now,
        }
    }

    pub fn note_run_kind(&self, run: &str, kind: WorkloadType) {
        remember(&mut self.remembered.borrow_mut().kinds, run, kind);
    }

    /// Who did the run's latest work; `None` when that is not known exactly.
    pub fn worker_of(&self, run: &str) -> Option<Worker> {
        self.remembered.borrow().workers.get(run).map(|w| Worker {
            seat: w.seat.clone(),
            model: w.model.clone(),
        })
    }

    fn assigned_kind(&self, run: &str, task: TaskType) -> String {
        let remembered = self.remembered.borrow();
        let kind = remembered.kinds.get(run).copied();
        kind.unwrap_or_else(|| task_type_to_workload(task))
            .as_str()
            .to_owned()
    }

    pub fn note_trace(&self, trace: &ExecutionTrace) {
        // The synthesizer words the answer; it did not do the work a verifier judges.
        let Some(run) = trace.task_run_id.as_deref().filter(|r| !r.is_empty()) else {
            return;
        };
        if trace.source == ExecutionTraceSource::Synthesis
            || !is_work(trace.source, trace.role, trace.phase)
        {
            return;
        }
        let exact = self.exact_model(
            &trace.provider,
            trace.model.as_deref(),
            trace.model_unconfirmed,
        );
        self.remembered.borrow_mut().workers.delete(run);
        let Some((seat, model)) = exact else {
            return;
        };
        let kind = self.assigned_kind(run, trace.task.r#type);
        remember(
            &mut self.remembered.borrow_mut().workers,
            run,
            Filed { seat, model, kind },
        );
    }

    pub fn note_outcome(&self, outcome: &PhaseOutcome) -> Result<(), AppError> {
        let success = judged_outcome(outcome);
        let exact = self.exact_model(
            &outcome.provider,
            outcome.model.as_deref(),
            outcome.model_unconfirmed,
        );
        let run = outcome.task_run_id.as_deref().filter(|r| !r.is_empty());
        let (Some(success), Some((seat, model)), Some(run)) = (success, exact, run) else {
            return Ok(());
        };
        let kind = self.assigned_kind(run, outcome.task.r#type);
        let judged = if success {
            let result = self.remembered.borrow().results.get(run).copied();
            judged_success(&kind, result.as_ref())
        } else {
            Some(false)
        };
        match judged {
            Some(judged) => self.file(&Filed { seat, model, kind }, run, judged),
            None => Ok(()),
        }
    }

    /// The run finished: successes already filed for it are held against what it showed.
    pub fn note_run_result(&self, run: &str, evidence: RunEvidence) -> Result<(), AppError> {
        remember(&mut self.remembered.borrow_mut().results, run, evidence);
        let filed = self.roster.verdicts(self.since(), None)?;
        for row in filed.iter().filter(|row| row.run == run && row.success) {
            match judged_success(&row.kind, Some(&evidence)) {
                None => self.roster.drop_verdict(row)?,
                Some(false) => self.file(
                    &Filed {
                        seat: row.seat.clone(),
                        model: row.model.clone(),
                        kind: row.kind.clone(),
                    },
                    run,
                    false,
                )?,
                Some(true) => {}
            }
        }
        Ok(())
    }

    /// A verifier's pass or fail replaces what the run's worker said of itself.
    pub fn note_verification(&self, run: &str, success: bool) -> Result<(), AppError> {
        let Some(worker) = self.remembered.borrow().workers.get(run).cloned() else {
            return Ok(());
        };
        let own = self
            .roster
            .verdicts(self.since(), Some((&worker.seat, &worker.model)))?;
        let mut kinds = vec![worker.kind.clone()];
        for row in own.iter().filter(|row| row.run == run) {
            if !kinds.contains(&row.kind) {
                kinds.push(row.kind.clone());
            }
        }
        for kind in kinds {
            let result = self.remembered.borrow().results.get(run).copied();
            let passed =
                success && judged_success(&kind, result.as_ref()).unwrap_or(true);
            self.file(
                &Filed {
                    kind,
                    ..worker.clone()
                },
                run,
                passed,
            )?;
        }
        Ok(())
    }

    pub fn records(&self) -> Result<Vec<ModelRecord>, AppError> {
        let mut by_model: Vec<(String, String, Vec<VerdictRow>)> = Vec::new();
        for row in self.roster.verdicts(self.since(), None)? {
            let of_model = |(seat, model, _): &&mut (String, String, Vec<VerdictRow>)| {
                *seat == row.seat && *model == row.model
            };
            match by_model.iter_mut().find(of_model) {
                Some((_, _, rows)) => rows.push(row),
                None => by_model.push((row.seat.clone(), row.model.clone(), vec![row])),
            }
        }
        Ok(by_model
            .iter()
            .map(|(_, _, rows)| rows)
            .filter_map(|rows| {
                let first = rows.first()?;
                let mut kinds: Vec<(String, VerdictRecord)> = Vec::new();
                for row in rows {
                    if kinds.iter().any(|(kind, _)| *kind == row.kind) {
                        continue;
                    }
                    let of_kind = rows.iter().filter(|r| r.kind == row.kind);
                    kinds.push((row.kind.clone(), record_of(of_kind.map(|r| r.success))));
                }
                let mut runs = std::collections::HashSet::new();
                let per_run = rows.iter().filter(|row| runs.insert(row.run.as_str()));
                Some(ModelRecord {
                    seat: first.seat.clone(),
                    model: first.model.clone(),
                    kinds,
                    pooled: record_of(per_run.map(|row| row.success)),
                })
            })
            .collect())
    }

    fn since(&self) -> f64 {
        (self.now)() - VERDICT_WINDOW_MS
    }

    /// The seat and model that did the work; `None` when that is not known exactly.
    fn exact_model(
        &self,
        provider: &str,
        model: Option<&str>,
        unconfirmed: Option<bool>,
    ) -> Option<(String, String)> {
        let model = model.filter(|m| !m.is_empty())?;
        if unconfirmed == Some(true) || is_chain_name(Some(provider)) {
            return None;
        }
        let seat = provider_record_key(provider);
        (self.is_seat)(&seat).then(|| (seat, model.to_owned()))
    }

    fn file(&self, worker: &Filed, run: &str, success: bool) -> Result<(), AppError> {
        let current = || -> Result<VerdictRecord, AppError> {
            let rows = self
                .roster
                .verdicts(self.since(), Some((&worker.seat, &worker.model)))?;
            let of_kind = rows.iter().filter(|row| row.kind == worker.kind);
            Ok(record_of(of_kind.map(|row| row.success)))
        };
        let before = current()?.label;
        let row = VerdictRow {
            seat: worker.seat.clone(),
            model: worker.model.clone(),
            kind: worker.kind.clone(),
            run: run.to_owned(),
            success,
            at: (self.now)(),
        };
        self.roster.record_verdict(&row, self.since())?;
        let after = current()?;
        if after.label != before {
            let mut meta = Meta::new();
            meta.insert("seat", worker.seat.as_str());
            meta.insert("model", worker.model.as_str());
            meta.insert("kind", worker.kind.as_str());
            meta.insert("label", after.label.as_str());
            meta.insert("was", before.as_str());
            meta.insert("n", after.n);
            let _ = get_logger_safe().info("Model label", Some(meta));
        }
        Ok(())
    }
}

thread_local! {
    static ACTIVE: RefCell<Option<Rc<ModelVerdicts>>> = const { RefCell::new(None) };
}

fn active() -> Option<Rc<ModelVerdicts>> {
    ACTIVE.with_borrow(Clone::clone)
}

/// The returned function removes the recorder unless another has replaced it.
pub fn install_model_verdicts(verdicts: Rc<ModelVerdicts>) -> Box<dyn Fn()> {
    ACTIVE.with_borrow_mut(|held| *held = Some(verdicts.clone()));
    Box::new(move || {
        ACTIVE.with_borrow_mut(|held| {
            if held.as_ref().is_some_and(|h| Rc::ptr_eq(h, &verdicts)) {
                *held = None;
            }
        });
    })
}

/// A run never fails because a verdict could not be kept.
fn safely(note: impl FnOnce(&ModelVerdicts) -> Result<(), AppError>) {
    let Some(verdicts) = active() else {
        return;
    };
    if let Err(error) = note(&verdicts) {
        let mut meta = Meta::new();
        meta.insert("error", error.message.as_str());
        let _ = get_logger_safe().warn("Model verdict not recorded", Some(meta));
    }
}

pub fn note_run_kind(run: &str, kind: WorkloadType) {
    safely(|verdicts| {
        verdicts.note_run_kind(run, kind);
        Ok(())
    });
}

pub fn worker_of_run(run: &str) -> Option<Worker> {
    active()?.worker_of(run)
}

pub fn note_model_trace(trace: &ExecutionTrace) {
    safely(|verdicts| {
        verdicts.note_trace(trace);
        Ok(())
    });
}

pub fn note_model_outcome(outcome: &PhaseOutcome) {
    safely(|verdicts| verdicts.note_outcome(outcome));
}

pub fn note_run_result(run: &str, evidence: RunEvidence) {
    safely(|verdicts| verdicts.note_run_result(run, evidence));
}

pub fn note_node_verification(run: &str, success: bool) {
    safely(|verdicts| verdicts.note_verification(run, success));
}
