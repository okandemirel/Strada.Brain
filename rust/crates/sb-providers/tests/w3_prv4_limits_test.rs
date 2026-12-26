//! `selection/owner-limits.test.ts`, `selection/model-roster.test.ts` and
//! `selection/probe-seats.test.ts`.
#![allow(clippy::unwrap_used, clippy::float_cmp)]

mod common;
#[path = "common/w3_prv4_selection.rs"]
mod selection;

use std::rc::Rc;

use common::isolated;
use sb_config::config::config_types::types::providers::OpenAiAuthMode;
use sb_config::config::model_selection_settings::{
    ModelPin, ModelSelectionConfig, ModelSelectionMode,
};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ServedModel, UserContent, UserMessage,
};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::JsString;
use sb_providers::agents::providers::provider_registry::{
    ProviderConfig, ProviderCredential, create_provider,
};
use sb_providers::agents::providers::selection::model_roster::{DAY_MS, ProbeCheck, ProbeVerdict};
use sb_providers::agents::providers::selection::owner_limits::{OwnerLimits, OwnerLimitsDeps};
use sb_providers::agents::providers::selection::probe_seats::{SeatManager, probe_seats};
use sb_replay::TempDir;
use sb_values::common::cost_model::ModelRates;
use selection::*;

// ── owner-limits.test.ts ────────────────────────────────────────────────────

fn settings(pins: &[(&str, &str)], exclude: &[&str]) -> ModelSelectionConfig {
    ModelSelectionConfig {
        mode: ModelSelectionMode::Auto,
        pins: pins
            .iter()
            .map(|(seat, model)| ModelPin {
                seat: (*seat).to_owned(),
                model: (*model).to_owned(),
            })
            .collect(),
        exclude: exclude.iter().map(|e| (*e).to_owned()).collect(),
        price_ceiling: None,
        probes_per_day: 3.0,
    }
}

fn limits(exclude: &str) -> OwnerLimits {
    OwnerLimits::new(OwnerLimitsDeps {
        settings: settings(&[], &[exclude]),
        seats: Seats::of(&[]),
        configured_specs: Vec::new(),
        price: Rc::new(|_, _| None),
    })
}

#[test]
fn model_exclude_excludes_however_it_is_written() {
    for (pattern, seat, model) in [
        ("lantern-next", "opencode", "lantern-next"),
        ("opencode/lantern-next", "opencode", "lantern-next"),
        ("opencode:opencode/lantern-next", "opencode", "lantern-next"),
        ("lantern-next", "opencode", "opencode/lantern-next"),
        ("opencode:lantern-next", "opencode", "opencode/lantern-next"),
        ("opencode/lantern-*", "opencode2", "lantern-next"),
        ("anthropic:lantern-next", "claude", "lantern-next"),
    ] {
        assert!(
            limits(pattern).excluded(seat, model),
            "{pattern} excludes {seat}'s {model}"
        );
    }
}

#[test]
fn model_exclude_leaves_other_models() {
    for (pattern, seat, model) in [
        ("opencode:lantern-next", "opencode2", "lantern-next"),
        ("opencode/lantern-next", "kimi", "lantern-next"),
        ("lantern", "opencode", "lantern-next"),
    ] {
        assert!(
            !limits(pattern).excluded(seat, model),
            "{pattern} leaves {seat}'s {model}"
        );
    }
}

const FREE: ModelRates = ModelRates {
    input: 0.0,
    output: 0.0,
};

fn owner(configured_model: &str, specs: &[&str], pins: &[(&str, &str)]) -> OwnerLimits {
    OwnerLimits::new(OwnerLimitsDeps {
        settings: settings(pins, &[]),
        seats: Seats::of(&[("opencode", configured_model)]),
        configured_specs: specs.iter().map(|s| (*s).to_owned()).collect(),
        price: Rc::new(|_, _| Some(FREE)),
    })
}

fn refusal(limits: &OwnerLimits, id: &str) -> Option<&'static str> {
    let entry = ServedModel {
        id: id.to_owned(),
        r#type: None,
        created_at: None,
        context_window: None,
        max_output: None,
        status: None,
    };
    limits.refusal("opencode", &entry, Some(FREE), 5.0)
}

#[test]
fn refuses_a_found_free_model_when_every_configured_model_is_paid() {
    let limits = owner("harbor-paid", &[], &[]);
    assert_eq!(
        refusal(&limits, "lantern-free"),
        Some("free tier, and no free model is configured")
    );
    assert_eq!(refusal(&limits, "lantern-next"), None);
}

#[test]
fn allows_it_once_the_owner_runs_a_free_model_himself_as_a_seats_model_or_a_stated_one() {
    assert_eq!(
        refusal(&owner("harbor-free", &[], &[]), "lantern-free"),
        None
    );
    assert_eq!(
        refusal(
            &owner("harbor-paid", &["opencode:harbor-free"], &[]),
            "lantern-free"
        ),
        None
    );
}

#[test]
fn allows_a_free_model_the_owner_pinned_by_name() {
    let pinned = owner("harbor-paid", &[], &[("opencode", "lantern-free")]);
    assert_eq!(refusal(&pinned, "lantern-free"), None);
}

// ── model-roster.test.ts ────────────────────────────────────────────────────

fn ids(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|id| (*id).to_owned()).collect()
}

#[test]
fn keeps_what_it_learned_across_a_restart_and_through_a_model_leaving_the_list() {
    isolated(|| async {
        logger();
        let dir = TempDir::new().unwrap();
        let path = dir.join("restart.db");
        let first = roster_at(&path);
        first.sync("alpha", &ids(&["one", "two"]), 1.0).unwrap();
        first.start_attempt("alpha", "one", 2.0).unwrap();
        let passed = ProbeVerdict::Passed {
            response_format: Some(true),
        };
        first.record("alpha", "one", &passed, 3.0).unwrap();
        first.sync("alpha", &ids(&["two"]), 4.0).unwrap();
        assert_eq!(first.get("alpha", "one").unwrap().gone_at, Some(4.0));
        first.close();

        let second = roster_at(&path);
        second.sync("alpha", &ids(&["one", "two"]), 5.0).unwrap();
        let row = second.get("alpha", "one").unwrap();
        assert_eq!(row.state, "passed");
        assert_eq!(row.response_format, Some(true));
        assert_eq!(row.gone_at, None);
        assert_eq!(second.attempts_since(1.0).unwrap(), 1.0);
        second.close();
    });
}

#[test]
fn backs_off_1_2_4_and_then_30_days_while_not_measured_and_30_after_a_rejection() {
    isolated(|| async {
        logger();
        let roster = roster();
        roster.sync("alpha", &ids(&["one"]), 0.0).unwrap();
        let waits: Vec<f64> = [1.0, 2.0, 3.0, 4.0, 5.0]
            .into_iter()
            .map(|n| {
                let unmeasured = ProbeVerdict::Unmeasured {
                    reason: JsString::from("429"),
                    response_format: None,
                };
                roster.record("alpha", "one", &unmeasured, n).unwrap();
                (roster.get("alpha", "one").unwrap().next_attempt_at.unwrap() - n) / DAY_MS
            })
            .collect();
        assert_eq!(waits, [1.0, 2.0, 4.0, 30.0, 30.0]);

        let rejected = ProbeVerdict::Rejected {
            failed_check: ProbeCheck::Tool,
            reason: JsString::from("no call"),
            response_format: None,
        };
        roster.record("alpha", "one", &rejected, 9.0).unwrap();
        let row = roster.get("alpha", "one").unwrap();
        assert_eq!(row.failures, 0.0);
        assert_eq!(row.next_attempt_at, Some(9.0 + 30.0 * DAY_MS));
        roster.close();
    });
}

#[test]
fn knows_an_opencode_model_by_its_bare_id_and_by_its_namespaced_spelling() {
    isolated(|| async {
        logger();
        let roster = roster();
        roster.sync("opencode2", &ids(&["one"]), 0.0).unwrap();
        let passed = ProbeVerdict::Passed {
            response_format: Some(true),
        };
        roster.record("opencode2", "one", &passed, 1.0).unwrap();
        assert_eq!(
            roster.response_format("opencode2", "opencode/one"),
            Some(true)
        );
        assert_eq!(roster.response_format("opencode", "one"), None);
        roster.close();
    });
}

// ── probe-seats.test.ts ─────────────────────────────────────────────────────

struct NoSeats;

impl SeatManager for NoSeats {
    fn available_seats(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    fn allows_provider(&self, _: &str) -> bool {
        true
    }
}

fn subscription() -> ProviderCredential {
    ProviderCredential {
        openai_auth_mode: Some(OpenAiAuthMode::ChatgptSubscription),
        openai_subscription_access_token: Some(["sk-", "test-subscription"].concat()),
        openai_subscription_account_id: Some("account".to_owned()),
        ..ProviderCredential::default()
    }
}

async fn ask_hi(provider: Rc<dyn IAIProvider>) {
    let hi = ConversationMessage::User(UserMessage {
        content: UserContent::Text(JsString::from("hi")),
    });
    let _ = provider
        .chat(&JsString::from("s"), vec![hi], Vec::new(), None)
        .await;
}

fn model_of(http: &Endpoint, call: usize) -> String {
    http.bodies.borrow()[call]
        .get("model")
        .and_then(sb_js::json::Value::as_str)
        .unwrap()
        .to_string_lossy()
}

#[test]
fn asks_for_the_model_being_probed_not_the_seats_pinned_one() {
    isolated(|| async {
        logger();
        let http = endpoint(|_, _| Some(FakeReply::refused(400, "refused")));
        let seats = probe_seats(
            Rc::new(NoSeats),
            vec![("openai".to_owned(), subscription())],
            Vec::new(),
            deps(&http, &[("OPENAI_MODEL", "gpt-pinned")]),
        );

        let built = seats.create("openai", "gpt-listed").unwrap();
        ask_hi(built.provider).await;

        let asked = model_of(&http, 0);
        assert_eq!(asked, "gpt-listed");

        // The pin is live: a seat not told that the model is listed sends the pinned one.
        let pinned = ProviderConfig {
            name: "openai".to_owned(),
            credential: subscription(),
            model: Some("gpt-listed".to_owned()),
            ..ProviderConfig::default()
        };
        let world = deps(&http, &[("OPENAI_MODEL", "gpt-pinned")]);
        ask_hi(create_provider(&pinned, &world).unwrap()).await;
        assert_eq!(model_of(&http, 1), "gpt-pinned");
    });
}
