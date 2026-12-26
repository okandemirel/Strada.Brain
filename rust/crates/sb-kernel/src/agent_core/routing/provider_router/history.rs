//! The decisions, execution traces and phase outcomes of the router, each bounded.

use std::collections::VecDeque;

use sb_contracts::agent_core::routing::routing_types::{
    ExecutionTrace, PhaseOutcome, RoutingDecision,
};
use sb_providers::agents::providers::selection::model_verdicts::{
    note_model_outcome, note_model_trace,
};

use super::{MAX_DECISIONS, ProviderRouter};

/// The index `Array.prototype.slice` takes `n` for, in an array of `len`.
pub(super) fn slice_index(n: f64, len: usize) -> usize {
    let n = if n.is_nan() { 0.0 } else { n.trunc() };
    if n < 0.0 {
        (len as f64 + n).max(0.0) as usize
    } else {
        n.min(len as f64) as usize
    }
}

fn push_bounded<T>(buffer: &mut VecDeque<T>, item: T) {
    buffer.push_back(item);
    while buffer.len() > MAX_DECISIONS {
        buffer.pop_front();
    }
}

/// `relevant.slice(-n)`, which keeps everything when `n` is 0.
fn last_of<T: Clone>(buffer: &VecDeque<T>, n: f64, keep: impl Fn(&T) -> bool) -> Vec<T> {
    let relevant: Vec<&T> = buffer.iter().filter(|item| keep(item)).collect();
    let start = slice_index(-n, relevant.len());
    relevant.into_iter().skip(start).cloned().collect()
}

/// An empty identity key filters nothing.
fn filtering(identity_key: Option<&str>) -> Option<&str> {
    identity_key.filter(|key| !key.is_empty())
}

impl ProviderRouter {
    /// Public so that a choice made without scoring here (a hard pin, a fallback to the current
    /// worker) still appears in the history.
    pub fn record_decision(&self, decision: RoutingDecision) {
        push_bounded(&mut self.decisions.borrow_mut(), decision);
    }

    pub fn get_recent_decisions(&self, n: f64, identity_key: Option<&str>) -> Vec<RoutingDecision> {
        let wanted = filtering(identity_key);
        last_of(&self.decisions.borrow(), n, |decision| {
            wanted.is_none()
                || decision.shared == Some(true)
                || decision.identity_key.as_deref() == wanted
        })
    }

    /// What actually ran, not just what was routed.
    pub fn record_execution_trace(&self, trace: ExecutionTrace) {
        push_bounded(&mut self.execution_traces.borrow_mut(), trace.clone());
        note_model_trace(&trace);
    }

    pub fn get_recent_execution_traces(
        &self,
        n: f64,
        identity_key: Option<&str>,
    ) -> Vec<ExecutionTrace> {
        let wanted = filtering(identity_key);
        last_of(&self.execution_traces.borrow(), n, |trace| {
            wanted.is_none() || trace.identity_key.as_deref() == wanted
        })
    }

    pub fn record_phase_outcome(&self, outcome: PhaseOutcome) {
        push_bounded(&mut self.phase_outcomes.borrow_mut(), outcome.clone());
        // The outcome is folded into the per-model behavioral profiles.
        if let Some(profiles) = &self.dynamic_profiles {
            profiles.ingest(&outcome);
        }
        note_model_outcome(&outcome);
    }

    pub fn get_recent_phase_outcomes(
        &self,
        n: f64,
        identity_key: Option<&str>,
    ) -> Vec<PhaseOutcome> {
        let wanted = filtering(identity_key);
        last_of(&self.phase_outcomes.borrow(), n, |outcome| {
            wanted.is_none() || outcome.identity_key.as_deref() == wanted
        })
    }
}
