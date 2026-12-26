//! `selection/seat-price.test.ts`: the real model intelligence service, fed by the original's
//! local feed, and read back through the cost model.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::Sync;
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_providers::agents::providers::model_intelligence::{
    InitializeModelIntelligenceOptions, ModelIntelligenceService, ModelIntelligenceServiceOptions,
};
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::opencode::{OPENCODE_GO_BASE_URL, OPENCODE_ZEN_BASE_URL};
use sb_providers::agents::providers::provider_knowledge::get_provider_intelligence_snapshot;
use sb_providers::agents::providers::provider_registry::*;
use sb_providers::common::cli_process::SyncResult;
use sb_replay::TempDir;
use sb_rt::{Task, start};
use sb_values::common::cost_model::{CostRateSource, mark_provider_flat_fee, resolve_cost_rates};

const MODELS_DEV: &str = r#"{
"anthropic":{"models":{
"seed-large":{"id":"seed-large","limit":{"context":100000},"cost":{"input":3,"output":15}},
"seed-maker-only":{"id":"seed-maker-only","limit":{"context":100000},"cost":{"input":3,"output":15}}}},
"opencode":{"models":{"seed-large":{"id":"seed-large","limit":{"context":100000},"cost":{"input":1,"output":5}}}},
"opencode-go":{"models":{"seed-large":{"id":"seed-large","limit":{"context":100000},"cost":{"input":0.5,"output":2}}}},
"google":{"models":{"seed-bloom":{"id":"seed-bloom","limit":{"context":100000},"cost":{"input":0.3,"output":2.5}}}},
"moonshotai":{"models":{"seed-root":{"id":"seed-root","limit":{"context":100000},"cost":{"input":0.6,"output":2.5}}}}
}"#;

fn ready<T: Clone + 'static>(value: T) -> Task<T> {
    start(async move { value })
}

struct Once(RefCell<Option<Vec<u8>>>);

impl BodyStream for Once {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        ready(Ok(self.0.borrow_mut().take()))
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        ready(Ok(()))
    }
}

/// `fetch`: models.dev answers, everything else is offline.
struct Feeds;

impl Fetch for Feeds {
    fn fetch(&self, url: &str, _init: RequestInit) -> Task<Result<Response, Thrown>> {
        if !url.contains("models.dev") {
            return ready(Err(Thrown::named("Error", "offline")));
        }
        let body = Once(RefCell::new(Some(MODELS_DEV.as_bytes().to_vec())));
        ready(Ok(Response::new(
            200.0,
            Headers::new(),
            Some(Rc::new(body) as Rc<dyn BodyStream>),
        )))
    }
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

/// The `beforeEach` and the `afterEach` around one case.
fn with_service(case: impl FnOnce(&ModelIntelligenceService) + 'static) {
    static LOGS: std::sync::OnceLock<TempDir> = std::sync::OnceLock::new();
    let logs = LOGS.get_or_init(|| TempDir::new().unwrap());
    sb_log::create_logger("error", &logs.join("test.log")).unwrap();
    let dir = TempDir::new().unwrap();
    let sources = dir.join("no-sources.json");
    let db = dir.join("models.db");
    sb_rt::run(async move {
        opencode_seat(Some(OPENCODE_ZEN_BASE_URL));
        let service = ModelIntelligenceService::new(ModelIntelligenceServiceOptions {
            provider_sources_path: Some(sources),
            http: Some(Rc::new(Feeds)),
            ..ModelIntelligenceServiceOptions::default()
        });
        service
            .clone()
            .initialize(db, InitializeModelIntelligenceOptions::default())
            .await
            .unwrap();
        case(&service);
        service.shutdown();
    })
    .unwrap();
}

fn rates(provider: &str, model: &str) -> (f64, f64, CostRateSource) {
    let got = resolve_cost_rates(provider, Some(model));
    (got.input, got.output, got.source)
}

fn pair(service: &ModelIntelligenceService, seat: &str, model: &str) -> Option<(f64, f64)> {
    service
        .get_seat_price(seat, model)
        .map(|r| (r.input, r.output))
}

fn economics(service: &ModelIntelligenceService, model: &str) -> (Option<f64>, Option<f64>) {
    let snapshot = get_provider_intelligence_snapshot(
        "opencode",
        Some(model),
        Some(service),
        None,
        None,
        None,
    );
    (
        snapshot.economics.input_price_per_million,
        snapshot.economics.output_price_per_million,
    )
}

#[test]
fn a_gateway_seat_takes_its_own_feed_provider_s_row_a_direct_seat_the_maker_s() {
    with_service(|_| {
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
    });
}

#[test]
fn an_opencode_seat_on_the_go_endpoint_takes_the_opencode_go_row() {
    with_service(|_| {
        opencode_seat(Some(OPENCODE_GO_BASE_URL));
        let (input, output, _) = rates("opencode", "seed-large");
        assert_eq!((input, output), (0.5, 2.0));
        opencode_seat(Some(OPENCODE_ZEN_BASE_URL));
    });
}

#[test]
fn a_provider_built_without_a_base_url_does_not_move_a_go_seat_back_to_zen() {
    with_service(|_| {
        opencode_seat(Some(OPENCODE_GO_BASE_URL));
        opencode_seat(None);
        let (input, output, _) = rates("opencode", "seed-large");
        assert_eq!((input, output), (0.5, 2.0));
        opencode_seat(Some(OPENCODE_ZEN_BASE_URL));
    });
}

#[test]
fn with_no_row_for_the_gateway_the_price_is_unknown_not_the_maker_s() {
    with_service(|service| {
        assert_eq!(pair(service, "opencode", "seed-maker-only"), None);
        // Billing keeps the seat's own table rate, and routing reads no price.
        assert_eq!(
            rates("opencode", "seed-maker-only"),
            (0.6, 3.0, CostRateSource::Table)
        );
        assert_eq!(economics(service, "seed-maker-only"), (None, None));
        assert_eq!(economics(service, "seed-large"), (Some(1.0), Some(5.0)));
    });
}

#[test]
fn a_seat_the_feed_spells_differently_still_finds_its_rows() {
    with_service(|service| {
        assert_eq!(pair(service, "gemini", "seed-bloom"), Some((0.3, 2.5)));
        assert_eq!(pair(service, "kimi", "seed-root"), Some((0.6, 2.5)));
    });
}

#[test]
fn a_free_id_is_free_on_any_seat_and_a_declared_model_no_feed_lists_keeps_its_hand_written_price() {
    with_service(|service| {
        assert_eq!(
            pair(service, "opencode", "seed-large-free"),
            Some((0.0, 0.0))
        );
        assert_eq!(pair(service, "opencode2", "qwen3.6-plus"), Some((0.6, 3.0)));
        assert_eq!(
            pair(service, "claude", "claude-haiku-4-5-20251001"),
            Some((1.0, 5.0))
        );
        assert_eq!(pair(service, "openrouter", "claude-haiku-4-5"), None);
    });
}

#[test]
fn the_lookup_goes_with_the_service() {
    with_service(|service| {
        service.shutdown();
        assert_eq!(
            rates("claude", "seed-large"),
            (3.0, 15.0, CostRateSource::Table)
        );
        assert_eq!(
            rates("kimi", "seed-root"),
            (0.7, 1.4, CostRateSource::Table)
        );
    });
}

#[test]
fn a_flat_fee_account_costs_nothing_whatever_its_model_lists_at_under_its_label_too() {
    with_service(|_| {
        mark_provider_flat_fee("kimi");
        for seat in ["kimi", "Kimi (Moonshot)"] {
            let (input, output, _) = rates(seat, "seed-root");
            assert_eq!((input, output), (0.0, 0.0), "{seat}");
        }
    });
}
