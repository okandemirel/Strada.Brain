//! `src/learning/feedback/learned-text.test.ts`.
//!
//! The two cases on what `LearningPipeline` keeps are left: the pipeline is not ported.

use sb_js::JsString;
use sb_learning::learning::feedback::learned_text::{MAX_LEARNED_TEXT_CHARS, cap_learned_text};

#[test]
fn leaves_text_within_the_cap_untouched() {
    let text = JsString::from("prefer UniTask over Task");
    assert_eq!(cap_learned_text(&text, MAX_LEARNED_TEXT_CHARS), text);
}

#[test]
fn cuts_longer_text_to_the_cap_and_says_it_was_cut() {
    let capped = cap_learned_text(&"x".repeat(5000).into(), MAX_LEARNED_TEXT_CHARS);
    assert!(capped.len() as f64 <= MAX_LEARNED_TEXT_CHARS);
    assert!(capped.to_string_lossy().ends_with("…[truncated]"));
}

#[test]
fn never_leaves_half_of_a_surrogate_pair_at_the_cut() {
    let capped = cap_learned_text(&"😀".repeat(50).into(), 20.0);
    let lone = char::decode_utf16(capped.units().iter().copied()).any(|c| c.is_err());
    assert!(!lone);
}
