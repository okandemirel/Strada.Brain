//! `supervisor/provider-assigner.ts`: available providers scored against capability profiles,
//! the best fit assigned to each node, with a diversity cap and dependency affinity.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_goals::supervisor::supervisor_types::{
    CapabilityProfile, CapabilityTag, Preference, ProviderScore, ScoreBreakdown, TaggedGoalNode,
};
use sb_js::number::js_max;
use sb_js::sort_by;
use sb_providers::agent_core::routing::free_seats_first::{FreeSeatsFirst, Seat};
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_identity::canonicalize_provider_name;

use crate::supervisor::node_model_choice::{NodeChoice, NodeRun};

/// A provider's capabilities.
#[derive(Clone, Debug, PartialEq)]
pub struct ProviderDescriptor {
    pub name: String,
    pub model: String,
    /// 0 to 1 per capability.
    pub scores: Vec<(CapabilityTag, f64)>,
}

impl ProviderDescriptor {
    /// `scores[tag]`: `NaN` where the record has no entry, as `undefined` in arithmetic.
    fn score(&self, tag: CapabilityTag) -> f64 {
        self.scores
            .iter()
            .find(|(have, _)| *have == tag)
            .map_or(f64::NAN, |(_, score)| *score)
    }
}

fn preference_tag(preference: Preference) -> CapabilityTag {
    match preference {
        Preference::Speed => CapabilityTag::Speed,
        Preference::Cost => CapabilityTag::Cost,
        Preference::Quality => CapabilityTag::Quality,
    }
}

const CAPABILITY_WEIGHT: f64 = 0.5;
const PREFERENCE_WEIGHT: f64 = 0.4;
const HISTORY_WEIGHT: f64 = 0.1;
const DEFAULT_HISTORY_SCORE: f64 = 0.5;
pub const DEFAULT_DIVERSITY_CAP: f64 = 0.6;
/// 10% score difference for dependency affinity.
const AFFINITY_THRESHOLD: f64 = 0.1;

/// Whether a provider can be given work right now. Asked at assignment time: the descriptors
/// are built once, and a provider may run out of quota an hour into a run.
pub type Liveness = Rc<dyn Fn(&str) -> bool>;

/// Liveness from the health registry. With no registry there is no evidence of a dead
/// provider.
pub fn registry_liveness(registry: Option<ProviderHealthRegistry>) -> Liveness {
    Rc::new(move |name| registry.as_ref().is_none_or(|r| r.is_available(name)))
}

fn canonical(name: &str) -> String {
    canonicalize_provider_name(Some(name)).unwrap_or_else(|| name.to_owned())
}

pub struct ProviderAssigner {
    providers: Vec<ProviderDescriptor>,
    history: RefCell<HashMap<String, HashMap<&'static str, f64>>>,
    free_seats: FreeSeatsFirst,
    is_live: Liveness,
    /// Model selection's say on each node's pick.
    choose: Option<NodeChoice>,
}

impl ProviderAssigner {
    pub fn new(
        providers: Vec<ProviderDescriptor>,
        is_live: Liveness,
        choose: Option<NodeChoice>,
    ) -> Self {
        Self {
            providers: providers
                .into_iter()
                .map(|p| ProviderDescriptor {
                    name: canonical(&p.name),
                    ..p
                })
                .collect(),
            history: RefCell::default(),
            free_seats: FreeSeatsFirst::new("supervisor"),
            is_live,
            choose,
        }
    }

    /// The score of a provider against a profile; -1 when a hard filter eliminates it.
    pub fn score_provider(
        &self,
        provider: &ProviderDescriptor,
        profile: &CapabilityProfile,
    ) -> f64 {
        if profile
            .primary
            .iter()
            .any(|&tag| provider.score(tag) == 0.0)
        {
            return -1.0;
        }
        let cap = if profile.primary.is_empty() {
            0.0
        } else {
            (profile
                .primary
                .iter()
                .fold(0.0, |sum, &tag| sum + provider.score(tag))
                / profile.primary.len() as f64)
                * CAPABILITY_WEIGHT
        };
        let preference = provider.score(preference_tag(profile.preference)) * PREFERENCE_WEIGHT;
        let history = self.success_rate(&provider.name, &profile.primary) * HISTORY_WEIGHT;
        cap + preference + history
    }

    /// Assigns providers to all nodes; `diversity_cap` limits the fraction of nodes any one
    /// provider receives. Without `run` no other model is chosen for them.
    pub fn assign_nodes(
        &self,
        nodes: &[TaggedGoalNode],
        diversity_cap: f64,
        run: Option<&NodeRun>,
    ) -> Result<Vec<TaggedGoalNode>, AppError> {
        if nodes.is_empty() {
            return Ok(Vec::new());
        }
        let rankings: Vec<(&TaggedGoalNode, Vec<ProviderScore>)> = nodes
            .iter()
            .map(|node| (node, self.ranked_providers(node)))
            .collect();

        // Diversity is a preference: one healthy provider means no cap.
        let distinct: HashSet<&str> = rankings
            .iter()
            .flat_map(|(_, ranked)| ranked.iter().map(|r| r.provider_name.as_str()))
            .collect();
        let max_per_provider = if distinct.len() <= 1 {
            nodes.len() as f64
        } else {
            js_max(1.0, (nodes.len() as f64 * diversity_cap).ceil())
        };

        let mut counts: HashMap<String, f64> = HashMap::new();
        let dependencies: HashMap<&str, &[String]> = nodes
            .iter()
            .filter(|n| !n.depends_on.is_empty())
            .map(|n| (n.id.as_str(), n.depends_on.as_slice()))
            .collect();
        let mut results: Vec<TaggedGoalNode> = Vec::new();
        let mut assigned_by_id: HashMap<String, Option<String>> = HashMap::new();

        for (node, ranked) in &rankings {
            let take =
                |chosen: Option<&ProviderScore>,
                 results: &mut Vec<TaggedGoalNode>,
                 assigned_by_id: &mut HashMap<String, Option<String>>| {
                    let mut out = (*node).clone();
                    if let Some(chosen) = chosen {
                        out.assigned_provider = Some(chosen.provider_name.clone());
                        out.assigned_model = Some(chosen.model.clone());
                    }
                    assigned_by_id.insert(out.id.clone(), out.assigned_provider.clone());
                    results.push(out);
                };
            if ranked.is_empty() {
                take(None, &mut results, &mut assigned_by_id);
                continue;
            }
            let count_of = |counts: &HashMap<String, f64>, name: &str| {
                counts.get(name).copied().unwrap_or(0.0)
            };
            // The provider of the first dependency already assigned.
            let affinity: Option<String> = dependencies.get(node.id.as_str()).and_then(|deps| {
                deps.iter().find_map(|dep| {
                    assigned_by_id
                        .get(dep)
                        .cloned()
                        .flatten()
                        .filter(|p| !p.is_empty())
                })
            });
            let mut assigned = false;
            for candidate in ranked {
                let current = count_of(&counts, &candidate.provider_name);
                if current >= max_per_provider {
                    continue;
                }
                // Prefer a dependency's provider when its score is close.
                if let Some(affinity) = &affinity
                    && *affinity != candidate.provider_name
                    && ranked.len() > 1
                    && let Some(near) = ranked.iter().find(|r| &r.provider_name == affinity)
                    && candidate.score - near.score <= candidate.score * AFFINITY_THRESHOLD
                {
                    let near_count = count_of(&counts, affinity);
                    if near_count < max_per_provider {
                        take(Some(near), &mut results, &mut assigned_by_id);
                        counts.insert(affinity.clone(), near_count + 1.0);
                        assigned = true;
                        break;
                    }
                }
                take(Some(candidate), &mut results, &mut assigned_by_id);
                counts.insert(candidate.provider_name.clone(), current + 1.0);
                assigned = true;
                break;
            }
            // All providers at cap: fall back to the best available.
            if !assigned && let Some(best) = ranked.first() {
                take(Some(best), &mut results, &mut assigned_by_id);
                *counts.entry(best.provider_name.clone()).or_insert(0.0) += 1.0;
            }
        }

        match (run, &self.choose) {
            (Some(run), Some(choose)) => results.into_iter().map(|n| choose(n, run)).collect(),
            _ => Ok(results),
        }
    }

    /// Provider alternatives for a node, best first; unhealthy and eliminated ones excluded.
    pub fn ranked_providers(&self, node: &TaggedGoalNode) -> Vec<ProviderScore> {
        let profile = &node.capability_profile;
        let mut scored: Vec<ProviderScore> = Vec::new();
        for provider in self.healthy_providers() {
            let score = self.score_provider(provider, profile);
            if score < 0.0 {
                continue;
            }
            let capability_score = if profile.primary.is_empty() {
                0.0
            } else {
                profile
                    .primary
                    .iter()
                    .fold(0.0, |sum, &tag| sum + provider.score(tag))
                    / profile.primary.len() as f64
            };
            scored.push(ProviderScore {
                provider_name: provider.name.clone(),
                model: provider.model.clone(),
                score,
                breakdown: ScoreBreakdown {
                    capability_score,
                    preference_score: provider.score(preference_tag(profile.preference)),
                    history_score: self.success_rate(&provider.name, &profile.primary),
                },
            });
        }
        sort_by(&mut scored, |a, b| b.score - a.score);
        scored
    }

    /// Records a success or failure of a provider on capability tags, for the history bonus.
    pub fn record_outcome(&self, provider_name: &str, tags: &[CapabilityTag], success: bool) {
        let mut history = self.history.borrow_mut();
        let of_provider = history.entry(canonical(provider_name)).or_default();
        for tag in tags {
            let current = of_provider
                .get(tag.as_str())
                .copied()
                .unwrap_or(DEFAULT_HISTORY_SCORE);
            // Exponential moving average.
            let update = if success { 1.0 } else { 0.0 };
            let alpha = 0.3;
            of_provider.insert(tag.as_str(), current * (1.0 - alpha) + update * alpha);
        }
    }

    /// Providers live right now, and of those only the free seats while one is live.
    fn healthy_providers(&self) -> Vec<&ProviderDescriptor> {
        let live: Vec<&ProviderDescriptor> = self
            .providers
            .iter()
            .filter(|p| (self.is_live)(&p.name))
            .collect();
        let all: Vec<&ProviderDescriptor> = self.providers.iter().collect();
        let split = self.free_seats.split(&all, &live, |p| Seat {
            name: p.name.clone(),
            model: Some(p.model.clone()),
        });
        split
            .chosen
            .into_iter()
            .filter_map(|i| live.get(i).copied())
            .collect()
    }

    fn success_rate(&self, provider_name: &str, tags: &[CapabilityTag]) -> f64 {
        let history = self.history.borrow();
        let Some(of_provider) = history.get(&canonical(provider_name)) else {
            return DEFAULT_HISTORY_SCORE;
        };
        if tags.is_empty() {
            return DEFAULT_HISTORY_SCORE;
        }
        let rates: Vec<f64> = tags
            .iter()
            .filter_map(|tag| of_provider.get(tag.as_str()).copied())
            .collect();
        if rates.is_empty() {
            DEFAULT_HISTORY_SCORE
        } else {
            rates.iter().fold(0.0, |sum, r| sum + r) / rates.len() as f64
        }
    }
}
