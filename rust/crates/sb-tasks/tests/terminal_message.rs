//! `src/tasks/terminal-message.test.ts`.

use sb_js::JsString;
use sb_tasks::tasks::terminal_message::terminal_message;

const QUESTION: &str =
    "Two export profiles are configured, nightly and archive. Which one should this upload use?";

fn message(reason: Option<&str>, output: Option<&str>, fallback: &str) -> String {
    let reason = reason.map(JsString::from);
    let output = output.map(JsString::from);
    terminal_message(reason.as_ref(), output.as_ref(), &fallback.into()).to_string()
}

#[test]
fn gives_way_to_what_the_worker_actually_said() {
    assert_eq!(
        message(Some("blocked:ask_user"), Some(QUESTION), "Task blocked"),
        QUESTION
    );
}

#[test]
fn recognises_tags_of_any_depth() {
    for tag in ["blocked", "blocked:ask_user", "failed:provider:timeout"] {
        assert_eq!(message(Some(tag), Some(QUESTION), "Task blocked"), QUESTION);
    }
}

#[test]
fn is_still_used_when_there_is_nothing_else_a_tag_beats_silence() {
    assert_eq!(
        message(Some("blocked:ask_user"), Some(""), "Task blocked"),
        "blocked:ask_user"
    );
}

#[test]
fn keeps_precedence_because_it_is_the_one_that_explains_the_ending() {
    let reason =
        "All providers failed. Last error: Provider \"OpenCode\" sent no response within 300000ms";

    assert_eq!(
        message(Some(reason), Some("half-written draft"), "Task failed"),
        reason
    );
}

#[test]
fn is_not_mistaken_for_a_tag_because_it_contains_a_colon() {
    let reason = "Compilation failed: 3 errors in WeatherRelay.cs";

    assert_eq!(message(Some(reason), Some("draft"), "Task failed"), reason);
}

#[test]
fn falls_back_to_the_worker_output_when_no_reason_was_given() {
    // `undefined` and `null` are both `None` here.
    assert_eq!(message(None, Some(QUESTION), "Task blocked"), QUESTION);
}

#[test]
fn uses_the_fallback_only_when_both_are_empty() {
    assert_eq!(message(Some(""), Some(""), "Task blocked"), "Task blocked");
    assert_eq!(message(Some("   "), None, "Task failed"), "Task failed");
}

#[test]
fn does_not_report_whitespace_as_an_answer() {
    assert_eq!(
        message(Some("blocked:ask_user"), Some("   \n  "), "Task blocked"),
        "blocked:ask_user"
    );
}
