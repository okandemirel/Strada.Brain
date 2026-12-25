//! The query path.

use std::time::Instant;

use sb_contracts::rag::types::{DistanceMetric, VectorSearchHit};
use sb_js::json::Object;
use sb_js::number::number_to_string;
use sb_log::{MetaValue, get_logger_safe};

use super::js_map::Label;
use super::persist::sidecar::nullish;
use super::{HnswVectorStore, config, logged};
use crate::rag::error::{StoreError, meta};

/// L2 normalization for the cosine metric; the zero vector stays.
pub(super) fn normalize_vector(config: &Object, vector: &[f64]) -> Vec<f64> {
    if !config::text_is(config, "metric", "cosine") {
        return vector.to_vec();
    }
    let norm = vector.iter().fold(0.0, |sum, v| sum + v * v).sqrt();
    if norm == 0.0 {
        return vector.to_vec();
    }
    vector.iter().map(|v| v / norm).collect()
}

impl HnswVectorStore {
    pub fn search(
        &self,
        query_vector: &[f64],
        top_k: f64,
    ) -> Result<Vec<VectorSearchHit>, StoreError> {
        let state = self.0.state.borrow();
        let Some(index) = state.index.as_ref().filter(|_| state.initialized) else {
            return Err(StoreError::Failed(
                "HNSWVectorStore not initialized".to_owned(),
            ));
        };
        let size = state.chunks.len() as f64;
        if state.chunks.len() == 0 || top_k <= 0.0 {
            return Ok(Vec::new());
        }

        // A query of another size was made by another embedder than the one that filled the
        // index. Said once per mismatch.
        let dimensions = config::number(&state.config, "dimensions");
        if query_vector.len() as f64 != dimensions {
            let mismatch = format!(
                "{}:{}",
                query_vector.len(),
                config::shown(&state.config, "dimensions")
            );
            if state.warned_query_dimensions.as_ref() == Some(&mismatch) {
                return Ok(Vec::new());
            }
            drop(state);
            self.0.state.borrow_mut().warned_query_dimensions = Some(mismatch);
            logged(get_logger_safe().warn(
                "[HNSWVectorStore] Query vector size does not match the index; no vector hits until the index is rebuilt for the new embedding size",
                meta([
                    ("queryDimensions", MetaValue::from(query_vector.len() as f64)),
                    ("indexDimensions", MetaValue::from(dimensions)),
                    ("path", self.0.store_path.as_str().into()),
                ]),
            ))?;
            return Ok(Vec::new());
        }

        let started = Instant::now();
        let query = normalize_vector(&state.config, query_vector);
        // `Math.min(topK, size)`: NaN stays NaN.
        let k = if top_k.is_nan() {
            top_k
        } else {
            top_k.min(size)
        };

        let cosine = config::text_is(&state.config, "metric", "cosine");
        let dot = config::text_is(&state.config, "metric", "ip");
        let l2 = config::text_is(&state.config, "metric", "l2");
        let mut hits = Vec::new();
        for (label, distance) in index.search_knn(&query, k) {
            let label = Label::of(label);
            if state.deleted.contains(&label) {
                continue;
            }
            let Some(chunk) = state.chunks.get(&label) else {
                continue;
            };
            let score = if cosine || dot {
                1.0 - distance
            } else if l2 {
                1.0 / (1.0 + distance)
            } else {
                distance
            };
            hits.push(VectorSearchHit {
                id: state
                    .index_to_id
                    .get(&label)
                    .filter(|id| !nullish(id))
                    .cloned()
                    .unwrap_or_else(|| number_to_string(label.number())),
                chunk: chunk.clone(),
                score,
                distance_metric: Some(if cosine {
                    DistanceMetric::Cosine
                } else if dot {
                    DistanceMetric::Dot
                } else {
                    DistanceMetric::Euclidean
                }),
            });
        }
        drop(state);

        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        let times = &mut self.0.state.borrow_mut().search_times;
        times.push_back(elapsed);
        if times.len() > 100 {
            times.pop_front();
        }
        Ok(hits)
    }
}
