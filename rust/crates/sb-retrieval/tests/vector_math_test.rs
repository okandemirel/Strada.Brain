//! `src/rag/vector-math.test.ts`: the cases of `denseCosineSimilarity`.

use sb_retrieval::rag::vector_math::dense_cosine_similarity as cosine;

fn close(actual: f64, expected: f64) {
    // `toBeCloseTo(expected, 10)`.
    assert!(
        (actual - expected).abs() < 5e-11,
        "{actual} is not {expected}"
    );
}

#[test]
fn returns_1_0_for_identical_vectors() {
    let v = [1.0, 2.0, 3.0];
    close(cosine(&v, &v), 1.0);
}

#[test]
fn returns_1_0_for_identical_non_unit_vectors() {
    close(cosine(&[3.0, 4.0, 0.0], &[3.0, 4.0, 0.0]), 1.0);
}

#[test]
fn returns_0_0_for_orthogonal_vectors() {
    close(cosine(&[1.0, 0.0, 0.0], &[0.0, 1.0, 0.0]), 0.0);
}

#[test]
fn returns_0_0_for_another_pair_of_orthogonal_vectors() {
    close(cosine(&[1.0, 0.0], &[0.0, 1.0]), 0.0);
}

#[test]
fn returns_minus_1_0_for_opposite_vectors() {
    close(cosine(&[1.0, 2.0, 3.0], &[-1.0, -2.0, -3.0]), -1.0);
}

#[test]
fn returns_0_when_the_first_vector_is_the_zero_vector() {
    assert_eq!(cosine(&[0.0, 0.0, 0.0], &[1.0, 2.0, 3.0]), 0.0);
}

#[test]
fn returns_0_when_the_second_vector_is_the_zero_vector() {
    assert_eq!(cosine(&[1.0, 2.0, 3.0], &[0.0, 0.0, 0.0]), 0.0);
}

#[test]
fn returns_0_when_both_vectors_are_zero_vectors() {
    assert_eq!(cosine(&[0.0, 0.0], &[0.0, 0.0]), 0.0);
}

#[test]
fn returns_a_value_in_minus_1_1_for_arbitrary_vectors() {
    let result = cosine(&[0.5, -0.3, 0.8, 1.2], &[-0.1, 0.7, 0.2, -0.9]);
    assert!((-1.0..=1.0).contains(&result));
}
