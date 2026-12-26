//! The words of a routing decision.

use sb_js::number::{number_to_string, to_fixed};

use super::scoring::{Scoring, get_workload};
use super::signals::get_provider_trajectory_signal;
use super::{AvailableProvider, ProviderRouter, SnapshotMemo};

fn fixed(value: f64) -> String {
    // Two digits are in range for `toFixed`.
    to_fixed(value, 2).unwrap_or_default()
}

impl ProviderRouter {
    pub(super) fn build_reason(
        &self,
        entry: &AvailableProvider,
        scoring: &Scoring<'_>,
        memo: &mut SnapshotMemo,
    ) -> String {
        let Scoring {
            weights,
            task,
            phase,
            identity_key,
            signals,
        } = *scoring;
        let snapshot = self.get_snapshot(entry, memo);
        let parts: Vec<&str> = [
            (weights.cost_weight > 0.3, "cost-effective"),
            (weights.capability_weight > 0.3, "high-capability"),
            (weights.speed_weight > 0.15, "fast"),
            (weights.diversity_weight > 0.2, "diverse"),
        ]
        .into_iter()
        .filter_map(|(said, part)| said.then_some(part))
        .collect();
        let qualifier = if parts.is_empty() {
            "balanced".to_owned()
        } else {
            parts.join("+")
        };

        let workload = get_workload(task.r#type);
        let top: Vec<&str> = snapshot
            .feature_tags
            .iter()
            .take(2)
            .map(String::as_str)
            .collect();
        let top = top.join(", ");
        let phase_score = self.get_provider_phase_score(&entry.name, phase, identity_key);
        let phase_note = phase_score.map_or_else(String::new, |found| {
            format!(
                "; phase score {} from {} runtime outcomes (verifier {}, rollback {})",
                fixed(found.score),
                number_to_string(found.sample_size),
                fixed(found.verifier_clean_rate),
                fixed(found.rollback_rate)
            )
        });
        let replay_note = get_provider_trajectory_signal(&entry.name, phase, signals).map_or_else(
            String::new,
            |signal| {
                let same_world = if signal.same_world_matches > 0.0 {
                    format!(
                        " ({} same-world)",
                        number_to_string(signal.same_world_matches)
                    )
                } else {
                    String::new()
                };
                let verdict = if signal.verdict_sample_size > 0.0 {
                    format!(", verdict {}", fixed(signal.verdict_score))
                } else {
                    String::new()
                };
                format!(
                    "; replay score {} from {} persisted trajectories{same_world}{verdict}",
                    fixed(signal.score),
                    number_to_string(signal.sample_size)
                )
            },
        );
        let via = if top.is_empty() {
            String::new()
        } else {
            format!(" via {top}")
        };
        format!(
            "{qualifier} choice for {} ({}); {} fit {}{via}{phase_note}{replay_note}",
            task.r#type,
            task.complexity,
            workload.as_str(),
            fixed(snapshot.workload_score(workload))
        )
    }
}
