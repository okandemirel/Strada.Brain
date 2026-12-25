//! `src/learning/feedback/correction-detector.test.ts`.
//!
//! The two cases that read the text of `src/agents/orchestrator.ts` are left: the orchestrator
//! is not ported.

#![allow(clippy::unwrap_used)]

use sb_js::JsString;
use sb_js::json;
use sb_learning::learning::feedback::correction_detector::{AgentTurn, CorrectionDetector};

fn is_correction(text: &str) -> bool {
    CorrectionDetector::is_correction(text)
}

/// The turns of a conversation written as `(role, content as JSON)`.
fn last_agent_text(turns: &[(&str, &str)]) -> Option<JsString> {
    let turns: Vec<AgentTurn> = turns
        .iter()
        .map(|(role, content)| AgentTurn {
            role: (*role).to_owned(),
            content: json::parse(content).unwrap(),
        })
        .collect();
    CorrectionDetector::last_agent_text(&turns)
}

#[test]
fn should_detect_en_correction_patterns() {
    assert!(is_correction("no, use const instead"));
    assert!(is_correction("wrong, it should be async"));
    assert!(is_correction("instead use the other method"));
    assert!(is_correction("that's incorrect, fix it"));
    assert!(is_correction("actually, do it this way"));
    assert!(is_correction("not like that, do it differently"));
}

#[test]
fn should_detect_tr_correction_patterns() {
    assert!(is_correction("hayir, const kullan"));
    assert!(is_correction("yanlis, async olmali"));
    assert!(is_correction("dogru degil, baska yol dene"));
}

#[test]
fn detects_tr_corrections_written_with_turkish_letters() {
    assert!(is_correction("hayır, öyle değil"));
    assert!(is_correction("Hayır, EditMode kullan"));
    assert!(is_correction("HAYIR"));
    assert!(is_correction("bu yanlış"));
    assert!(is_correction("YANLIŞ, async olmalı"));
    assert!(is_correction("doğru değil, başka yol dene"));
    assert!(!is_correction("bunu yanlışlıkla sildim, geri getir"));
}

#[test]
fn should_be_case_insensitive() {
    assert!(is_correction("NO, use const"));
    assert!(is_correction("Wrong answer"));
    assert!(is_correction("HAYIR, bu yanlis"));
}

#[test]
fn does_not_read_a_long_message_as_a_correction_whatever_words_it_contains() {
    let pasted = format!(
        "Here is the design doc. {}",
        "Use the pooled loader instead of allocating per frame. ".repeat(20)
    );
    assert!(!is_correction(&pasted));
    assert!(is_correction("no, use the pooled loader instead"));
}

#[test]
fn should_return_false_for_non_correction_text() {
    assert!(!is_correction("please fix the bug"));
    assert!(!is_correction("run the tests"));
    assert!(!is_correction("looks good"));
    assert!(!is_correction(""));
}

#[test]
fn returns_the_most_recent_assistant_text() {
    let text = last_agent_text(&[
        ("user", r#""write the valve scheduler""#),
        ("assistant", r#""I used a raw delegate for the callback.""#),
        ("user", r#""no, use UnityEvent instead""#),
    ]);
    assert_eq!(text, Some("I used a raw delegate for the callback.".into()));
}

#[test]
fn joins_the_text_blocks_of_a_structured_assistant_message() {
    let text = last_agent_text(&[(
        "assistant",
        r#"[{"type":"text","text":"Wrote Valve.cs"},{"type":"image","source":{}},
            {"type":"text","text":"and Sprinkler.cs"}]"#,
    )]);
    assert_eq!(text, Some("Wrote Valve.cs and Sprinkler.cs".into()));
}

#[test]
fn returns_null_when_the_agent_has_not_spoken_yet_nothing_is_being_corrected() {
    assert_eq!(last_agent_text(&[("user", r#""no, that is wrong""#)]), None);
    assert_eq!(last_agent_text(&[]), None);
}

#[test]
fn returns_null_when_the_last_assistant_turn_carries_no_text_tool_calls_only() {
    assert_eq!(
        last_agent_text(&[("assistant", r#"[{"type":"tool_use","id":"t1"}]"#)]),
        None
    );
}
