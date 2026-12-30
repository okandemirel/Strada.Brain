//! `src/supervisor/supervisor-verification-prompt.test.ts`.
#![allow(clippy::unwrap_used)]

mod sup1_support;

use sb_js::JsString;
use sb_orchestrate::supervisor::supervisor_verification::{
    VERIFICATION_OUTPUT_CHARS, build_verification_prompt,
};
use sup1_support::*;

fn prompt_of(output: &str) -> String {
    let mut node = ok("n1");
    node.output = JsString::from(output);
    build_verification_prompt(&node).to_string_lossy()
}

#[test]
fn shows_a_long_structured_result_whole_a_4_000_character_json_block_is_not_cut() {
    let names: Vec<String> = (0..120)
        .map(|i| format!("   \"Ledger.Spec_{i}_BalancesAfterTransfer\""))
        .collect();
    let tests = format!(
        "{{\n \"tests\": {{\n  \"total\": 120,\n  \"failed\": [],\n  \"names\": [\n{}\n  ]\n }}\n}}",
        names.join(",\n")
    );
    assert!(tests.chars().count() > 1800);
    let prompt = prompt_of(&format!("Done.\n```json\n{tests}\n```"));
    assert!(prompt.contains(&tests));
    assert!(!prompt.contains("cut by the system"));
}

#[test]
fn when_it_must_cut_it_says_so_and_forbids_reading_the_cut_as_incompleteness() {
    let long = "x".repeat(VERIFICATION_OUTPUT_CHARS + 500);
    let prompt = prompt_of(&long);
    assert!(prompt.contains(&format!(
        "cut by the system at {VERIFICATION_OUTPUT_CHARS} of {} characters",
        long.chars().count()
    )));
    assert!(prompt.contains("NOT the worker's incompleteness"));
    assert!(!prompt.contains(&"x".repeat(VERIFICATION_OUTPUT_CHARS + 1)));
}
