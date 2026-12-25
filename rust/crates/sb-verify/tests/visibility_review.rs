//! `src/agents/autonomy/visibility-review.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_verify::agents::autonomy::visibility_review::*;

fn decision(text: &str) -> Option<VisibilityReviewDecision> {
    let parsed = parse_visibility_review_decision(&text.into()).unwrap();
    sanitize_visibility_review_decision(parsed.as_ref())
}

fn verdict(text: &str) -> Option<&'static str> {
    decision(text).and_then(|d| d.decision).map(|d| d.as_str())
}

#[test]
fn reads_each_spelling_as_internal_continue() {
    for text in [
        r#"{"decision":"INTERNAL_CONTINUE","reason":"memo"}"#,
        r#"{"decision":"internal-continue"}"#,
        r#"{"decision":" Internal Continue "}"#,
        "```json\n{\"decision\":\"internal_continue\"}\n```",
        r#""internal_continue""#,
        "internal_continue — the draft is still a progress memo",
    ] {
        assert_eq!(verdict(text), Some("internal_continue"), "{text}");
    }
}

#[test]
fn reads_an_allow_verdict_as_allow() {
    assert_eq!(
        verdict(r#"{"decision":"ALLOW","reason":"final result"}"#),
        Some("allow")
    );
}

#[test]
fn names_no_verdict_instead_of_passing_it_through() {
    for text in [
        r#"{"decision":"ship it"}"#,
        r#"{"decision":42}"#,
        "[1,2,3]",
        "I think this looks fine overall.",
    ] {
        assert_eq!(verdict(text), None, "{text}");
    }
}

#[test]
fn keeps_only_string_reasons_trimmed_and_bounded() {
    let text = format!(
        r#"{{"decision":"allow","reason":"{}","recommendedNextAction":7}}"#,
        "r".repeat(300)
    );
    let decision = decision(&text).unwrap();
    assert_eq!(decision.reason.map(|r| r.len()), Some(220));
    assert_eq!(decision.recommended_next_action, None);
}
