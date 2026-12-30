//! `supervisor/capability-matcher-usage.test.ts`: the capability triage call bills the run that
//! asked for it.

#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_contracts::goals::types::{GoalNode, GoalStatus};
use sb_goals::supervisor::supervisor_types::{CapabilitySource, CapabilityTag, Preference};
use sb_orchestrate::supervisor::capability_matcher::CapabilityMatcher;
use sb_testkit::tests::helpers::usage_ledger_harness::{
    Counted, ScriptedProvider, ScriptedReply, install_usage_ledger_harness, scripted_provider,
    usage,
};

const TRIAGE_REPLY: &str = r#"[{"capabilities":["reasoning"],"preference":"cost"}]"#;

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

/// No keyword signal at all: the node goes to triage.
fn ambiguous(id: &str) -> GoalNode {
    node("Make the thing nicer for the people who use it", id)
}

fn triage() -> Rc<ScriptedProvider> {
    Rc::new(scripted_provider(
        "groq",
        vec![ScriptedReply::Reply {
            text: TRIAGE_REPLY.into(),
            usage: Some(usage(640.0, 90.0)),
        }],
        false,
    ))
}

fn matcher(provider: &Rc<ScriptedProvider>) -> Rc<CapabilityMatcher> {
    Rc::new(CapabilityMatcher::new(Some(provider.clone())))
}

/// The original mocks the logger; here one is made.
fn world(body: impl Future<Output = ()> + 'static) {
    let dir = sb_replay::TempDir::new().unwrap();
    sb_log::create_logger("error", &dir.join("test.log")).unwrap();
    sb_rt::run(body).unwrap();
}

fn billed() -> Counted {
    Counted {
        input: 640.0,
        output: 90.0,
        daily_tokens: 730.0,
    }
}

#[test]
fn the_triage_reply_reaches_the_runs_on_usage_once_and_the_counters_once() {
    world(async {
        let harness = install_usage_ledger_harness().unwrap();
        let provider = triage();
        let run = harness.run_sink();
        let tagged = matcher(&provider)
            .match_nodes(vec![ambiguous("n1")], Some(run.on_usage.clone()))
            .await;
        assert_eq!(provider.calls().len(), 1);
        assert_eq!(
            tagged[0].capability_profile.source,
            CapabilitySource::LlmTriage
        );
        let events = run.events.borrow();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].provider, "groq");
        assert_eq!(events[0].input_tokens, 640.0);
        assert_eq!(events[0].output_tokens, 90.0);
        assert_eq!(harness.counted(), billed());
        assert!(harness.booked().is_empty());
        harness.uninstall();
    });
}

#[test]
fn with_no_run_handed_in_the_counters_still_count_and_the_matching_is_unchanged() {
    world(async {
        let harness = install_usage_ledger_harness().unwrap();
        let provider = triage();
        let tagged = matcher(&provider)
            .match_nodes(vec![ambiguous("n1")], None)
            .await;
        let profile = &tagged[0].capability_profile;
        assert_eq!(profile.primary, vec![CapabilityTag::Reasoning]);
        assert_eq!(profile.preference, Preference::Cost);
        assert_eq!(profile.source, CapabilitySource::LlmTriage);
        assert_eq!(harness.counted(), billed());
        harness.uninstall();
    });
}

#[test]
fn a_node_the_heuristic_finalizes_makes_no_triage_call_and_bills_nothing() {
    world(async {
        let harness = install_usage_ledger_harness().unwrap();
        let provider = triage();
        let run = harness.run_sink();
        let clear = node("Implement and refactor the login module", "n2");
        matcher(&provider)
            .match_nodes(vec![clear], Some(run.on_usage.clone()))
            .await;
        assert!(provider.calls().is_empty());
        assert!(run.events.borrow().is_empty());
        assert_eq!(
            harness.counted(),
            Counted {
                input: 0.0,
                output: 0.0,
                daily_tokens: 0.0
            }
        );
        harness.uninstall();
    });
}
