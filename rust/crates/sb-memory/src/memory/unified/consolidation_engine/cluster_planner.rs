//! Finding clusters of similar entries.

use std::collections::HashSet;
use std::rc::Rc;

use sb_contracts::memory::unified::unified_memory_interface::{
    HISTOGRAM_PROVENANCE, MemoryTier, UnifiedMemoryEntry,
};
use sb_js::json::{self, Value};
use sb_rt::start;

use super::ownership::has_semantic_vector;
use super::{ConsolidationError, MemoryConsolidationEngine, OwnedRow, ownership_key};
use crate::memory::unified::agentdb_sqlite::{blob_of, buffer_to_embedding};
use crate::memory::unified::agentdb_vector::is_hash_based_embedding;
use crate::memory::unified::consolidation_types::{HistogramMerge, MemoryCluster};

/// All memory tiers in processing order.
pub(super) const ALL_TIERS: [MemoryTier; 3] = [
    MemoryTier::Working,
    MemoryTier::Ephemeral,
    MemoryTier::Persistent,
];

/// A value as `Math.max` and `>=` read it.
fn numeric(value: &Value) -> f64 {
    match value {
        Value::Number(n) => *n,
        Value::String(s) => sb_js::number::to_number(&s.to_string_lossy()),
        Value::Bool(b) => f64::from(u8::from(*b)),
        _ => f64::NAN,
    }
}

impl MemoryConsolidationEngine {
    fn is_exempt(&self, entry: &UnifiedMemoryEntry) -> bool {
        entry
            .state
            .domain
            .as_ref()
            .is_some_and(|domain| self.exempt_domains.contains(domain))
    }

    /// The consolidation depth of an entry (0 if never consolidated).
    pub(super) fn get_depth(entry: &UnifiedMemoryEntry) -> f64 {
        let depth = entry
            .base
            .metadata
            .get("consolidation")
            .and_then(Value::as_object)
            .and_then(|meta| meta.get("depth"));
        match depth {
            None | Some(Value::Null | Value::Undefined) => 0.0,
            Some(value) => numeric(value),
        }
    }

    fn consolidated_ids(&self) -> Result<HashSet<String>, ConsolidationError> {
        let rows = self.db.with(&self.handle, |c| {
            sb_sqlite::all(
                c,
                "SELECT id FROM memories WHERE consolidated_into IS NOT NULL",
                &[],
            )
        })?;
        Ok(rows
            .iter()
            .filter_map(|r| r.get("id")?.as_str().map(|s| s.to_string_lossy()))
            .collect())
    }

    /// Clusters of one tier, by kNN search from each eligible entry.
    pub async fn find_clusters(
        self: Rc<Self>,
        tier: MemoryTier,
    ) -> Result<Vec<MemoryCluster>, ConsolidationError> {
        let now = sb_rt::date_now();
        let mut visited: HashSet<String> = HashSet::new();
        let mut clusters = Vec::new();

        // Read at once, so that no entry needs its own query.
        let consolidated = self.consolidated_ids()?;

        let too_young_or_deep = |entry: &UnifiedMemoryEntry| {
            Self::get_depth(entry) >= self.config.max_depth
                || now - entry.base.created_at < self.config.min_age_ms
        };

        let eligible: Vec<_> = self
            .entries
            .borrow()
            .values()
            .into_iter()
            .filter(|entry| {
                let e = entry.borrow();
                e.state.tier == tier
                    && !self.is_exempt(&e)
                    && !too_young_or_deep(&e)
                    && !consolidated.contains(&e.base.id)
                    && has_semantic_vector(e.state.embedding_provenance.as_deref())
            })
            .collect();

        for entry in eligible {
            let (id, embedding) = {
                let e = entry.borrow();
                (e.base.id.clone(), e.base.embedding.clone())
            };
            if visited.contains(&id) {
                continue;
            }
            let Some(embedding) = embedding.filter(|v| !v.is_empty()) else {
                continue;
            };

            let neighbors = start(self.hnsw.search(&embedding, self.config.batch_size)).await?;

            // A cluster covers one owner: another owner's neighbour is skipped, not visited.
            let seed_ownership = ownership_key(&OwnedRow::from(&*entry.borrow()));
            let seed_provenance = entry.borrow().state.embedding_provenance.clone();

            let mut members = vec![id.clone()];
            let mut total_similarity = 0.0;
            let mut score_count = 0.0;

            for neighbor in neighbors {
                if neighbor.id == id
                    || visited.contains(&neighbor.id)
                    || neighbor.score < self.config.threshold
                {
                    continue;
                }
                let Some(other) = self.entries.borrow().get(&neighbor.id) else {
                    continue;
                };
                let other = other.borrow();
                // Scores compare only within one embedder's space.
                if other.state.embedding_provenance != seed_provenance
                    || other.state.tier != tier
                    || ownership_key(&OwnedRow::from(&*other)) != seed_ownership
                    || self.is_exempt(&other)
                    || too_young_or_deep(&other)
                    || consolidated.contains(&other.base.id)
                {
                    continue;
                }
                members.push(neighbor.id);
                total_similarity += neighbor.score;
                score_count += 1.0;
            }

            if members.len() as f64 >= self.config.min_cluster_size {
                let avg_similarity = if score_count > 0.0 {
                    total_similarity / score_count
                } else {
                    0.0
                };
                visited.extend(members.iter().cloned());
                clusters.push(MemoryCluster {
                    seed_id: id,
                    member_ids: members,
                    avg_similarity,
                    tier: tier.clone(),
                });
            }
        }

        // Highest similarity first, so that an interrupted cycle did the best ones.
        sort_clusters(&mut clusters);
        Ok(clusters)
    }

    /// The clusters of every tier.
    pub(super) async fn find_all_clusters(
        self: Rc<Self>,
    ) -> Result<Vec<MemoryCluster>, ConsolidationError> {
        let mut clusters = Vec::new();
        for tier in ALL_TIERS {
            clusters.extend(start(self.clone().find_clusters(tier)).await?);
        }
        sort_clusters(&mut clusters);
        Ok(clusters)
    }

    fn on_histogram(&self, id: Value) -> Result<bool, ConsolidationError> {
        let row = self.db.with(&self.handle, move |c| {
            sb_sqlite::get(
                c,
                "SELECT value, embedding FROM memories WHERE id = ?",
                &[id],
            )
        })?;
        let Some(row) = row else {
            return Ok(false);
        };
        let parsed = match row.get("value") {
            Some(Value::String(s)) => json::parse_js(s),
            other => Ok(other.cloned().unwrap_or_default()),
        };
        let Ok(parsed) = parsed else {
            return Ok(false);
        };
        if parsed == Value::Null {
            return Ok(false);
        }
        if let Some(provenance) = parsed.get("embeddingProvenance") {
            return Ok(provenance
                .as_str()
                .is_some_and(|p| *p == HISTOGRAM_PROVENANCE));
        }
        // A row from before provenance: classified by shape, as on load.
        Ok(blob_of(row.get("embedding"))
            .is_some_and(|bytes| is_hash_based_embedding(&buffer_to_embedding(&bytes))))
    }

    /// Completed merges decided on histogram similarity, newest first. Read-only.
    pub fn find_histogram_merges(&self) -> Result<Vec<HistogramMerge>, ConsolidationError> {
        let logs = self.db.with(&self.handle, |c| {
            sb_sqlite::all(
                c,
                "SELECT id, summary_entry_id, source_entry_ids, timestamp FROM consolidation_log WHERE status = ? ORDER BY timestamp, rowid",
                &[Value::from("completed")],
            )
        })?;
        self.db.with(&self.handle, |c| {
            sb_sqlite::check(c, "SELECT value, embedding FROM memories WHERE id = ?")
        })?;

        // A merge of a listed merge's summary holds the same wrong merge.
        let mut tainted: HashSet<String> = HashSet::new();
        let mut merges = Vec::new();
        for log in logs {
            let column = |name: &str| {
                log.get(name)
                    .and_then(Value::as_str)
                    .map(|s| s.to_string_lossy())
                    .unwrap_or_default()
            };
            let Some(Value::String(text)) = log.get("source_entry_ids") else {
                continue;
            };
            let Ok(sources) = json::parse_js(text) else {
                continue;
            };
            let Some(sources) = sources.as_array() else {
                return Err(ConsolidationError::Type(
                    if sources == Value::Null {
                        "Cannot read properties of null (reading 'some')"
                    } else {
                        "sourceEntryIds.some is not a function"
                    }
                    .to_owned(),
                ));
            };
            let mut wrong = false;
            for id in sources {
                let listed = id
                    .as_str()
                    .is_some_and(|s| tainted.contains(&s.to_string_lossy()));
                if listed || self.on_histogram(id.clone())? {
                    wrong = true;
                    break;
                }
            }
            if !wrong {
                continue;
            }
            tainted.insert(column("summary_entry_id"));
            merges.push(HistogramMerge {
                log_id: column("id"),
                summary_entry_id: column("summary_entry_id"),
                source_entry_ids: sources
                    .iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string_lossy()))
                    .collect(),
                timestamp: log
                    .get("timestamp")
                    .and_then(Value::as_number)
                    .unwrap_or(f64::NAN),
            });
        }
        merges.reverse();
        Ok(merges)
    }
}

fn sort_clusters(clusters: &mut [MemoryCluster]) {
    sb_js::sort_by(clusters, |a, b| b.avg_similarity - a.avg_similarity);
}
