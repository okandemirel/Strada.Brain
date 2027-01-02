//! `tasks/auto-resume.test.ts`, "is called by priorProgressSummary and the campaign's retry
//! tail": the campaign's half, which reads the source of the retry tail. The task manager's
//! half is in `sb-tasks/tests/auto_resume.rs`.

#![allow(clippy::unwrap_used)]

const FAILURE: &str = include_str!("../src/campaign/campaign_manager/settle/failure.rs");

#[test]
fn the_campaigns_retry_tail_strips_the_retry_machinery_with_no_fallback() {
    let (_, method) = FAILURE.split_once("fn retry_with_cause(").unwrap();
    let (head, tail) = method
        .split_once("The previous attempt ended {}: ")
        .unwrap();
    let head: String = head.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(head.contains("let cleaned = strip_retry_machinery(output);"));
    // No fallback to the unstripped text: the only stand-in for nothing is a fixed sentence.
    assert!(head.contains(
        "let cause = if cleaned.is_empty() { \"no cause the executor could name\".into() } \
         else { cleaned };"
    ));
    // The tail quotes that cause, and not the output.
    let appended: String = tail.split("]);").next().unwrap().to_owned();
    assert!(appended.contains("head(&cause, 400)"));
    assert!(!appended.contains("output"));
}
