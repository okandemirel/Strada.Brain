//! `src/agents/autonomy/clarification-review.test.ts`.

#![allow(clippy::unwrap_used)]

mod review_common;

use review_common::*;
use sb_js::JsString;
use sb_js::json::Value;
use sb_verify::agents::autonomy::clarification_review::*;

fn evidence(
    prompt: &str,
    steps: &[(&str, &str)],
    touched: Option<&[String]>,
) -> ClarificationReviewEvidence {
    let mut state = agent_state(
        "Investigate Unity level generation issue",
        steps
            .iter()
            .map(|(tool, summary)| step(tool, true, summary, 1000.0))
            .collect(),
    );
    state.iteration = 2.0;
    collect_clarification_review_evidence(&ClarificationEvidenceParams {
        prompt: &js(prompt),
        draft: &js("Clarify the objective you want me to act on."),
        state: &state,
        project_path: "/tmp/unity-project",
        touched_files: touched,
    })
}

#[test]
fn collects_local_inspection_evidence_for_clarification_review() {
    let touched = ["Assets/Resources/Levels/Level_031.asset".to_owned()];
    let evidence = evidence(
        "Analyze the Unity level assets and keep going until the issue is real.",
        &[
            ("list_directory", "Listed Assets/Resources/Levels"),
            ("file_read", "Read Level_031.asset"),
        ],
        Some(&touched),
    );

    assert!(evidence.has_local_project_access);
    assert!(evidence.can_inspect_locally);
    assert!(has(
        &build_clarification_review_request(&evidence),
        "Local inspection path exists: yes"
    ));
}

#[test]
fn parses_and_sanitizes_clarification_review_json() {
    let parsed = parse_clarification_review_decision(&js(r#"```json
{"decision":"ask_user","reason":"A product-direction choice is still required.","blockingType":"product_direction","recommendedNextAction":"Ask for the preferred target behavior.","question":"Which behavior should Strada preserve?","options":["Keep current flow","Use the new flow"],"recommendedOption":"Use the new flow"}
```"#));
    let decision = sanitize_clarification_review_decision(parsed.as_ref())
        .unwrap()
        .unwrap();

    assert_eq!(decision.decision, Some(Value::from("ask_user")));
    assert_eq!(
        decision.question,
        Some(js("Which behavior should Strada preserve?"))
    );
    assert_eq!(
        decision.options,
        Some(vec![js("Keep current flow"), js("Use the new flow")])
    );
    let prompt = format_clarification_prompt(Some(&decision)).unwrap();
    assert!(has(&prompt, "1. Keep current flow"));
}

#[test]
fn builds_an_internal_continuation_gate_when_clarification_should_stay_inside_strada() {
    let evidence = evidence(
        "Fix the level editor crash.",
        &[("list_directory", "Listed Assets/Game/Levels")],
        None,
    );

    let gate = build_clarification_continuation_gate(
        &evidence,
        Some(&ClarificationReviewDecision {
            decision: Some(Value::from("internal_continue")),
            reason: Some(js("The task remains locally inspectable.")),
            recommended_next_action: Some(js(
                "Read the relevant assets and editor logs before asking the user anything else.",
            )),
            blocking_type: None,
            question: None,
            options: None,
            recommended_option: None,
        }),
    );

    assert!(has(&gate, "[CLARIFICATION REVIEW REQUIRED]"));
    assert!(has(&gate, "The task remains locally inspectable."));
    assert!(has(&gate, "Read the relevant assets and editor logs"));
}

#[test]
fn only_runs_clarification_review_for_drafts_that_structurally_look_user_facing() {
    let runs = |draft: &str| should_run_clarification_review(&js(draft)).unwrap();
    assert!(!runs("Execution verified."));
    assert!(runs("Clarify the objective you want me to act on."));
    assert!(runs("Please share the crash log so I can continue."));
    assert!(runs("Should I continue with the refactor?"));
    assert!(runs("Want me to install the package now?"));

    let signals = analyze_clarification_draft(&js("A) Fix the bug\nB) Add a feature")).unwrap();
    assert!(signals.enumerates_choices);
    assert!(runs("A) Fix the bug\nB) Add a feature"));
}

/// Not in the original's tests: an option that is a list is joined unit by unit, a lone
/// surrogate kept.
#[test]
fn an_option_that_is_a_list_keeps_its_units() {
    let reply = js(r#"{"options":[["a\ud83d",null,1e21,["\ud800"]],{"b":1}]}"#);
    let parsed = parse_clarification_review_decision(&reply);
    let decision = sanitize_clarification_review_decision(parsed.as_ref())
        .unwrap()
        .unwrap();
    let units: Vec<u16> = "a"
        .encode_utf16()
        .chain([0xd83d])
        .chain(",,1e+21,".encode_utf16())
        .chain([0xd800])
        .collect();
    assert_eq!(
        decision.options.unwrap(),
        [JsString::from_units(units), js("[object Object]")]
    );
}
