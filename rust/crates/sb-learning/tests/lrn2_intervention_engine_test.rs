//! `src/learning/intervention/intervention-engine.test.ts`. The mocked storage is a real one:
//! what `logIntervention` was called with is read back from the log.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn2_a;

use lrn2_a::with_storage;
use sb_contracts::learning::types::{
    Instinct, InstinctStatus, InstinctType, InterventionTier, TrustLevel,
};
use sb_learning::learning::intervention::intervention_engine::*;
use sb_learning::learning::intervention::intervention_types::{
    InterventionAction, InterventionResult,
};
use sb_learning::learning::storage::learning_storage::LearningStorage;

fn instinct(status: InstinctStatus, confidence: f64, trust: Option<TrustLevel>) -> Instinct {
    let mut made = lrn2_a::instinct("instinct_test_001", "test", "do something", confidence);
    made.r#type = InstinctType::ToolUsage;
    made.status = status;
    made.trust_level = trust;
    made
}

fn with_engine<F>(test: F)
where
    F: FnOnce(InterventionEngine, LearningStorage) + 'static,
{
    with_storage(|storage| async move {
        test(InterventionEngine::new(storage.clone()), storage);
    });
}

fn evaluated(instincts: Vec<Instinct>, check: impl FnOnce(InterventionResult) + 'static) {
    with_engine(move |engine, _| check(engine.evaluate("some_tool", &instincts)));
}

/// One instinct gives `action`, and `tier` to its match.
fn gives(
    status: InstinctStatus,
    confidence: f64,
    trust: TrustLevel,
    action: InterventionAction,
    tier: InterventionTier,
) {
    let made = instinct(status, confidence, Some(trust));
    evaluated(vec![made], move |result| {
        assert_eq!(result.action, action);
        assert_eq!(result.matches[0].tier, Some(tier));
    });
}

fn excluded(status: InstinctStatus) {
    let made = instinct(status, 0.9, Some(TrustLevel::AutoEnabled));
    evaluated(vec![made], |result| {
        assert_eq!(result.action, InterventionAction::None);
        assert_eq!(result.matches.len(), 0);
    });
}

#[test]
fn should_return_enrich_passive_for_proposed_instincts_regardless_of_confidence() {
    let made = instinct(
        InstinctStatus::Proposed,
        0.95,
        Some(TrustLevel::AutoEnabled),
    );
    evaluated(vec![made], |result| {
        assert_eq!(result.action, InterventionAction::Enrich);
        assert_eq!(result.matches.len(), 1);
        assert_eq!(result.matches[0].tier, Some(InterventionTier::Passive));
    });
}

#[test]
fn should_return_auto_apply_for_permanent_auto_enabled_confidence_0_8() {
    gives(
        InstinctStatus::Permanent,
        0.9,
        TrustLevel::AutoEnabled,
        InterventionAction::AutoApply,
        InterventionTier::Auto,
    );
}

#[test]
fn should_cap_active_instincts_at_warn_tier_even_when_confidence_0_8() {
    gives(
        InstinctStatus::Active,
        0.95,
        TrustLevel::AutoEnabled,
        InterventionAction::Warn,
        InterventionTier::Warn,
    );
}

#[test]
fn should_exclude_deprecated_instincts() {
    excluded(InstinctStatus::Deprecated);
}

#[test]
fn should_exclude_evolved_instincts() {
    excluded(InstinctStatus::Evolved);
}

#[test]
fn should_return_highest_priority_action_from_multiple_instincts() {
    let mut warn = instinct(InstinctStatus::Active, 0.9, Some(TrustLevel::AutoEnabled));
    warn.id = "instinct_w1".to_owned();
    let mut suggest = instinct(InstinctStatus::Proposed, 0.5, Some(TrustLevel::AutoEnabled));
    suggest.id = "instinct_s1".to_owned();
    evaluated(vec![warn, suggest], |result| {
        assert_eq!(result.action, InterventionAction::Warn);
        assert_eq!(result.matches.len(), 2);
    });
}

#[test]
fn should_return_none_when_no_instincts_match() {
    evaluated(Vec::new(), |result| {
        assert_eq!(result.action, InterventionAction::None);
        assert_eq!(result.matches.len(), 0);
        assert_eq!(result.tool_name, "some_tool");
    });
}

#[test]
fn should_cap_action_by_trust_level_new_trust_gives_enrich_even_for_high_confidence_active() {
    gives(
        InstinctStatus::Active,
        0.7,
        TrustLevel::New,
        InterventionAction::Enrich,
        InterventionTier::Passive,
    );
}

#[test]
fn should_cap_action_by_trust_level_suggest_only_gives_max_suggest() {
    gives(
        InstinctStatus::Permanent,
        0.9,
        TrustLevel::SuggestOnly,
        InterventionAction::Suggest,
        InterventionTier::Suggest,
    );
}

#[test]
fn should_cap_action_by_trust_level_warn_enabled_gives_max_warn() {
    gives(
        InstinctStatus::Permanent,
        0.9,
        TrustLevel::WarnEnabled,
        InterventionAction::Warn,
        InterventionTier::Warn,
    );
}

#[test]
fn should_default_trust_level_to_new_when_missing() {
    let made = instinct(InstinctStatus::Permanent, 0.9, None);
    evaluated(vec![made], |result| {
        assert_eq!(result.action, InterventionAction::Enrich);
    });
}

/// The levels `advanceTrust` gives for each `(from, approvals, rejections, signal)`.
fn ladder(steps: Vec<(TrustLevel, f64, f64, TrustSignalKind, TrustLevel)>) {
    with_engine(move |engine, _| {
        for (from, approvals, rejections, signal, expected) in steps {
            let context = TrustContext {
                approvals,
                rejections,
                signal,
            };
            assert_eq!(
                engine.advance_trust(&from, &context),
                expected,
                "{context:?}"
            );
        }
    });
}

use TrustLevel::{AutoEnabled, New, SuggestOnly, WarnEnabled};
use TrustSignalKind::{Approval, Rejection};

#[test]
fn should_advance_new_suggest_only_on_first_approval() {
    ladder(vec![(New, 1.0, 0.0, Approval, SuggestOnly)]);
}

#[test]
fn should_stay_new_when_no_approvals() {
    ladder(vec![(New, 0.0, 0.0, Approval, New)]);
}

#[test]
fn should_advance_suggest_only_warn_enabled_with_3_approvals_and_0_rejections() {
    ladder(vec![(SuggestOnly, 3.0, 0.0, Approval, WarnEnabled)]);
}

#[test]
fn should_not_advance_suggest_only_warn_enabled_if_rejections_0() {
    ladder(vec![(SuggestOnly, 5.0, 1.0, Approval, SuggestOnly)]);
}

#[test]
fn should_not_advance_suggest_only_warn_enabled_if_approvals_3() {
    ladder(vec![(SuggestOnly, 2.0, 0.0, Approval, SuggestOnly)]);
}

#[test]
fn should_never_advance_a_learned_instinct_beyond_warn_enabled() {
    ladder(vec![
        (WarnEnabled, 10.0, 0.0, Approval, WarnEnabled),
        (WarnEnabled, 100.0, 0.0, Approval, WarnEnabled),
    ]);
}

#[test]
fn should_treat_a_learned_instinct_carrying_auto_enabled_as_warn_enabled() {
    ladder(vec![
        (AutoEnabled, 100.0, 0.0, Approval, WarnEnabled),
        (AutoEnabled, 9.0, 1.0, Rejection, SuggestOnly),
    ]);
}

#[test]
fn should_demote_one_step_on_a_rejection() {
    ladder(vec![
        (WarnEnabled, 9.0, 1.0, Rejection, SuggestOnly),
        (SuggestOnly, 9.0, 1.0, Rejection, New),
        (New, 0.0, 1.0, Rejection, New),
    ]);
}

#[test]
fn should_store_an_intervention_log_entry_with_correct_fields() {
    with_engine(|engine, storage| {
        engine
            .log_intervention("instinct_001", "bash", "warn", "applied", Some("user_42"))
            .unwrap();

        let logs = storage.get_intervention_logs(None, None).unwrap();
        assert_eq!(logs.len(), 1);
        let log = &logs[0];
        assert_eq!(log.instinct_id, "instinct_001");
        assert_eq!(log.tool_name, "bash");
        assert_eq!(log.tier, "warn");
        assert_eq!(log.action_taken, sb_js::JsString::from("applied"));
        assert_eq!(log.user_id.as_deref(), Some("user_42"));
        assert!(!log.id.is_empty());
        assert!(log.created_at > 0.0);
    });
}

#[test]
fn should_store_intervention_log_without_user_id_when_not_provided() {
    with_engine(|engine, storage| {
        engine
            .log_intervention("instinct_002", "read", "passive", "dismissed", None)
            .unwrap();

        let logs = storage.get_intervention_logs(None, None).unwrap();
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].user_id, None);
        assert_eq!(logs[0].instinct_id, "instinct_002");
    });
}
