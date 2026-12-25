//! `selection/seat-price.test.ts`. The original feeds the model intelligence service and reads
//! the price back through the cost model; the service is a later unit's, so its lookup is stood
//! in for by `seat_price` over the feed rows as the service would store them.
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::HashMap;
use std::rc::Rc;

use common::Sync;
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::opencode::{OPENCODE_GO_BASE_URL, OPENCODE_ZEN_BASE_URL};
use sb_providers::agents::providers::provider_registry::*;
use sb_providers::agents::providers::selection::model_facts::ModelFacts;
use sb_providers::agents::providers::selection::seat_price::{DeclaredRow, seat_price};
use sb_providers::common::cli_process::SyncResult;
use sb_values::common::cost_model::{
    CostRateSource, ModelRates, install_model_price_lookup, mark_provider_flat_fee,
    resolve_cost_rates,
};

/// The rows of the feed, under the registry's spelling of each provider.
const FEED: [(&str, &str, f64, f64); 6] = [
    ("claude", "seed-large", 3.0, 15.0),
    ("claude", "seed-maker-only", 3.0, 15.0),
    ("opencode", "seed-large", 1.0, 5.0),
    ("opencode-go", "seed-large", 0.5, 2.0),
    ("gemini", "seed-bloom", 0.3, 2.5),
    ("kimi", "seed-root", 0.6, 2.5),
];

/// The two rows of the static catalog the cases read.
fn declared(id: &str) -> Option<DeclaredRow> {
    let (provider, input, output) = match id {
        "qwen3.6-plus" => ("opencode", 0.6, 3.0),
        "claude-haiku-4-5" => ("claude", 1.0, 5.0),
        _ => return None,
    };
    Some(DeclaredRow {
        provider: provider.to_owned(),
        input_price_per_million: Some(input),
        output_price_per_million: Some(output),
    })
}

/// `service.getSeatPrice`.
fn price(seat: &str, model: &str) -> Option<ModelRates> {
    let feed: HashMap<(&str, &str), (f64, f64)> = FEED
        .iter()
        .map(|&(p, m, input, output)| ((p, m), (input, output)))
        .collect();
    let facts = move |provider: &str, id: &str| {
        feed.get(&(provider, id))
            .map(|&(input, output)| ModelFacts {
                input_price_per_million: Some(input),
                output_price_per_million: Some(output),
                ..ModelFacts::default()
            })
    };
    seat_price(seat, model, &facts, &declared)
}

/// `createProvider` for an OpenCode seat at `base_url`.
fn opencode_seat(base_url: Option<&str>) {
    let config = ProviderConfig {
        name: "opencode".to_owned(),
        credential: ProviderCredential {
            api_key: Some(["sk-", "seat-price"].concat()),
            ..ProviderCredential::default()
        },
        base_url: base_url.map(str::to_owned),
        ..ProviderConfig::default()
    };
    let deps = ProviderDeps {
        env: Default::default(),
        spawn_sync: Rc::new(Sync::returning(SyncResult::default())),
        ..ProviderDeps::default()
    };
    create_provider(&config, &deps).unwrap();
}

/// The `beforeEach`: the endpoint and the lookup are the thread's, and each test has its own.
fn service() -> impl Fn() {
    opencode_seat(Some(OPENCODE_ZEN_BASE_URL));
    install_model_price_lookup(Rc::new(price))
}

fn rates(provider: &str, model: &str) -> (f64, f64, CostRateSource) {
    let got = resolve_cost_rates(provider, Some(model));
    (got.input, got.output, got.source)
}

fn pair(seat: &str, model: &str) -> Option<(f64, f64)> {
    price(seat, model).map(|r| (r.input, r.output))
}

#[test]
fn a_gateway_seat_takes_its_own_feed_provider_s_row_a_direct_seat_the_maker_s() {
    let _lookup = service();
    assert_eq!(
        rates("claude", "seed-large"),
        (3.0, 15.0, CostRateSource::Model)
    );
    for seat in ["opencode", "opencode2", "OpenCode (Zen/Go)"] {
        assert_eq!(
            rates(seat, "seed-large"),
            (1.0, 5.0, CostRateSource::Model),
            "{seat}"
        );
    }
}

#[test]
fn an_opencode_seat_on_the_go_endpoint_takes_the_opencode_go_row() {
    let _lookup = service();
    opencode_seat(Some(OPENCODE_GO_BASE_URL));
    let (input, output, _) = rates("opencode", "seed-large");
    assert_eq!((input, output), (0.5, 2.0));
}

#[test]
fn a_provider_built_without_a_base_url_does_not_move_a_go_seat_back_to_zen() {
    let _lookup = service();
    opencode_seat(Some(OPENCODE_GO_BASE_URL));
    opencode_seat(None);
    let (input, output, _) = rates("opencode", "seed-large");
    assert_eq!((input, output), (0.5, 2.0));
}

#[test]
fn with_no_row_for_the_gateway_the_price_is_unknown_not_the_maker_s() {
    let _lookup = service();
    assert_eq!(pair("opencode", "seed-maker-only"), None);
    // Billing keeps the seat's own table rate.
    assert_eq!(
        rates("opencode", "seed-maker-only"),
        (0.6, 3.0, CostRateSource::Table)
    );
}

#[test]
fn a_seat_the_feed_spells_differently_still_finds_its_rows() {
    let _lookup = service();
    assert_eq!(pair("gemini", "seed-bloom"), Some((0.3, 2.5)));
    assert_eq!(pair("kimi", "seed-root"), Some((0.6, 2.5)));
}

#[test]
fn a_free_id_is_free_on_any_seat_and_a_declared_model_no_feed_lists_keeps_its_hand_written_price() {
    let _lookup = service();
    assert_eq!(pair("opencode", "seed-large-free"), Some((0.0, 0.0)));
    assert_eq!(pair("opencode2", "qwen3.6-plus"), Some((0.6, 3.0)));
    assert_eq!(
        pair("claude", "claude-haiku-4-5-20251001"),
        Some((1.0, 5.0))
    );
    assert_eq!(pair("openrouter", "claude-haiku-4-5"), None);
}

#[test]
fn the_lookup_goes_with_the_service() {
    let uninstall = service();
    uninstall();
    assert_eq!(
        rates("claude", "seed-large"),
        (3.0, 15.0, CostRateSource::Table)
    );
    assert_eq!(
        rates("kimi", "seed-root"),
        (0.7, 1.4, CostRateSource::Table)
    );
}

#[test]
fn a_flat_fee_account_costs_nothing_whatever_its_model_lists_at_under_its_label_too() {
    let _lookup = service();
    mark_provider_flat_fee("kimi");
    for seat in ["kimi", "Kimi (Moonshot)"] {
        let (input, output, _) = rates(seat, "seed-root");
        assert_eq!((input, output), (0.0, 0.0), "{seat}");
    }
}
