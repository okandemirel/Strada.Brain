//! `learning/learning-metrics.ts`: runtime counters of the learning system, one set per
//! process (the thread that owns the logic), gone at restart.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use sb_js::JsString;

use crate::host::date_now;

const MAX_DISAGREEMENTS: usize = 50;

#[derive(Clone, Debug, PartialEq)]
pub struct Disagreement {
    pub timestamp: f64,
    pub strategy: JsString,
    pub reasoning: JsString,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReflectionStats {
    pub total_done: f64,
    pub total_overrides: f64,
    pub override_rate: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConsensusStats {
    pub total_verifications: f64,
    pub agreement_rate: f64,
    pub disagreements: Vec<Disagreement>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OutcomeStats {
    pub total_tracked: f64,
    pub success_rate: f64,
    pub instincts_updated: f64,
}

#[derive(Default)]
struct Counts {
    reflection_done: f64,
    reflection_override: f64,
    consensus_verify: f64,
    consensus_agree: f64,
    consensus_disagreements: VecDeque<Disagreement>,
    outcome_tracked: f64,
    outcome_success: f64,
    instincts_updated_by_outcome: f64,
}

fn rate(part: f64, whole: f64) -> f64 {
    if whole > 0.0 { part / whole } else { 0.0 }
}

#[derive(Default)]
pub struct LearningMetrics {
    counts: RefCell<Counts>,
}

thread_local! {
    static INSTANCE: RefCell<Option<Rc<LearningMetrics>>> = const { RefCell::new(None) };
}

impl LearningMetrics {
    pub fn get_instance() -> Rc<LearningMetrics> {
        INSTANCE.with_borrow_mut(|instance| Rc::clone(instance.get_or_insert_default()))
    }

    /// The next [`LearningMetrics::get_instance`] starts from nothing.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn reset() {
        INSTANCE.with_borrow_mut(|instance| *instance = None);
    }

    pub fn record_reflection_done(&self) {
        self.counts.borrow_mut().reflection_done += 1.0;
    }

    pub fn record_reflection_override(&self) {
        self.counts.borrow_mut().reflection_override += 1.0;
    }

    pub fn record_consensus_result(&self, agreed: bool, strategy: JsString, reasoning: JsString) {
        let mut counts = self.counts.borrow_mut();
        counts.consensus_verify += 1.0;
        if agreed {
            counts.consensus_agree += 1.0;
        } else {
            counts.consensus_disagreements.push_back(Disagreement {
                timestamp: date_now(),
                strategy,
                reasoning,
            });
            if counts.consensus_disagreements.len() > MAX_DISAGREEMENTS {
                counts.consensus_disagreements.pop_front();
            }
        }
    }

    pub fn record_outcome(&self, success: bool, instinct_count: f64) {
        let mut counts = self.counts.borrow_mut();
        counts.outcome_tracked += 1.0;
        if success {
            counts.outcome_success += 1.0;
        }
        counts.instincts_updated_by_outcome += instinct_count;
    }

    pub fn get_reflection_stats(&self) -> ReflectionStats {
        let counts = self.counts.borrow();
        ReflectionStats {
            total_done: counts.reflection_done,
            total_overrides: counts.reflection_override,
            override_rate: rate(counts.reflection_override, counts.reflection_done),
        }
    }

    pub fn get_consensus_stats(&self) -> ConsensusStats {
        let counts = self.counts.borrow();
        ConsensusStats {
            total_verifications: counts.consensus_verify,
            agreement_rate: rate(counts.consensus_agree, counts.consensus_verify),
            disagreements: counts.consensus_disagreements.iter().cloned().collect(),
        }
    }

    pub fn get_outcome_stats(&self) -> OutcomeStats {
        let counts = self.counts.borrow();
        OutcomeStats {
            total_tracked: counts.outcome_tracked,
            success_rate: rate(counts.outcome_success, counts.outcome_tracked),
            instincts_updated: counts.instincts_updated_by_outcome,
        }
    }
}
