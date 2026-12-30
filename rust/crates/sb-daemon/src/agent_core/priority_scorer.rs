//! `agent-core/priority-scorer.ts`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use sb_js::JsString;
use sb_rt::{date_now, start};

use super::agent_core_types::InstinctRetrieverRef;
use super::observation_types::{AgentObservation, ObservationSource};

const RECENT_ACTION_WINDOW_MS: f64 = 300_000.0;

/// The importance a source adds.
fn source_severity(source: ObservationSource) -> f64 {
    match source {
        ObservationSource::Build => 10.0,
        ObservationSource::Test => 8.0,
        ObservationSource::TaskOutcome | ObservationSource::User => 5.0,
        _ => 0.0,
    }
}

fn hash_of(observation: &AgentObservation) -> JsString {
    let mut hash = JsString::from(format!("{}:", observation.source.as_str()));
    hash.push(&observation.summary.slice(0, Some(60)));
    hash
}

fn prune(recent: &mut HashMap<JsString, f64>, now: f64) {
    recent.retain(|_, ts| now - *ts <= RECENT_ACTION_WINDOW_MS);
}

#[derive(Default)]
struct Inner {
    recent_actions: RefCell<HashMap<JsString, f64>>,
    instinct_retriever: Option<Rc<dyn InstinctRetrieverRef>>,
}

/// `PriorityScorer`. Clones share the record of what was acted on.
#[derive(Clone, Default)]
pub struct PriorityScorer(Rc<Inner>);

impl PriorityScorer {
    pub fn new(instinct_retriever: Option<Rc<dyn InstinctRetrieverRef>>) -> Self {
        Self(Rc::new(Inner {
            recent_actions: RefCell::default(),
            instinct_retriever,
        }))
    }

    /// Instinct matches, source severity, recency penalty and actionability; highest first.
    pub fn score_all(
        &self,
        observations: Vec<AgentObservation>,
    ) -> impl Future<Output = Vec<AgentObservation>> + 'static {
        let this = self.0.clone();
        async move {
            let mut scored = Vec::with_capacity(observations.len());
            let now = date_now();
            prune(&mut this.recent_actions.borrow_mut(), now);

            for observation in observations {
                let mut priority = observation.priority;

                if let Some(retriever) = &this.instinct_retriever {
                    let found =
                        start(retriever.get_insights_for_task(observation.summary.clone())).await;
                    if let Ok(result) = found {
                        priority += match result.insights.len() {
                            0 => 0.0,
                            1 => 8.0,
                            2 => 12.0,
                            _ => 15.0,
                        };
                    }
                }

                priority += source_severity(observation.source);

                let last_acted = this
                    .recent_actions
                    .borrow()
                    .get(&hash_of(&observation))
                    .copied();
                if let Some(last) = last_acted.filter(|ts| *ts != 0.0) {
                    let elapsed = now - last;
                    if elapsed < 60_000.0 {
                        priority -= 30.0;
                    } else if elapsed < 180_000.0 {
                        priority -= 20.0;
                    } else if elapsed < RECENT_ACTION_WINDOW_MS {
                        priority -= 10.0;
                    }
                }

                if observation.actionable && priority > 50.0 {
                    priority += 5.0;
                }

                // `Math.min(100, Math.max(0, priority))`, which keeps a NaN.
                let priority = if priority.is_nan() {
                    priority
                } else {
                    priority.clamp(0.0, 100.0)
                };
                scored.push(AgentObservation {
                    priority,
                    ..observation
                });
            }

            sb_js::sort_by(&mut scored, |a, b| b.priority - a.priority);
            scored
        }
    }

    /// Remembers that an observation was acted on.
    pub fn record_action(&self, observation: &AgentObservation) {
        let mut recent = self.0.recent_actions.borrow_mut();
        recent.insert(hash_of(observation), date_now());
        prune(&mut recent, date_now());
    }
}
