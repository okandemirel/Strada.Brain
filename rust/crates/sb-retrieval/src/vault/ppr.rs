//! `vault/ppr.ts`: personalised PageRank over an edge list.

use hashlink::{LinkedHashMap, LinkedHashSet};
use sb_contracts::vault::vault_interface::VaultEdge;

/// `PprOptions`; what is absent takes the default.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PprOptions {
    /// Teleport probability.
    pub damping: Option<f64>,
    pub iterations: Option<f64>,
    pub epsilon: Option<f64>,
}

/// The stationary probability of each symbol, personalised by `seeds`, in the order the edges
/// first name the symbols. Dangling mass goes back to the seeds. Empty when no seed is a node.
pub fn run_ppr(edges: &[VaultEdge], seeds: &[String], opts: PprOptions) -> Vec<(String, f64)> {
    let damping = opts.damping.unwrap_or(0.15);
    let iterations = opts.iterations.unwrap_or(10.0);
    let epsilon = opts.epsilon.unwrap_or(1e-6);

    let mut nodes: LinkedHashSet<&str> = LinkedHashSet::new();
    let mut outgoing: LinkedHashMap<&str, Vec<&str>> = LinkedHashMap::new();
    for e in edges {
        for node in [e.from_symbol.as_str(), e.to_symbol.as_str()] {
            if !nodes.contains(node) {
                nodes.insert(node);
            }
        }
        outgoing
            .entry(e.from_symbol.as_str())
            .or_insert_with(Vec::new)
            .push(e.to_symbol.as_str());
    }
    let valid: Vec<&str> = seeds
        .iter()
        .map(String::as_str)
        .filter(|s| nodes.contains(s))
        .collect();
    if valid.is_empty() {
        return Vec::new();
    }

    let names: Vec<&str> = nodes.iter().copied().collect();
    let index: std::collections::HashMap<&str, usize> =
        names.iter().enumerate().map(|(i, n)| (*n, i)).collect();
    let outs: Vec<Vec<usize>> = names
        .iter()
        .map(|n| {
            let targets = outgoing.get(n).map_or(&[][..], Vec::as_slice);
            targets
                .iter()
                .filter_map(|t| index.get(t).copied())
                .collect()
        })
        .collect();
    // A seed named twice is in the list twice and takes one share of it.
    let share_of_one = 1.0 / valid.len() as f64;
    let teleport: Vec<f64> = names
        .iter()
        .map(|n| {
            if valid.contains(n) {
                share_of_one
            } else {
                0.0
            }
        })
        .collect();

    let mut rank = teleport.clone();
    let mut iter = 0.0;
    while iter < iterations {
        iter += 1.0;
        let mut walk = vec![0.0; names.len()];
        let mut dangling = 0.0;
        for (r, targets) in rank.iter().zip(&outs) {
            if targets.is_empty() {
                dangling += r;
                continue;
            }
            let share = r / targets.len() as f64;
            for u in targets {
                if let Some(mass) = walk.get_mut(*u) {
                    *mass += share;
                }
            }
        }
        // r'(v) = d * s(v) + (1 - d) * (walk(v) + dangling * s(v))
        let mut next = Vec::with_capacity(names.len());
        let mut diff = 0.0;
        for ((seed, mass), old) in teleport.iter().zip(&walk).zip(&rank) {
            let value = damping * seed + (1.0 - damping) * (mass + dangling * seed);
            diff += (value - old).abs();
            next.push(value);
        }
        rank = next;
        if diff < epsilon {
            break;
        }
    }
    names.iter().map(|n| (*n).to_owned()).zip(rank).collect()
}
