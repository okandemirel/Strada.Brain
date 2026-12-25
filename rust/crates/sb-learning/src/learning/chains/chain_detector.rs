//! `learning/chains/chain-detector.ts`: recurring contiguous tool sequences in stored
//! trajectories.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::learning::chains::chain_types::{
    CandidateChain, ToolChainConfig, compute_success_rate, is_contiguous_subsequence,
};
use sb_js::JsString;

use super::storage::ChainStorage;
use super::support::js_min;
use crate::host::date_now;
use crate::learning::storage::learning_storage::TrajectoryQuery;

/// What `ChainManager` asks of the detector.
pub trait Detect {
    fn detect(&self) -> Result<Vec<CandidateChain>, AppError>;
}

pub struct ChainDetector {
    learning_storage: Rc<dyn ChainStorage>,
    config: ToolChainConfig,
}

impl ChainDetector {
    pub fn new(learning_storage: Rc<dyn ChainStorage>, config: ToolChainConfig) -> Self {
        Self {
            learning_storage,
            config,
        }
    }

    /// The candidates meeting `minOccurrences` and `successRateThreshold`, longest match first
    /// by occurrences.
    pub fn detect(&self) -> Result<Vec<CandidateChain>, AppError> {
        let since = date_now() - self.config.max_age_days * 24.0 * 60.0 * 60.0 * 1000.0;
        let trajectories = self.learning_storage.get_trajectories(&TrajectoryQuery {
            since: Some(since),
            limit: Some(500.0),
        })?;

        let mut candidates: Vec<CandidateChain> = Vec::new();
        let mut by_key: HashMap<String, usize> = HashMap::new();

        for trajectory in &trajectories {
            let tool_names: Vec<&str> = trajectory
                .steps
                .iter()
                .map(|s| s.tool_name.as_str())
                .collect();
            let count = tool_names.len() as f64;
            if count < self.config.min_chain_length {
                continue;
            }
            let mut seen = HashSet::new();
            let mut len = self.config.min_chain_length;
            while len <= js_min(self.config.max_chain_length, count) {
                let mut start = 0.0;
                while start <= count - len {
                    let range = slice_range(start, start + len, tool_names.len());
                    let subseq: Vec<String> = tool_names
                        .get(range.clone())
                        .unwrap_or_default()
                        .iter()
                        .map(|&n| n.to_owned())
                        .collect();
                    start += 1.0;
                    let key = subseq.join(",");
                    if !seen.insert(key.clone()) {
                        continue;
                    }
                    let at = *by_key.entry(key.clone()).or_insert_with(|| {
                        candidates.push(CandidateChain {
                            tool_names: subseq,
                            occurrences: 0.0,
                            success_count: 0.0,
                            sample_steps: Vec::new(),
                            key,
                        });
                        candidates.len() - 1
                    });
                    let Some(candidate) = candidates.get_mut(at) else {
                        continue;
                    };
                    candidate.occurrences += 1.0;
                    if trajectory.outcome.success {
                        candidate.success_count += 1.0;
                    }
                    // Up to 3 sample step arrays, for the LLM's context.
                    if candidate.sample_steps.len() < 3 {
                        candidate
                            .sample_steps
                            .push(trajectory.steps.get(range).unwrap_or_default().to_vec());
                    }
                }
                len += 1.0;
            }
        }

        let results: Vec<CandidateChain> = candidates
            .into_iter()
            .filter(|c| {
                c.occurrences >= self.config.min_occurrences
                    && compute_success_rate(c.occurrences, c.success_count)
                        >= self.config.success_rate_threshold
            })
            .collect();
        let mut results = self.remove_subsumed_chains(results);
        results.sort_by(|a, b| b.occurrences.total_cmp(&a.occurrences));
        Ok(results)
    }

    /// Without the chains that a longer one with at least as many occurrences contains.
    fn remove_subsumed_chains(&self, chains: Vec<CandidateChain>) -> Vec<CandidateChain> {
        let names: Vec<Vec<JsString>> = chains
            .iter()
            .map(|c| c.tool_names.iter().map(|n| n.as_str().into()).collect())
            .collect();
        let keep: Vec<bool> = chains
            .iter()
            .zip(&names)
            .map(|(chain, own)| {
                chain.tool_names.len() as f64 == self.config.max_chain_length
                    || !chains.iter().zip(&names).any(|(longer, other)| {
                        longer.tool_names.len() > chain.tool_names.len()
                            && longer.occurrences >= chain.occurrences
                            && is_contiguous_subsequence(own, other)
                    })
            })
            .collect();
        chains
            .into_iter()
            .zip(keep)
            .filter_map(|(chain, keep)| keep.then_some(chain))
            .collect()
    }
}

impl Detect for ChainDetector {
    fn detect(&self) -> Result<Vec<CandidateChain>, AppError> {
        ChainDetector::detect(self)
    }
}

/// The indices `slice(start, end)` takes of `len` items, for the ends the loops above give.
fn slice_range(start: f64, end: f64, len: usize) -> std::ops::Range<usize> {
    let at = |v: f64| {
        let v = v.trunc();
        if v < 0.0 {
            (len as f64 + v).max(0.0) as usize
        } else {
            v.min(len as f64) as usize
        }
    };
    let start = at(start);
    start..at(end).max(start)
}
