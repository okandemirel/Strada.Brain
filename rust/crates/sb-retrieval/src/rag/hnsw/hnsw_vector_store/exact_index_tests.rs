//! The bounded search against the sort of all points it stands for.

#![allow(clippy::unwrap_used)]

use super::ExactVectorIndex;

/// Distances of every point computed alone, in the order of the points, then sorted whole.
fn whole(points: &[(f64, Vec<f64>)], space: &str, query: &[f64], k: f64) -> Vec<(f64, u64)> {
    let mut scored: Vec<(f64, f64)> = points
        .iter()
        .map(|(label, point)| {
            let mut acc = 0.0;
            for (i, p) in point.iter().enumerate() {
                let q = query.get(i).copied().unwrap_or(0.0);
                acc += if space == "l2" {
                    (q - p) * (q - p)
                } else {
                    q * p
                };
            }
            (*label, if space == "l2" { acc } else { 1.0 - acc })
        })
        .collect();
    sb_js::sort_by(&mut scored, |a, b| a.1 - b.1);
    scored.truncate(k as usize);
    bits(scored)
}

/// Every NaN reads as one: JavaScript tells no two apart.
fn bits(rows: Vec<(f64, f64)>) -> Vec<(f64, u64)> {
    rows.into_iter()
        .map(|(l, d)| (l, if d.is_nan() { f64::NAN } else { d }.to_bits()))
        .collect()
}

#[test]
fn the_same_rows_in_the_same_order_as_a_sort_of_all_points() {
    let mut state = 0x2545_F491_4F6C_DD1D_u64;
    let mut draw = |n: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state % n
    };
    // Few distinct values, so that distances tie often; the last ones make NaN and infinities.
    let values = [
        -1.0,
        -0.5,
        -0.0,
        0.0,
        0.1,
        0.2,
        0.3,
        1.0,
        f64::INFINITY,
        f64::NAN,
    ];
    for round in 0..600 {
        let space = if round % 2 == 0 { "ip" } else { "l2" };
        let usable = match round % 6 {
            0 | 1 => values.len(),
            2 | 3 => values.len() - 1,
            _ => values.len() - 2,
        } as u64;
        let dimensions = draw(5) as usize + 1;
        let mut index = ExactVectorIndex::new(space, dimensions as f64);
        index.init_index(100.0);
        let mut points: Vec<(f64, Vec<f64>)> = Vec::new();
        for label in 0..draw(23) {
            let point: Vec<f64> = (0..dimensions)
                .map(|_| values[draw(usable) as usize])
                .collect();
            index.add_point(&point, label as f64).unwrap();
            points.push((label as f64, point));
        }
        let query: Vec<f64> = (0..draw(8))
            .map(|_| values[draw(usable) as usize])
            .collect();
        for k in [f64::NAN, -1.0, 0.0, 1.0, 2.9, 5.0, 10.0, 40.0] {
            assert_eq!(
                bits(index.search_knn(&query, k)),
                whole(&points, space, &query, k),
                "round {round}, k {k}"
            );
        }
    }
}
