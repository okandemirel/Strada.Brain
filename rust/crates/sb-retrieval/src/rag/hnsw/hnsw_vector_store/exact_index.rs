//! `ExactVectorIndex`: every live point, scanned. `ip` is `1 - dot`, `l2` the squared
//! distance. It saves a marker only; the store's vector sidecar holds the vectors.

use sb_js::number::number_to_string;

use super::js_map::{JsMap, Label};
use crate::rag::error::StoreError;
use crate::rag::fsx;

/// The `indexFormat` of `metadata.json` and the text of `hnsw.index`.
pub(super) const EXACT_INDEX_FORMAT: &str = "strada-exact-v1";

pub(super) struct ExactVectorIndex {
    points: JsMap<Label, Vec<f64>>,
    capacity: f64,
    l2: bool,
    dimensions: f64,
}

impl ExactVectorIndex {
    pub fn new(space: &str, dimensions: f64) -> Self {
        ExactVectorIndex {
            points: JsMap::default(),
            capacity: 0.0,
            l2: space == "l2",
            dimensions,
        }
    }

    pub fn init_index(&mut self, max_elements: f64) {
        self.capacity = max_elements;
        self.points.clear();
    }

    pub fn add_point(&mut self, vector: &[f64], label: f64) -> Result<(), StoreError> {
        if vector.len() as f64 != self.dimensions {
            return Err(StoreError::Failed(format!(
                "Invalid vector size: {} (expected {})",
                vector.len(),
                number_to_string(self.dimensions)
            )));
        }
        let label = Label::of(label);
        if !self.points.contains(&label) && self.points.len() as f64 >= self.capacity {
            return Err(StoreError::Failed(
                "The number of elements exceeds the specified limit".to_owned(),
            ));
        }
        self.points.set(label, vector.to_vec());
        Ok(())
    }

    pub fn mark_delete(&mut self, label: f64) {
        self.points.delete(&Label::of(label));
    }

    /// The `k` nearest, as `(label, distance)`; equal distances keep the order of the points.
    pub fn search_knn(&self, query: &[f64], k: f64) -> Vec<(f64, f64)> {
        let mut scored: Vec<(f64, f64)> = self
            .points
            .iter()
            .map(|(label, point)| (label.number(), self.distance(query, point)))
            .collect();
        sb_js::sort_by(&mut scored, |a, b| a.1 - b.1);
        // `slice(0, Math.max(0, k))`: a fraction is cut off and NaN is 0.
        scored.truncate(k.max(0.0) as usize);
        if k.is_nan() {
            scored.clear();
        }
        scored
    }

    pub fn write_index(&self, file: &str) -> Result<(), StoreError> {
        fsx::write(file, format!("{EXACT_INDEX_FORMAT}\n").as_bytes())
    }

    /// A place the query does not have counts as 0.
    fn distance(&self, query: &[f64], point: &[f64]) -> f64 {
        let at = |i: usize| query.get(i).copied().unwrap_or(0.0);
        let mut acc = 0.0;
        if self.l2 {
            for (i, &p) in point.iter().enumerate() {
                let d = at(i) - p;
                acc += d * d;
            }
            return acc;
        }
        for (i, &p) in point.iter().enumerate() {
            acc += at(i) * p;
        }
        1.0 - acc
    }
}
