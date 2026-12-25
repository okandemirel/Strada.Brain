//! `rag/vector-math.ts`.

/// The dot product and the two squared norms of `a` and `b`. `b` is read at the places of `a`;
/// a place it does not have is NaN, as `b[i]!` is. The cosines of the original differ only in
/// what they divide by.
pub fn dot_and_norms(a: &[f64], b: &[f64]) -> (f64, f64, f64) {
    let (mut dot, mut norm_a, mut norm_b) = (0.0_f64, 0.0_f64, 0.0_f64);
    for (i, &x) in a.iter().enumerate() {
        let y = b.get(i).copied().unwrap_or(f64::NAN);
        dot += x * y;
        norm_a += x * x;
        norm_b += y * y;
    }
    (dot, norm_a, norm_b)
}

/// Cosine similarity of two dense vectors, 0 when either is the zero vector.
pub fn dense_cosine_similarity(a: &[f64], b: &[f64]) -> f64 {
    let (dot, norm_a, norm_b) = dot_and_norms(a, b);
    let denom = norm_a.sqrt() * norm_b.sqrt();
    if denom == 0.0 { 0.0 } else { dot / denom }
}
