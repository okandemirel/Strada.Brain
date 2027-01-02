//! A model feed that never answers is given up after ten seconds, and the refresh keeps what
//! the other feed and the cache hold.

#![allow(clippy::unwrap_used)]

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::agents::providers::provider_types::RefreshSource;
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_providers::agents::providers::http::Http;
use sb_providers::agents::providers::model_intelligence::{
    ModelIntelligenceService, ModelIntelligenceServiceOptions,
};
use sb_providers::agents::providers::selection::model_feeds::{fetch_litellm, fetch_models_dev};
use sb_rt::{Task, date_now, run, start, use_virtual_time};

const LITELLM: &str = r#"{"gpt-invented":{"litellm_provider":"openai","mode":"chat",
    "max_input_tokens":1000,"max_output_tokens":100,
    "input_cost_per_token":0.000001,"output_cost_per_token":0.000002}}"#;
const MODELS_DEV: &str = r#"{"openai":{"models":{"gpt-other":{"id":"gpt-other","limit":{"context":5000,"output":500}}}}}"#;

struct Body(Cell<Option<&'static str>>);

impl BodyStream for Body {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        let task = Task::pending();
        task.settle(Ok(self.0.take().map(|text| text.as_bytes().to_vec())));
        task
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        let task = Task::pending();
        task.settle(Ok(()));
        task
    }
}

/// The two feeds; one that is `silent` answers only its request's abort, as `fetch` does.
#[derive(Default)]
struct Feeds {
    silent_litellm: Cell<bool>,
    silent_models_dev: Cell<bool>,
}

impl Fetch for Feeds {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let (silent, text) = if url.contains("models.dev") {
            (self.silent_models_dev.get(), MODELS_DEV)
        } else if url.contains("litellm") {
            (self.silent_litellm.get(), LITELLM)
        } else {
            (false, "{}")
        };
        if silent {
            let signal = init.signal.unwrap();
            return start(async move {
                let never = std::future::pending::<()>();
                let _ = sb_rt::abortable(never, &signal).await;
                Err(Thrown::coded(
                    "TimeoutError",
                    "The operation was aborted due to timeout",
                    "",
                ))
            });
        }
        let body: Rc<dyn BodyStream> = Rc::new(Body(Cell::new(Some(text))));
        let task = Task::pending();
        task.settle(Ok(Response::new(200.0, Headers::new(), Some(body))));
        task
    }
}

#[test]
fn a_feed_that_never_answers_costs_ten_seconds_and_nothing_else() {
    let temp = sb_replay::TempDir::new().unwrap();
    sb_log::create_logger("error", &temp.join("feeds.log")).unwrap();
    let sources = temp.join("no-sources.json");
    run(async move {
        use_virtual_time();
        let feeds = Rc::new(Feeds::default());
        feeds.silent_litellm.set(true);
        feeds.silent_models_dev.set(true);
        let http: Http = feeds.clone();

        let begun = date_now();
        assert!(fetch_litellm(&http).await.unwrap().models.is_empty());
        assert_eq!(date_now() - begun, 10_000.0);
        let begun = date_now();
        assert!(fetch_models_dev(&http).await.unwrap().models.is_empty());
        assert_eq!(date_now() - begun, 10_000.0);

        let service = ModelIntelligenceService::new(ModelIntelligenceServiceOptions {
            provider_sources_path: Some(sources),
            http: Some(http),
            ..ModelIntelligenceServiceOptions::default()
        });
        // One feed silent: the other's models are taken.
        feeds.silent_litellm.set(false);
        let begun = date_now();
        let refreshed = service.clone().refresh().await.unwrap();
        assert_eq!(date_now() - begun, 10_000.0);
        assert_eq!(refreshed.source, RefreshSource::Litellm);
        let cached = service.size();
        assert!(cached > 0);

        feeds.silent_litellm.set(true);
        feeds.silent_models_dev.set(false);
        let refreshed = service.clone().refresh().await.unwrap();
        assert_eq!(refreshed.source, RefreshSource::ModelsDev);
        let cached = service.size();

        // Both silent: the cache stays.
        feeds.silent_models_dev.set(true);
        let begun = date_now();
        let refreshed = service.clone().refresh().await.unwrap();
        assert_eq!(date_now() - begun, 20_000.0);
        assert_eq!(refreshed.source, RefreshSource::Cache);
        assert_eq!(refreshed.models_updated, 0.0);
        assert_eq!(service.size(), cached);
    })
    .unwrap();
}
