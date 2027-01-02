//! `ExactVectorIndex`: every live point, scanned. `ip` is `1 - dot`, `l2` the squared
//! distance. It saves a marker only; the store's vector sidecar holds the vectors.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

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
        // A place the query does not have counts as 0.
        let mut query = query.to_vec();
        query.resize(self.dimensions as usize, 0.0);
        // `slice(0, Math.max(0, k))`: a fraction is cut off and NaN is 0.
        let keep = k as usize;
        let mut best = BinaryHeap::with_capacity(keep.min(self.points.len()) + 1);
        let mut unordered = false;
        let mut position = 0;
        let mut points = self.points.iter();
        // Four points side by side: each sum adds in the order of its places.
        while let (Some(a), b, c, d) = (points.next(), points.next(), points.next(), points.next())
        {
            let group = [Some(a), b, c, d];
            let at = |n: usize| group[n].map_or(a.1, |(_, point)| point).as_slice();
            let distances = self.distances(&query, [at(0), at(1), at(2), at(3)]);
            for ((label, _), distance) in group.into_iter().flatten().zip(distances) {
                unordered |= distance.is_nan();
                if keep > 0 {
                    let found = Found {
                        distance,
                        position,
                        label: label.number(),
                    };
                    if best.len() < keep {
                        best.push(found);
                    } else if let Some(mut worst) = best.peek_mut()
                        && found < *worst
                    {
                        *worst = found;
                    }
                }
                position += 1;
            }
        }
        // A NaN distance compares equal to every other, so only the sort of all points, in the
        // order the comparisons are made, says where they land.
        if unordered {
            return self.sorted(&query, keep);
        }
        best.into_sorted_vec()
            .into_iter()
            .map(|found| (found.label, found.distance))
            .collect()
    }

    /// `points.map(..).sort((a, b) => a.distance - b.distance).slice(0, keep)`.
    fn sorted(&self, query: &[f64], keep: usize) -> Vec<(f64, f64)> {
        let mut scored: Vec<(f64, f64)> = self
            .points
            .iter()
            .map(|(label, point)| {
                let point = point.as_slice();
                (label.number(), self.distances(query, [point; 4])[0])
            })
            .collect();
        sb_js::sort_by(&mut scored, |a, b| a.1 - b.1);
        scored.truncate(keep);
        scored
    }

    pub fn write_index(&self, file: &str) -> Result<(), StoreError> {
        fsx::write(file, format!("{EXACT_INDEX_FORMAT}\n").as_bytes())
    }

    fn distances(&self, query: &[f64], points: [&[f64]; 4]) -> [f64; 4] {
        if self.l2 {
            sums(query, points, |q, p| (q - p) * (q - p))
        } else {
            sums(query, points, |q, p| q * p).map(|dot| 1.0 - dot)
        }
    }
}

/// The sum of `term` over the places, for four points at once.
fn sums(query: &[f64], points: [&[f64]; 4], term: impl Fn(f64, f64) -> f64) -> [f64; 4] {
    let [a, b, c, d] = points;
    let mut acc = [0.0; 4];
    for ((((&q, &a), &b), &c), &d) in query.iter().zip(a).zip(b).zip(c).zip(d) {
        acc[0] += term(q, a);
        acc[1] += term(q, b);
        acc[2] += term(q, c);
        acc[3] += term(q, d);
    }
    acc
}

/// One of the `k` best so far: the greater is the one to give up.
#[derive(PartialEq)]
struct Found {
    distance: f64,
    position: usize,
    label: f64,
}

impl Eq for Found {}

impl PartialOrd for Found {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Found {
    fn cmp(&self, other: &Self) -> Ordering {
        let by_distance = self.distance.partial_cmp(&other.distance);
        by_distance
            .unwrap_or(Ordering::Equal)
            .then(self.position.cmp(&other.position))
    }
}

#[cfg(test)]
#[path = "exact_index_tests.rs"]
mod tests;
