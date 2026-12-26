//! `selection/routing-info.test.ts`.
#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/w3_prv4_selection.rs"]
mod selection;

use sb_config::config::model_selection_settings::ModelSelectionMode;
use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    RoutingDecision, TaskClassification, TaskComplexity, TaskCriticality, TaskType,
};
use sb_providers::agents::providers::selection::model_selector::{ActiveInfo, AvailableProvider};
use sb_providers::agents::providers::selection::model_verdicts::{ModelRecord, record_of};
use sb_providers::agents::providers::selection::owner_limits::CeilingFrom;
use sb_providers::agents::providers::selection::roster_view::{
    RosterCandidate, RosterView, with_records,
};
use sb_providers::agents::providers::selection::routing_info::*;

struct Chats;

fn info_of(provider: &str, model: &str, mode: &str) -> ActiveInfo {
    ActiveInfo {
        provider_name: Some(provider.to_owned()),
        model: Some(model.to_owned()),
        selection_mode: Some(mode.to_owned()),
    }
}

impl SeatModels for Chats {
    fn get_active_info(&self, key: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(Some(if key == "chooser-chat" {
            info_of("alpha", "lantern-picked", "strada-preference-bias")
        } else {
            info_of("beta", "other-1", "strada-hard-pin")
        }))
    }

    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok([("alpha", "lantern-1"), ("beta", "other-1")]
            .into_iter()
            .map(|(name, model)| AvailableProvider {
                name: name.to_owned(),
                default_model: Some(model.to_owned()),
            })
            .collect())
    }
}

fn decision() -> RoutingDecision {
    RoutingDecision {
        provider: "alpha".to_owned(),
        model: None,
        reason: "routed".to_owned(),
        task: TaskClassification {
            r#type: TaskType::Debugging,
            complexity: TaskComplexity::Moderate,
            criticality: TaskCriticality::Medium,
        },
        timestamp: 1.0,
        identity_key: None,
        shared: None,
        catalog_signal: None,
        replay_signal: None,
    }
}

fn candidate(seat: &str, model: &str, state: &str, price: Option<f64>) -> RosterCandidate {
    RosterCandidate {
        seat: seat.to_owned(),
        model: model.to_owned(),
        state: state.to_owned(),
        price,
        ..RosterCandidate::default()
    }
}

fn view() -> RosterView {
    RosterView {
        mode: ModelSelectionMode::Auto,
        price_ceiling: 12.0,
        ceiling_from: CeilingFrom::ModelPriceCeiling,
        probes_per_day: 3.0,
        probes_last_day: 0.0,
        pins: vec!["beta:other-1".to_owned()],
        seats: Vec::new(),
        candidates: vec![
            candidate("alpha", "lantern-1", "configured", Some(12.0)),
            RosterCandidate {
                benched_until: Some(5.0),
                ..candidate("opencode", "opencode/lantern-2", "passed", None)
            },
            candidate("alpha", "lantern-3", "gone", None),
        ],
        records: None,
    }
}

fn text(
    identity: &str,
    decisions: &[RoutingDecision],
    roster: Option<&RosterView>,
) -> Option<String> {
    routing_info_text(&RoutingInfo {
        identity_key: identity,
        seats: Some(&Chats),
        decisions,
        execution_traces: &[],
        phase_outcomes: &[],
        phase_scores: &[],
        artifacts: &[],
        roster,
    })
    .unwrap()
    .map(|t| t.to_string_lossy())
}

// ── the model of a routing decision ─────────────────────────────────────────

fn model_of(decision: &RoutingDecision, identity: &str) -> Option<String> {
    decision_model(
        &decision.provider,
        decision.model.as_deref(),
        decision.identity_key.as_deref(),
        Some(&Chats),
        identity,
    )
    .unwrap()
}

#[test]
fn is_the_one_a_substitution_named() {
    let named = RoutingDecision {
        model: Some("lantern-new".to_owned()),
        ..decision()
    };
    assert_eq!(
        model_of(&named, "chooser-chat").as_deref(),
        Some("lantern-new")
    );
}

#[test]
fn is_otherwise_the_identitys_own_choice_on_that_seat_under_any_spelling_of_the_seat() {
    let spelled = RoutingDecision {
        provider: "Alpha".to_owned(),
        ..decision()
    };
    assert_eq!(
        model_of(&spelled, "chooser-chat").as_deref(),
        Some("lantern-picked")
    );
    let owned = RoutingDecision {
        identity_key: Some("chooser-chat".to_owned()),
        ..decision()
    };
    assert_eq!(
        model_of(&owned, "someone-else").as_deref(),
        Some("lantern-picked")
    );
}

#[test]
fn is_otherwise_the_seats_configured_model_and_nothing_for_a_seat_that_is_not_there() {
    assert_eq!(
        model_of(&decision(), "someone-else").as_deref(),
        Some("lantern-1")
    );
    let gamma = RoutingDecision {
        provider: "gamma".to_owned(),
        ..decision()
    };
    assert_eq!(model_of(&gamma, "someone-else"), None);
}

// ── /routing info ───────────────────────────────────────────────────────────

#[test]
fn says_the_mode_the_ceiling_the_pins_and_the_counts_per_state_with_no_decision_recorded() {
    let text = text("chooser-chat", &[], Some(&view())).unwrap();

    for part in [
        "Mode: `auto`",
        "`$12` per million tokens (from MODEL_PRICE_CEILING)",
        "`beta:other-1` (MODEL_PINS; remove the entry to undo)",
        "Models: configured 1, found 0, passed 1, rejected 0, unmeasured 0, gone 1, benched 1",
    ] {
        assert!(text.contains(part), "{part} in {text}");
    }
    assert!(!text.contains("/model reset"));
}

#[test]
fn tells_a_pinned_chat_how_to_undo_its_pin() {
    let text = text("pinned-chat", &[], Some(&view())).unwrap();
    assert!(
        text.contains("This chat is pinned to `beta` (model: `other-1`); undo with `/model reset`")
    );
}

#[test]
fn names_the_model_of_each_decision() {
    let text = text("chooser-chat", &[decision()], None).unwrap();
    assert!(text.contains("`debugging` -> `alpha` model=`lantern-picked` (routed)"));
}

#[test]
fn is_nothing_where_there_is_nothing_to_show() {
    assert_eq!(text("chooser-chat", &[], None), None);
}

// ── a candidate's record ────────────────────────────────────────────────────

#[test]
fn is_joined_to_it_though_the_list_spells_the_model_with_its_namespace() {
    let verdicts = record_of([true]);
    let record = ModelRecord {
        seat: "opencode".to_owned(),
        model: "lantern-2".to_owned(),
        kinds: vec![("debugging".to_owned(), verdicts)],
        pooled: verdicts,
    };
    let joined = with_records(view(), vec![record]);

    let kinds = joined.candidates[1].kinds.as_ref().unwrap();
    assert_eq!(kinds.len(), 1);
    assert_eq!((kinds[0].0.as_str(), kinds[0].1.n), ("debugging", 1.0));
    assert_eq!(joined.candidates[1].pooled.unwrap().n, 1.0);
    assert_eq!(joined.candidates[0], view().candidates[0]);
    assert_eq!(joined.records.unwrap().len(), 1);
}
