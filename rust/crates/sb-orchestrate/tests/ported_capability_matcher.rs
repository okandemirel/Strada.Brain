//! `supervisor/__tests__/capability-matcher.test.ts`.

#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_contracts::goals::types::{GoalNode, GoalStatus};
use sb_goals::supervisor::supervisor_types::{CapabilityProfile, CapabilityTag, Preference};
use sb_orchestrate::supervisor::capability_matcher::CapabilityMatcher;
use sb_testkit::tests::helpers::usage_ledger_harness::{ScriptedReply, scripted_provider};

fn node(task: &str, id: &str) -> GoalNode {
    GoalNode {
        id: id.to_owned(),
        parent_id: None,
        task: task.into(),
        depends_on: Vec::new(),
        depth: 0.0,
        status: GoalStatus::Pending,
        result: None,
        error: None,
        created_at: 0.0,
        updated_at: 0.0,
        started_at: None,
        completed_at: None,
        retry_count: None,
        redecomposition_count: None,
        review_status: None,
        review_iterations: None,
    }
}

fn heuristic(task: &str) -> CapabilityProfile {
    CapabilityMatcher::new(None).match_heuristic(&node(task, "goal_1"))
}

fn has(profile: &CapabilityProfile, tag: CapabilityTag) -> bool {
    profile.primary.contains(&tag)
}

#[test]
fn detects_vision_from_image_keywords() {
    let profile = heuristic("Process uploaded image and generate thumbnail");
    assert!(has(&profile, CapabilityTag::Vision));
    assert!(profile.confidence >= 0.7);
}

#[test]
fn detects_reasoning_from_analysis_keywords() {
    let profile = heuristic("Analyze and debug the authentication flow");
    assert!(has(&profile, CapabilityTag::Reasoning));
}

#[test]
fn detects_code_gen_from_implementation_keywords() {
    let profile = heuristic("Implement user registration endpoint");
    assert!(has(&profile, CapabilityTag::CodeGen));
}

#[test]
fn detects_speed_preference_from_quick_keywords() {
    assert_eq!(
        heuristic("Quick lint check on the file").preference,
        Preference::Speed
    );
}

#[test]
fn detects_quality_preference_from_critical_keywords() {
    assert_eq!(
        heuristic("Security review of the production auth code").preference,
        Preference::Quality
    );
}

#[test]
fn returns_low_confidence_for_ambiguous_tasks() {
    assert!(heuristic("Handle the data processing step").confidence < 0.7);
}

#[test]
fn returns_high_confidence_with_multiple_matches() {
    let profile = heuristic("Implement and build the new code feature with refactoring");
    assert!(profile.confidence >= 0.9);
}

#[test]
fn detects_multiple_primary_capabilities() {
    let profile = heuristic("Analyze the uploaded screenshot and debug the visual layout");
    assert!(has(&profile, CapabilityTag::Vision));
    assert!(has(&profile, CapabilityTag::Reasoning));
}

#[test]
fn detects_cost_preference() {
    assert_eq!(
        heuristic("Do a simple straightforward config change").preference,
        Preference::Cost
    );
}

#[test]
fn defaults_to_code_gen_when_no_signals_match() {
    assert!(has(&heuristic("Handle the thing"), CapabilityTag::CodeGen));
}

#[test]
fn processes_multiple_nodes_skips_llm_for_high_confidence() {
    sb_rt::run(async {
        let matcher = Rc::new(CapabilityMatcher::new(None));
        let nodes = vec![
            node("Implement login endpoint", "goal_1"),
            node("Analyze the debug trace carefully", "goal_2"),
        ];
        let results = matcher.match_nodes(nodes, None).await;
        assert_eq!(results.len(), 2);
        assert!(has(&results[0].capability_profile, CapabilityTag::CodeGen));
        assert!(has(
            &results[1].capability_profile,
            CapabilityTag::Reasoning
        ));
    })
    .unwrap();
}

#[test]
fn assigns_default_profile_when_no_signals_match_and_no_triage_provider() {
    sb_rt::run(async {
        let matcher = Rc::new(CapabilityMatcher::new(None));
        let results = matcher
            .match_nodes(vec![node("Do the thing", "goal_1")], None)
            .await;
        assert!(has(&results[0].capability_profile, CapabilityTag::CodeGen));
        assert_eq!(
            results[0].capability_profile.preference,
            Preference::Quality
        );
    })
    .unwrap();
}

#[test]
fn uses_triage_provider_for_ambiguous_nodes_when_available() {
    sb_rt::run(async {
        let provider = Rc::new(scripted_provider(
            "groq",
            vec![ScriptedReply::Reply {
                text: r#"[{"capabilities": ["reasoning", "tool-use"], "preference": "speed"}]"#
                    .into(),
                usage: None,
            }],
            false,
        ));
        let matcher = Rc::new(CapabilityMatcher::new(Some(provider.clone())));
        let results = matcher
            .match_nodes(vec![node("Do the ambiguous thing", "goal_1")], None)
            .await;
        assert!(!provider.calls().is_empty());
        assert!(has(
            &results[0].capability_profile,
            CapabilityTag::Reasoning
        ));
    })
    .unwrap();
}
