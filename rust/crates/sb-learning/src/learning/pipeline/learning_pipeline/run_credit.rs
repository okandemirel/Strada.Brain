//! What a run was shown and applied, held until its terminal verdict settles it.
//!
//! An instinct is credited at most once per run. A run's terminal verdict is final, including
//! for events that arrive after its teardown.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_contracts::core::event_bus::ToolResultEvent;
use sb_contracts::learning::types::{Instinct, InstinctStatus};

use super::facade::{LearningPipeline, LearningPipelineError, Result, SettlementOptions};
use crate::host::date_now;
use crate::learning::scoring::confidence_scorer::{Evidence, get_verdict_score};
use crate::learning::storage::learning_storage::{
    CreditSource, ExposureEntry, ExposureJudgement, InstinctCreditRecord, JudgedAs,
};

/// Bound on the exposure and judgement maps: the oldest run is forgotten first.
const MAX_SHOWN_RUNS: usize = 200;
/// Bound on the retained-verdict map.
const MAX_SETTLED_RUNS: usize = 200;

#[derive(Clone, Copy)]
pub(super) struct Credit {
    success: bool,
    verdict_score: f64,
    /// When the run was shown the guidance.
    exposed_at: f64,
}

#[derive(Clone)]
pub(super) struct SettledRun {
    session_id: String,
    run_id: String,
    terminal: (bool, f64),
    /// The instincts this run has already credited.
    credited: Rc<RefCell<HashSet<String>>>,
}

/// The verdict a run ended with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TerminalVerdict {
    pub success: bool,
    pub verdict_score: Option<f64>,
}

/// Guidance that was put in front of the model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GuidanceShown {
    pub session_id: String,
    /// Which run was shown it; off-run the chat is the scope.
    pub task_run_id: Option<String>,
    pub instinct_ids: Vec<String>,
    /// Defaults to now.
    pub shown_at: Option<f64>,
    /// The durable exposure row's own key, when it is not the run's.
    pub exposure_run_id: Option<String>,
}

/// A rule the run was shown and demonstrably did not use.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GuidanceNotApplied {
    pub session_id: String,
    pub task_run_id: Option<String>,
    pub instinct_id: String,
    pub exposed_at: Option<f64>,
    /// Beta weight of one non-application.
    pub beta_delta: f64,
    pub exposure_run_id: Option<String>,
}

/// An application somebody reported.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GuidanceApplied {
    pub session_id: String,
    pub task_run_id: Option<String>,
    pub instinct_id: String,
    pub exposed_at: Option<f64>,
    pub success: bool,
    pub verdict_score: f64,
    /// The movement the caller already made: recorded, never applied again.
    pub confidence_before: f64,
    pub confidence_after: f64,
    pub exposure_run_id: Option<String>,
}

/// What a judgement of one exposure did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuidanceJudgement {
    Recorded,
    Duplicate,
    AlreadySettled,
    UnknownInstinct,
}

impl GuidanceJudgement {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Recorded => "recorded",
            Self::Duplicate => "duplicate",
            Self::AlreadySettled => "already-settled",
            Self::UnknownInstinct => "unknown-instinct",
        }
    }
}

/// What a ledger row says beside the instinct.
struct CreditEntry<'a> {
    session_id: &'a str,
    success: bool,
    verdict_score: f64,
    source: CreditSource,
    confidence_after: f64,
    task_run_id: Option<&'a str>,
    exposed_at: Option<f64>,
    /// False: shown and demonstrably not used.
    applied: Option<bool>,
    exposure_run_id: Option<&'a str>,
}

/// `value?.trim()` when that is truthy.
fn trimmed(value: Option<&str>) -> Option<&str> {
    value.map(sb_js::trim).filter(|v| !v.is_empty())
}

/// Run-scoped key. The chat id alone cannot tell two sibling runs apart.
pub(super) fn run_credit_key(session_id: &str, run_id: Option<&str>) -> String {
    match trimmed(run_id) {
        Some(run) => format!("{session_id}\u{0}{run}"),
        None => session_id.to_owned(),
    }
}

/// The record of `key`, started when there is none; the oldest runs past `MAX_SHOWN_RUNS` go.
fn run_record<'a, V: Default>(map: &'a mut LinkedHashMap<String, V>, key: &str) -> &'a mut V {
    if !map.contains_key(key) {
        map.insert(key.to_owned(), V::default());
        while map.len() > MAX_SHOWN_RUNS {
            match map.front() {
                Some((oldest, _)) if oldest != key => {
                    map.pop_front();
                }
                _ => break,
            }
        }
    }
    // Present: just looked for or inserted, and never the one evicted.
    #[allow(clippy::expect_used)]
    map.get_mut(key).expect("the run has a record")
}

impl LearningPipeline {
    /// "This guidance is now in front of the model", reported by whoever put it there. The
    /// earliest report for a run wins.
    pub fn note_guidance_shown(&self, params: &GuidanceShown) {
        if params.instinct_ids.is_empty() {
            return;
        }
        let shown_at = params.shown_at.unwrap_or_else(date_now);
        let key = run_credit_key(&params.session_id, params.task_run_id.as_deref());
        for raw_id in &params.instinct_ids {
            let id = sb_js::trim(raw_id);
            {
                let mut runs = self.inner.run_guidance_shown_at.borrow_mut();
                let shown = run_record(&mut runs, &key);
                if id.is_empty() {
                    continue;
                }
                match shown.get_mut(id) {
                    Some(already) => {
                        if shown_at < *already {
                            *already = shown_at;
                        }
                    }
                    None => {
                        shown.insert(id.to_owned(), shown_at);
                    }
                }
            }
            // Durable: an exposure nothing judged cannot be told from guidance never shown.
            let exposure_run_id = trimmed(params.exposure_run_id.as_deref())
                .or_else(|| trimmed(params.task_run_id.as_deref()));
            // The row is the record, not the mechanism: a storage failure never stops guidance
            // reaching the prompt.
            let _ = self.inner.storage.record_instinct_exposure(&ExposureEntry {
                instinct_id: id.to_owned(),
                session_id: params.session_id.clone(),
                task_run_id: exposure_run_id.map(str::to_owned),
                shown_at,
            });
        }
    }

    /// Non-application evidence, through the one settlement ledger.
    pub fn note_guidance_not_applied(
        &self,
        params: &GuidanceNotApplied,
    ) -> Result<GuidanceJudgement> {
        let instinct_id = sb_js::trim(&params.instinct_id);
        if instinct_id.is_empty() {
            return Ok(GuidanceJudgement::UnknownInstinct);
        }
        let Some(instinct) = self.inner.storage.get_instinct(instinct_id)? else {
            return Ok(GuidanceJudgement::UnknownInstinct);
        };
        let credit_key = run_credit_key(&params.session_id, params.task_run_id.as_deref());
        run_record(&mut self.inner.run_non_applied.borrow_mut(), &credit_key);
        let exposed_at = params.exposed_at.unwrap_or_else(date_now);
        if self.is_judged(&credit_key, instinct_id, exposed_at) {
            return Ok(GuidanceJudgement::Duplicate);
        }
        let settled = self.inner.settled_runs.borrow().get(&credit_key).cloned();
        if let Some(settled) = &settled
            && settled.credited.borrow().contains(instinct_id)
        {
            // The run's terminal verdict already spoke for this exposure: the first writer wins.
            self.mark_judged(&credit_key, instinct_id, exposed_at);
            return Ok(GuidanceJudgement::AlreadySettled);
        }
        self.mark_judged(&credit_key, instinct_id, exposed_at);
        if let Some(settled) = &settled {
            settled.credited.borrow_mut().insert(instinct_id.to_owned());
        }
        // Never credited with this run's outcome: it took no part in it.
        self.drop_pending(&credit_key, instinct_id);

        let before = instinct.confidence;
        // Not a failure: the action was never tried, so only the posterior shifts.
        let updated = self.inner.scorer.apply_evidence(
            &instinct,
            Evidence {
                alpha_delta: 0.0,
                beta_delta: params.beta_delta,
            },
        );
        self.inner.storage.update_instinct(&updated)?;
        self.update_instinct_status(&updated)?;
        let mut rated = instinct;
        rated.confidence = before;
        self.record_credit_ledger_safe(
            &rated,
            CreditEntry {
                session_id: &params.session_id,
                success: false,
                verdict_score: params.beta_delta,
                source: CreditSource::Observed,
                confidence_after: updated.confidence,
                task_run_id: trimmed(params.task_run_id.as_deref()),
                exposed_at: Some(exposed_at),
                applied: Some(false),
                exposure_run_id: trimmed(params.exposure_run_id.as_deref()),
            },
        );
        Ok(GuidanceJudgement::Recorded)
    }

    /// An application somebody reported: the caller moved the confidence, this adds the row and
    /// the judgement.
    pub fn note_guidance_applied(&self, params: &GuidanceApplied) -> Result<GuidanceJudgement> {
        let instinct_id = sb_js::trim(&params.instinct_id);
        if instinct_id.is_empty() {
            return Ok(GuidanceJudgement::UnknownInstinct);
        }
        let Some(mut instinct) = self.inner.storage.get_instinct(instinct_id)? else {
            return Ok(GuidanceJudgement::UnknownInstinct);
        };
        let credit_key = run_credit_key(&params.session_id, params.task_run_id.as_deref());
        run_record(&mut self.inner.run_non_applied.borrow_mut(), &credit_key);
        let exposed_at = params.exposed_at.unwrap_or_else(date_now);
        if self.is_judged(&credit_key, instinct_id, exposed_at) {
            return Ok(GuidanceJudgement::Duplicate);
        }
        self.mark_judged(&credit_key, instinct_id, exposed_at);
        let settled = self.inner.settled_runs.borrow().get(&credit_key).cloned();
        if let Some(settled) = settled {
            settled.credited.borrow_mut().insert(instinct_id.to_owned());
        }
        // Judged once: the run's own settlement must not credit it a second time.
        self.drop_pending(&credit_key, instinct_id);

        instinct.confidence = params.confidence_before;
        self.record_credit_ledger_safe(
            &instinct,
            CreditEntry {
                session_id: &params.session_id,
                success: params.success,
                verdict_score: params.verdict_score,
                source: CreditSource::Observed,
                confidence_after: params.confidence_after,
                task_run_id: trimmed(params.task_run_id.as_deref()),
                exposed_at: Some(exposed_at),
                applied: Some(true),
                exposure_run_id: trimmed(params.exposure_run_id.as_deref()),
            },
        );
        Ok(GuidanceJudgement::Recorded)
    }

    fn is_judged(&self, credit_key: &str, instinct_id: &str, exposed_at: f64) -> bool {
        self.inner
            .run_non_applied
            .borrow()
            .get(credit_key)
            .and_then(|run| run.get(instinct_id))
            .is_some_and(|exposures| exposures.contains(&same_value_zero(exposed_at)))
    }

    fn mark_judged(&self, credit_key: &str, instinct_id: &str, exposed_at: f64) {
        let mut runs = self.inner.run_non_applied.borrow_mut();
        let Some(run) = runs.get_mut(credit_key) else {
            return;
        };
        if !run.contains_key(instinct_id) {
            run.insert(instinct_id.to_owned(), HashSet::new());
        }
        if let Some(exposures) = run.get_mut(instinct_id) {
            exposures.insert(same_value_zero(exposed_at));
        }
    }

    fn drop_pending(&self, credit_key: &str, instinct_id: &str) {
        if let Some(pending) = self
            .inner
            .run_pending_credits
            .borrow_mut()
            .get_mut(credit_key)
        {
            pending.remove(instinct_id);
        }
    }

    /// When this run was shown `instinct_id`: the earlier of what was recorded and the event's
    /// own time. The processing clock is consulted only for an event without a usable time.
    fn exposure_for(
        &self,
        session_id: &str,
        run_id: Option<&str>,
        instinct_id: &str,
        event_timestamp: f64,
    ) -> f64 {
        let from_event = if event_timestamp.is_finite() && event_timestamp > 0.0 {
            event_timestamp
        } else {
            date_now()
        };
        let recorded = self
            .inner
            .run_guidance_shown_at
            .borrow()
            .get(&run_credit_key(session_id, run_id))
            .and_then(|shown| shown.get(instinct_id).copied());
        match recorded {
            Some(recorded) if recorded < from_event => recorded,
            _ => from_event,
        }
    }

    /// Run teardown: settle this run's pending credit from its terminal verdict, then forget the
    /// run. Without a verdict the evidence observed in the run decides.
    pub fn clear_run_instinct_credits(
        &self,
        session_id: &str,
        terminal: Option<TerminalVerdict>,
        run_id: Option<&str>,
    ) -> Result<()> {
        // Behind this run's own queued events when a barrier is wired.
        let barrier = self.inner.settlement_barrier.borrow().clone();
        if let Some(barrier) = barrier {
            // A queue that cannot take the settlement must not swallow it: the run settles
            // either way.
            let settled_here = Rc::new(Cell::new(false));
            let settle = |settled_here: Option<Rc<Cell<bool>>>| {
                let pipeline = self.clone();
                let session = session_id.to_owned();
                let run = run_id.map(str::to_owned);
                Box::new(move || {
                    if let Some(flag) = settled_here {
                        flag.set(true);
                    }
                    Ok(pipeline.settle_and_forget_run(&session, terminal, run.as_deref())?)
                })
            };
            let label = format!(
                "terminal settlement for run {}",
                trimmed(run_id).unwrap_or(session_id)
            );
            let accepted = barrier(
                settle(None),
                SettlementOptions {
                    label,
                    on_abandoned: settle(Some(settled_here.clone())),
                },
            )
            .map_err(LearningPipelineError::Collaborator)?;
            if accepted != Some(false) || settled_here.get() {
                return Ok(());
            }
        }
        self.settle_and_forget_run(session_id, terminal, run_id)
    }

    fn settle_and_forget_run(
        &self,
        session_id: &str,
        terminal: Option<TerminalVerdict>,
        run_id: Option<&str>,
    ) -> Result<()> {
        self.settle_run_instinct_credits(session_id, terminal, run_id)?;
        let key = run_credit_key(session_id, run_id);
        self.inner.run_pending_credits.borrow_mut().remove(&key);
        // The run is over: what it was shown is no longer an open fact.
        self.inner.run_guidance_shown_at.borrow_mut().remove(&key);
        // The judgements too, but only under the chat's key, which the next run reuses. A
        // run-scoped key stays as the dedup for a straggler.
        if trimmed(run_id).is_none() {
            self.inner.run_non_applied.borrow_mut().remove(&key);
        }
        self.evict_session_pending_resolutions(session_id, run_id);
        Ok(())
    }

    /// Drops the unrepaired failures of this session (of this run when one is named), and says
    /// how many.
    pub fn evict_session_pending_resolutions(
        &self,
        session_id: &str,
        run_id: Option<&str>,
    ) -> usize {
        let run = trimmed(run_id);
        let matches = |key: &str| match run {
            Some(run) => key.starts_with(&format!("{}:", run_credit_key(session_id, Some(run)))),
            None => {
                key.starts_with(&format!("{session_id}:"))
                    || key.starts_with(&format!("{session_id}\u{0}"))
            }
        };
        let mut pending = self.inner.pending_resolutions.borrow_mut();
        let before = pending.len();
        pending.retain(|key, _| !matches(key));
        before - pending.len()
    }

    fn settle_run_instinct_credits(
        &self,
        session_id: &str,
        terminal: Option<TerminalVerdict>,
        run_id: Option<&str>,
    ) -> Result<()> {
        let credit_key = run_credit_key(session_id, run_id);
        let settled = terminal.map(|terminal| {
            let fallback = if terminal.success {
                self.inner.bayesian.verdict_clean_success
            } else {
                self.inner.bayesian.verdict_failure
            };
            (terminal.success, terminal.verdict_score.unwrap_or(fallback))
        });
        // The verdict is remembered before it is applied, pending credit or not: a late event
        // must be judged by this run's verdict.
        let run = run_id.map(sb_js::trim);
        let credited = match (run.filter(|r| !r.is_empty()), settled) {
            (Some(run), Some(settled)) => {
                self.remember_settled_run(&credit_key, session_id, run, settled)
            }
            _ => Rc::new(RefCell::new(HashSet::new())),
        };

        let pending: Vec<(String, Credit)> = self
            .inner
            .run_pending_credits
            .borrow()
            .get(&credit_key)
            .map(|p| p.iter().map(|(id, c)| (id.clone(), *c)).collect())
            .unwrap_or_default();
        for (instinct_id, observed) in pending {
            credited.borrow_mut().insert(instinct_id.clone());
            // Whether this was the run's own verdict or what the run showed is on the row.
            let (outcome, source) = match settled {
                Some(outcome) => (outcome, CreditSource::Terminal),
                None => (
                    (observed.success, observed.verdict_score),
                    CreditSource::Observed,
                ),
            };
            self.apply_instinct_credit(
                session_id,
                run,
                &instinct_id,
                outcome,
                source,
                Some(observed.exposed_at),
            )?;
        }
        Ok(())
    }

    /// Retains one run's terminal verdict for late events; the set it returns records which
    /// instincts the run has credited.
    fn remember_settled_run(
        &self,
        credit_key: &str,
        session_id: &str,
        run_id: &str,
        terminal: (bool, f64),
    ) -> Rc<RefCell<HashSet<String>>> {
        // A run settles once.
        if let Some(existing) = self.inner.settled_runs.borrow().get(credit_key) {
            return existing.credited.clone();
        }
        // What the run was shown and did not use is settled already, so a late event must find
        // it here.
        let credited: HashSet<String> = self
            .inner
            .run_non_applied
            .borrow()
            .get(credit_key)
            .map(|run| run.keys().cloned().collect())
            .unwrap_or_default();
        let credited = Rc::new(RefCell::new(credited));
        let mut settled = self.inner.settled_runs.borrow_mut();
        settled.insert(
            credit_key.to_owned(),
            SettledRun {
                session_id: session_id.to_owned(),
                run_id: run_id.to_owned(),
                terminal,
                credited: credited.clone(),
            },
        );
        while settled.len() > MAX_SETTLED_RUNS {
            settled.pop_front();
        }
        credited
    }

    /// Credits one instinct for one run's outcome.
    fn apply_instinct_credit(
        &self,
        session_id: &str,
        run_id: Option<&str>,
        instinct_id: &str,
        (success, verdict_score): (bool, f64),
        source: CreditSource,
        exposed_at: Option<f64>,
    ) -> Result<()> {
        let Some(instinct) = self.inner.storage.get_instinct(instinct_id)? else {
            return Ok(());
        };
        let entry = |confidence_after| CreditEntry {
            session_id,
            success,
            verdict_score,
            source,
            confidence_after,
            task_run_id: run_id,
            exposed_at,
            applied: None,
            exposure_run_id: None,
        };
        // Permanent instincts are frozen against confidence updates: the outcome feeds the
        // quarantine counter.
        if instinct.status == InstinctStatus::Permanent {
            self.record_permanent_evidence(&instinct, success)?;
            self.record_credit_ledger_safe(&instinct, entry(instinct.confidence));
            return Ok(());
        }
        let mut for_update = instinct.clone();
        if !success && instinct.cooling_started_at.is_some_and(truthy) {
            for_update.cooling_failures = Some(instinct.cooling_failures.unwrap_or(0.0) + 1.0);
        }
        let updated =
            self.inner
                .scorer
                .update_confidence(&for_update, success, Some(verdict_score));
        self.update_instinct_status(&updated)?;
        self.record_credit_ledger_safe(&instinct, entry(updated.confidence));
        Ok(())
    }

    /// Writes one settled credit into the audit ledger and closes its exposure. A ledger write
    /// never breaks a run's teardown.
    fn record_credit_ledger_safe(&self, instinct: &Instinct, entry: CreditEntry<'_>) {
        let task_run_id = entry.task_run_id.filter(|r| !r.is_empty());
        let _ = self
            .inner
            .storage
            .record_instinct_credit(&InstinctCreditRecord {
                instinct_id: instinct.id.as_str().to_owned(),
                session_id: entry.session_id.to_owned(),
                task_run_id: task_run_id.map(str::to_owned),
                success: entry.success,
                verdict_score: entry.verdict_score,
                source: entry.source,
                confidence_before: instinct.confidence,
                confidence_after: entry.confidence_after,
                status_at: instinct.status.as_str().to_owned(),
                timestamp: date_now(),
                exposed_at: entry.exposed_at,
                applied: entry.applied.unwrap_or(true),
            });
        // This exposure has now been judged, whichever way it went.
        let exposure_key = entry.exposure_run_id.or(task_run_id);
        let _ = self
            .inner
            .storage
            .mark_instinct_exposure_judged(&ExposureJudgement {
                instinct_id: instinct.id.as_str().to_owned(),
                session_id: entry.session_id.to_owned(),
                task_run_id: exposure_key.filter(|k| !k.is_empty()).map(str::to_owned),
                judged_as: if entry.applied == Some(false) {
                    JudgedAs::NotApplied
                } else {
                    JudgedAs::Credited
                },
                judged_at: None,
            });
    }

    /// The credit-bearing half of a tool event: which guidance the run was carrying. It runs at
    /// emit time and again when the queue reaches the event; the pending entry is the dedup.
    pub fn note_applied_instinct_credit(&self, event: &ToolResultEvent) -> Result<()> {
        let Some(ids) = &event.applied_instinct_ids else {
            return Ok(());
        };
        if ids.is_empty() {
            return Ok(());
        }
        let run_id = event.task_run_id.as_deref();
        let verdict = get_verdict_score(event.success, event.retry_count);

        for instinct_id in ids {
            let Some(instinct) = self.inner.storage.get_instinct(instinct_id)? else {
                continue;
            };
            // Only an instinct that governs this tool is credited.
            if !is_instinct_relevant_to_tool(&instinct, &event.tool_name) {
                continue;
            }
            // Keyed by the run, so the first sibling to finish cannot settle the other's credit.
            let credit_key = run_credit_key(&event.session_id, run_id);
            // Shown and demonstrably not used: carried is not applied.
            if self
                .inner
                .run_non_applied
                .borrow()
                .get(&credit_key)
                .is_some_and(|run| run.contains_key(instinct_id))
            {
                continue;
            }
            // The run has settled and its verdict is final.
            let settled = self.inner.settled_runs.borrow().get(&credit_key).cloned();
            if let Some(settled) = settled {
                let exposed_at =
                    self.exposure_for(&event.session_id, run_id, instinct_id, event.timestamp);
                self.settle_late_credit(&settled, instinct_id, exposed_at)?;
                continue;
            }
            let already = {
                let mut runs = self.inner.run_pending_credits.borrow_mut();
                if !runs.contains_key(&credit_key) {
                    runs.insert(credit_key.clone(), LinkedHashMap::new());
                }
                runs.get(&credit_key)
                    .and_then(|run| run.get(instinct_id).copied())
            };
            let credit = match already {
                None => Credit {
                    success: verdict.success,
                    verdict_score: verdict.verdict_score,
                    // The exposure comes from where the guidance was shown, never from when the
                    // queue reached this event.
                    exposed_at: self.exposure_for(
                        &event.session_id,
                        run_id,
                        instinct_id,
                        event.timestamp,
                    ),
                },
                // A later failure downgrades the observed evidence; the exposure stays.
                Some(already) if already.success && !verdict.success => Credit {
                    success: false,
                    verdict_score: verdict.verdict_score,
                    exposed_at: already.exposed_at,
                },
                Some(_) => continue,
            };
            if let Some(run) = self
                .inner
                .run_pending_credits
                .borrow_mut()
                .get_mut(&credit_key)
            {
                match run.get_mut(instinct_id) {
                    Some(slot) => *slot = credit,
                    None => {
                        run.insert(instinct_id.clone(), credit);
                    }
                }
            }
        }
        Ok(())
    }

    /// An event of a run that has settled: judged by that run's verdict, once.
    fn settle_late_credit(
        &self,
        settled: &SettledRun,
        instinct_id: &str,
        exposed_at: f64,
    ) -> Result<()> {
        if !settled.credited.borrow_mut().insert(instinct_id.to_owned()) {
            return Ok(());
        }
        self.apply_instinct_credit(
            &settled.session_id,
            Some(&settled.run_id),
            instinct_id,
            settled.terminal,
            CreditSource::Terminal,
            Some(exposed_at),
        )
    }
}

/// A number as `if (n)` takes it.
pub(super) fn truthy(n: f64) -> bool {
    n != 0.0 && !n.is_nan()
}

/// A number as a `Set` tells it apart.
fn same_value_zero(n: f64) -> u64 {
    if n == 0.0 {
        0
    } else if n.is_nan() {
        f64::NAN.to_bits()
    } else {
        n.to_bits()
    }
}

/// An instinct with no context conditions governs every tool; else one of them must name it.
pub(super) fn is_instinct_relevant_to_tool(instinct: &Instinct, tool_name: &str) -> bool {
    instinct.context_conditions.is_empty()
        || instinct.context_conditions.iter().any(|condition| {
            condition.r#type.as_str() == "tool_name" && crate::text::is(&condition.value, tool_name)
        })
}
