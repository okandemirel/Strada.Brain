//! `src/learning/matching/pattern-matcher-bounds.test.ts`. The mocked storage is a real one.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn2_a;

use std::time::Instant;

use lrn2_a::*;
use sb_contracts::learning::types::{PatternMatchInput, ScopeFilterMode};
use sb_js::{JsString, len16};
use sb_learning::learning::matching::pattern_matcher::*;
use sb_learning::learning::storage::learning_storage::LearningStorage;

fn js(text: &str) -> JsString {
    text.into()
}

/// The full-matrix distance the matcher used to compute, as the reference.
fn reference_levenshtein(a: &str, b: &str) -> usize {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut rows = vec![vec![0_usize; a.len() + 1]; b.len() + 1];
    for (i, row) in rows.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in rows[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=b.len() {
        for j in 1..=a.len() {
            rows[i][j] = if b[i - 1] == a[j - 1] {
                rows[i - 1][j - 1]
            } else {
                (rows[i - 1][j - 1] + 1)
                    .min(rows[i][j - 1] + 1)
                    .min(rows[i - 1][j] + 1)
            };
        }
    }
    rows[b.len()][a.len()]
}

/// Deterministic PRNG so a failure reproduces.
struct Rng(u32);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 = (u64::from(self.0) * 1_664_525 + 1_013_904_223) as u32;
        f64::from(self.0) / 4_294_967_296.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() * n as f64).floor() as usize
    }
}

const WORDS: [&str; 30] = [
    "the",
    "type",
    "namespace",
    "could",
    "not",
    "be",
    "found",
    "missing",
    "assembly",
    "reference",
    "player",
    "controller",
    "system",
    "entity",
    "component",
    "module",
    "build",
    "error",
    "warning",
    "unity",
    "scene",
    "prefab",
    "asset",
    "shader",
    "compile",
    "runtime",
    "null",
    "object",
    "instance",
    "method",
];

fn words(random: &mut Rng, chars: usize) -> String {
    let mut out = Vec::new();
    let mut length = 0;
    while length < chars {
        let mut word = WORDS[random.below(WORDS.len())].to_owned();
        if random.next() < 0.3 {
            word.push_str(&random.below(100).to_string());
        }
        length += len16(&word) + 1;
        out.push(word);
    }
    let mut joined = out.join(" ");
    joined.truncate(chars);
    joined
}

fn store(storage: &LearningStorage, id: usize, trigger: &str, action: &str, project: Option<&str>) {
    let rule = instinct(&format!("instinct_perf_{id}"), trigger, action, 0.8);
    storage.create_instinct(&rule, project).unwrap();
}

fn store_many(storage: &LearningStorage, random: &mut Rng, project: Option<&str>) {
    for i in 0..500 {
        let trigger = words(random, 200);
        let action = words(random, 120);
        store(storage, i, &trigger, &action, project);
    }
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 5e-13, "{a} != {b}");
}

#[test]
fn equals_the_full_matrix_distance_and_reports_over_exactly_when_the_bound_is_exceeded() {
    let mut random = Rng(7);
    let alphabet = b"abcde ";
    let draw = |random: &mut Rng| -> String {
        let length = random.below(40);
        (0..length)
            .map(|_| char::from(alphabet[random.below(alphabet.len())]))
            .collect()
    };
    for _ in 0..600 {
        let a = draw(&mut random);
        let b = draw(&mut random);
        let exact = reference_levenshtein(&a, &b) as f64;
        assert_eq!(
            bounded_levenshtein(&js(&a), &js(&b), f64::INFINITY),
            exact,
            "{a} | {b}"
        );
        let bound = random.below(30) as f64;
        let bounded = bounded_levenshtein(&js(&a), &js(&b), bound);
        let expected = if exact <= bound { exact } else { bound + 1.0 };
        assert_eq!(bounded, expected, "{a} | {b} @{bound}");
    }
}

#[test]
fn scores_short_strings_exactly_as_before_whenever_the_score_clears_the_floor() {
    let mut random = Rng(11);
    for _ in 0..300 {
        let chars = 20 + random.below(120);
        let a = words(&mut random, chars);
        let b = if random.next() < 0.5 {
            a.replace('e', "a")
        } else {
            let chars = 20 + random.below(120);
            words(&mut random, chars)
        };
        let old = if a == b {
            1.0
        } else {
            1.0 - reference_levenshtein(&a, &b) as f64 / len16(&a).max(len16(&b)) as f64
        };
        close(string_similarity(&js(&a), &js(&b), 0.0), old);
        for floor in [0.3, 0.5, 0.7, 0.85] {
            let bounded = string_similarity(&js(&a), &js(&b), floor);
            if old >= floor {
                close(bounded, old);
            } else {
                assert!(bounded < floor);
            }
        }
    }
}

#[test]
fn does_not_score_a_short_pattern_as_a_copy_of_a_long_text_that_merely_starts_with_it() {
    let pattern = "CS0246 the type or namespace name could not be found";
    let text = format!("{pattern} {}", "x".repeat(MAX_EDIT_DISTANCE_CHARS * 20));
    // The whole-length ceiling: at best min/max of the full lengths.
    assert!(
        string_similarity(&js(pattern), &js(&text), 0.0)
            <= len16(pattern) as f64 / len16(&text) as f64
    );
    // Two long texts that agree on their compared prefix still read as near-copies.
    let long = "y".repeat(MAX_EDIT_DISTANCE_CHARS * 4);
    assert!(string_similarity(&js(&long), &js(&format!("{long}z")), 0.0) > 0.99);
}

#[test]
fn combined_similarity_keeps_the_dedup_decision_the_unbounded_blend_made() {
    let mut random = Rng(23);
    for _ in 0..200 {
        let chars = 30 + random.below(60);
        let a = words(&mut random, chars);
        let b = if random.next() < 0.5 {
            format!("{a} again")
        } else {
            let chars = 30 + random.below(60);
            words(&mut random, chars)
        };
        let exact = combined_similarity(&js(&a), &js(&b), 0.0);
        let bounded = combined_similarity(&js(&a), &js(&b), 0.85);
        assert_eq!(bounded >= 0.85, exact >= 0.85);
        if exact >= 0.85 {
            close(bounded, exact);
        }
    }
}

#[test]
fn a_20_kb_prompt_against_500_stored_rules_does_not_block_the_event_loop() {
    with_storage(|storage| async move {
        let mut random = Rng(3);
        store_many(&storage, &mut random, Some("/p"));
        let matcher = PatternMatcher::new(storage.clone(), Default::default());
        let prompt = words(&mut random, 20_000);
        let seen = std::rc::Rc::new(std::cell::Cell::new(0));
        let count = seen.clone();

        let started = Instant::now();
        matcher
            .find_similar_instincts(
                js(&prompt),
                SimilarOptions {
                    min_similarity: Some(0.4),
                    max_results: Some(15.0),
                    on_candidates: Some(std::rc::Rc::new(move |n| count.set(n))),
                    scope: Some(ScopeContext {
                        project_path: "/p".to_owned(),
                        scope_filter: ScopeFilterMode::ProjectAndUniversal,
                        user_id: None,
                        max_age_days: None,
                        recency_boost: 1.0,
                        scope_boost: 1.1,
                        current_boot_count: None,
                        current_session_id: None,
                    }),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let elapsed = started.elapsed().as_millis();
        assert!(elapsed < 500, "{elapsed} ms");
        assert_eq!(seen.get(), 500);
    });
}

#[test]
fn an_8_kb_tool_error_through_find_instincts_for_error_does_not_block_the_event_loop() {
    with_storage(|storage| async move {
        let mut random = Rng(5);
        store_many(&storage, &mut random, None);
        let matcher = PatternMatcher::new(storage.clone(), Default::default());
        let error = words(&mut random, 8_000);
        assert_eq!(storage.count_instincts().unwrap(), 500.0);

        let started = Instant::now();
        matcher
            .find_instincts_for_error(
                &PatternMatchInput {
                    error_message: Some(js(&error)),
                    ..Default::default()
                },
                ErrorMatchOptions {
                    min_confidence: Some(0.5),
                    max_results: Some(3.0),
                    ..Default::default()
                },
            )
            .unwrap();
        let elapsed = started.elapsed().as_millis();
        assert!(elapsed < 500, "{elapsed} ms");
    });
}

#[test]
fn a_long_error_that_equals_a_rules_trigger_still_matches_it() {
    with_storage(|storage| async move {
        let mut random = Rng(9);
        let trigger = words(&mut random, 3_000);
        store(&storage, 1, &trigger, "rebuild the assembly", None);
        let matcher = PatternMatcher::new(storage.clone(), Default::default());
        let matches = matcher
            .find_instincts_for_error(
                &PatternMatchInput {
                    error_message: Some(js(&trigger)),
                    ..Default::default()
                },
                ErrorMatchOptions {
                    min_confidence: Some(0.1),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(matches[0].id, "instinct_perf_1");
    });
}
