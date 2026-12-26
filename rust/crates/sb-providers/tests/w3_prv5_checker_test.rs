//! What the unit's checker found: the cases of
//! `rust/fixtures/sb-providers/W3-PRV5/record-checker.ts`, and who keeps a running refresh
//! timer's owner alive.

mod common;
#[path = "common/replay_w3_prv5.rs"]
mod runner;

use std::cell::Cell;
use std::rc::Rc;

use sb_net::net::{Fetch, RequestInit, Response, Thrown};
use sb_providers::agents::providers::model_intelligence::*;
use sb_providers::agents::providers::provider_model_catalog::*;
use sb_replay::TempDir;
use sb_rt::{Task, date_now, run, sleep, start, use_virtual_time};
use sb_values::common::cost_model::{CostRateSource, resolve_cost_rates};

#[test]
fn the_checkers_cases_replay_equal() {
    runner::run_fixture("checker.json");
}

/// Bootstrap puts the intelligence service in the catalog's place at the provider manager; the
/// interval of the catalog goes on.
#[test]
fn a_catalog_nobody_holds_goes_on_refreshing() {
    let loads = Rc::new(Cell::new(0));
    let seen = loads.clone();
    run(async move {
        use_virtual_time();
        let load: Load = Rc::new(move |_| {
            loads.set(loads.get() + 1);
            start(async { Ok(Vec::new()) })
        });
        let catalog = ProviderModelCatalog::new(ProviderModelCatalogOptions {
            load,
            now: Rc::new(date_now),
            ttl_ms: 1.0,
            persist: None,
            set_interval: None,
        });
        catalog.start_auto_refresh(100.0);
        drop(catalog);
        sleep(350.0).await;
    })
    .unwrap();
    assert_eq!(seen.get(), 3);
}

/// Answers LiteLLM with one priced model and refuses the rest.
struct OneModel(Cell<usize>);

impl Fetch for OneModel {
    fn fetch(&self, url: &str, _init: RequestInit) -> Task<Result<Response, Thrown>> {
        self.0.set(self.0.get() + 1);
        let answer = if url.contains("litellm") {
            let row = r#"{"m":{"max_tokens":5,"input_cost_per_token":0.000003,"output_cost_per_token":0.000006,"litellm_provider":"groq"}}"#;
            Ok(runner::text_response(row))
        } else {
            Err(Thrown::named("Error", "offline"))
        };
        start(async move { answer })
    }
}

#[test]
fn a_service_nobody_holds_goes_on_refreshing_and_pricing() {
    runner::with_log(|| {
        let temp = TempDir::new().unwrap();
        let db_path = temp.join("models.db");
        let sources = temp.join("none.json");
        let wire = Rc::new(OneModel(Cell::new(0)));
        let http: Rc<dyn Fetch> = wire.clone();
        run(async move {
            use_virtual_time();
            let service = ModelIntelligenceService::new(ModelIntelligenceServiceOptions {
                refresh_hours: Some(1.0),
                provider_sources_path: Some(sources),
                http: Some(http),
                db: None,
            });
            let options = InitializeModelIntelligenceOptions::default();
            service.clone().initialize(db_path, options).await.unwrap();
            drop(service);
            assert_eq!(wire.0.get(), 2);
            let rates = resolve_cost_rates("groq", Some("m"));
            assert_eq!((rates.input, rates.output), (3.0, 6.0));
            assert_eq!(rates.source, CostRateSource::Model);
            sleep(2.0 * 3_600_000.0 + 5.0).await;
            assert_eq!(wire.0.get(), 6);
        })
        .unwrap();
    });
}
