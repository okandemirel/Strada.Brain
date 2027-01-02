//! `src/agents/providers/selection/model-shape.test.ts`. The providers and the registry's chain
//! are built BEFORE the service loads its feeds, the order boot runs in; the request bodies are
//! read from a server on this machine.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::wire::{Server, json_reply, run};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ReasoningEffort, UserContent, UserMessage,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, ProviderCallOptions, ResponseSchema,
};
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_providers::agents::providers::model_intelligence::{
    InitializeModelIntelligenceOptions, ModelIntelligenceService, ModelIntelligenceServiceOptions,
};
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_providers::agents::providers::provider_registry::*;
use sb_providers::agents::providers::selection::model_shape::*;
use sb_replay::TempDir;
use sb_rt::{Task, start};

const MODELS_DEV: &str = r#"{
"anthropic":{"models":{
"seed-claude-next":{"id":"seed-claude-next","limit":{"context":200000,"output":64000}},
"claude-haiku-4-5":{"id":"claude-haiku-4-5","limit":{"context":200000,"output":999000}},
"claude-opus-5":{"id":"claude-opus-5","limit":{"context":1000000,"output":32000}}}},
"opencode":{"models":{
"seed-mini":{"id":"seed-mini","limit":{"context":64000,"output":4000},"modalities":{"input":["text"]},
"reasoning":true,"reasoning_options":[{"type":"effort","values":["high"]}],"structured_output":true},
"seed-toggle":{"id":"seed-toggle","reasoning":true,"reasoning_options":[{"type":"toggle"}]},
"seed-huge":{"id":"seed-huge","limit":{"context":2000000,"output":500000},
"modalities":{"input":["text","image"]},"reasoning":true,"structured_output":true}}}
}"#;

const OPENAI_REPLY: &str = r#"{"choices":[{"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}}"#;
const CLAUDE_REPLY: &str = r#"{"id":"msg_1","type":"message","role":"assistant","model":"seed-claude-next","content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}}"#;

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

/// The service's `fetch`: models.dev answers, the other feeds are offline.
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

/// The `beforeEach`: a service that has not loaded its feeds yet, and the way to load them.
fn service() -> (Rc<ModelIntelligenceService>, TempDir) {
    static LOGS: std::sync::OnceLock<TempDir> = std::sync::OnceLock::new();
    let logs = LOGS.get_or_init(|| TempDir::new().unwrap());
    sb_log::create_logger("error", &logs.join("test.log")).unwrap();
    let dir = TempDir::new().unwrap();
    let service = ModelIntelligenceService::new(ModelIntelligenceServiceOptions {
        provider_sources_path: Some(dir.join("no-sources.json")),
        http: Some(Rc::new(Feeds)),
        ..ModelIntelligenceServiceOptions::default()
    });
    (service, dir)
}

async fn boot(service: &Rc<ModelIntelligenceService>, dir: &TempDir) {
    service
        .clone()
        .initialize(
            dir.join("models.db"),
            InitializeModelIntelligenceOptions::default(),
        )
        .await
        .unwrap();
}

fn deps(server: &Server) -> ProviderDeps {
    let mut deps = server.deps();
    deps.env =
        sb_log::runtime_paths::Env::from([("ANTHROPIC_BASE_URL".to_owned(), server.origin())])
            .into();
    deps
}

fn key() -> String {
    ["sk-", "model-shape"].concat()
}

/// `createProvider({ name, apiKey, model })`.
fn seat(server: &Server, name: &str, model: &str) -> Rc<dyn IAIProvider> {
    let config = ProviderConfig {
        name: name.to_owned(),
        credential: ProviderCredential {
            api_key: Some(if name == "claude" {
                ["sk-ant-", "model-shape"].concat()
            } else {
                key()
            }),
            ..ProviderCredential::default()
        },
        model: Some(model.to_owned()),
        base_url: (name == "opencode").then(|| server.origin()),
        ..ProviderConfig::default()
    };
    create_provider(&config, &deps(server)).unwrap()
}

async fn ask(provider: &Rc<dyn IAIProvider>, options: Option<ProviderCallOptions>) {
    let messages = vec![ConversationMessage::User(UserMessage {
        content: UserContent::Text("Name a flowering month.".into()),
    })];
    provider
        .chat(&JsString::from("sys"), messages, vec![], options)
        .await
        .unwrap();
}

fn limits(caps: &ProviderCapabilities) -> (f64, Option<f64>, bool) {
    (caps.max_tokens, caps.context_window, caps.vision)
}

fn max_tokens(body: &Value) -> f64 {
    match body.get("max_tokens") {
        Some(Value::Number(n)) => *n,
        other => panic!("max_tokens: {other:?}"),
    }
}

#[test]
fn narrows_what_a_seat_sends_and_never_adds_a_field_from_a_feed_row() {
    run(|| async {
        let (service, dir) = service();
        let server = Server::new(vec![json_reply(200, OPENAI_REPLY)]);
        let provider = seat(&server, "opencode", "opencode/seed-mini");
        let before = provider.capabilities();
        assert!(before.vision);
        assert_eq!(before.reasoning_effort, Some(ReasoningEffort::Low));

        boot(&service, &dir).await;
        let schema = json::parse(
            r#"{"type":"object","properties":{},"required":[],"additionalProperties":false}"#,
        )
        .unwrap();
        let schema = match &schema {
            Value::Object(object) => object.clone(),
            other => panic!("not an object: {other:?}"),
        };
        let options = ProviderCallOptions {
            response_schema: Some(ResponseSchema {
                name: "answer".to_owned(),
                schema,
            }),
            ..ProviderCallOptions::default()
        };
        ask(&provider, Some(options)).await;

        assert_eq!(
            limits(&provider.capabilities()),
            (4_000.0, Some(64_000.0), false)
        );
        let body = server.bodies().remove(0);
        assert_eq!(body.get("model"), Some(&Value::from("seed-mini")));
        assert_eq!(max_tokens(&body), 4_000.0);
        assert!(body.get("response_format").is_none());
        assert!(body.get("reasoning_effort").is_none());
        service.shutdown();
    });
}

#[test]
fn raises_none_of_a_seats_measured_limits_and_leaves_an_unlisted_model_alone() {
    run(|| async {
        let (service, dir) = service();
        let server = Server::new(vec![]);
        let huge = seat(&server, "opencode", "seed-huge");
        let unlisted = seat(&server, "opencode", "seed-nowhere");
        let declared = unlisted.capabilities();

        boot(&service, &dir).await;

        assert_eq!(huge.capabilities(), declared);
        assert_eq!(unlisted.capabilities(), declared);
        service.shutdown();
    });
}

#[test]
fn gives_a_model_with_a_guessed_cap_its_stated_output_cap() {
    run(|| async {
        let (service, dir) = service();
        let server = Server::new(vec![json_reply(200, CLAUDE_REPLY)]);
        let provider = seat(&server, "claude", "seed-claude-next");
        assert_eq!(provider.capabilities().max_tokens, 8_192.0);

        boot(&service, &dir).await;
        ask(&provider, None).await;

        let caps = provider.capabilities();
        assert_eq!(
            (caps.max_tokens, caps.context_window),
            (64_000.0, Some(200_000.0))
        );
        let body = server.bodies().remove(0);
        assert_eq!(body.get("model"), Some(&Value::from("seed-claude-next")));
        // The SDK's non-streaming ceiling is below the model's 64,000.
        assert!(max_tokens(&body) > 8_192.0);
        service.shutdown();
    });
}

#[test]
fn keeps_the_effort_a_seat_sends_when_the_listing_names_no_effort_values() {
    run(|| async {
        let (service, dir) = service();
        let server = Server::new(vec![]);
        let provider = seat(&server, "opencode", "seed-toggle");

        boot(&service, &dir).await;

        assert_eq!(
            provider.capabilities().reasoning_effort,
            Some(ReasoningEffort::Low)
        );
        service.shutdown();
    });
}

#[test]
fn only_lowers_a_catalogued_cap() {
    run(|| async {
        let (service, dir) = service();
        let server = Server::new(vec![]);
        let haiku = seat(&server, "claude", "claude-haiku-4-5");
        let opus = seat(&server, "claude", "claude-opus-5");

        boot(&service, &dir).await;

        assert_eq!(haiku.capabilities().max_tokens, 64_000.0);
        assert_eq!(opus.capabilities().max_tokens, 32_000.0);
        service.shutdown();
    });
}

#[test]
fn a_chain_built_before_the_feeds_reports_its_members_narrowed_limits() {
    run(|| async {
        let (service, dir) = service();
        let server = Server::new(vec![]);
        let health =
            ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
        let chain = build_provider_chain(
            &["opencode".to_owned()],
            &[(
                "opencode".to_owned(),
                ProviderCredential {
                    api_key: Some(key()),
                    ..ProviderCredential::default()
                },
            )],
            ChainOverrides {
                models: vec![("opencode".to_owned(), "seed-mini".to_owned())],
                base_urls: vec![("opencode".to_owned(), server.origin())],
                ..ChainOverrides::default()
            },
            &deps(&server),
            &health,
        )
        .unwrap();

        boot(&service, &dir).await;

        assert_eq!(
            limits(&chain.capabilities()),
            (4_000.0, Some(64_000.0), false)
        );
        service.shutdown();
    });
}

#[test]
fn a_fact_can_switch_structured_output_off_and_cannot_switch_it_on() {
    let server = Server::new(vec![]);
    service();
    let base = seat(&server, "opencode", "seed-nowhere").capabilities();
    let shaped = |base: &ProviderCapabilities, facts: ModelShapeFacts| {
        shape_capabilities(base, Some(&facts), false, None).unwrap()
    };
    let says = |structured_output| ModelShapeFacts {
        structured_output: Some(structured_output),
        ..ModelShapeFacts::default()
    };
    assert_ne!(shaped(&base, says(true)).structured_output, Some(true));
    let on = ProviderCapabilities {
        structured_output: Some(true),
        ..base.clone()
    };
    assert_eq!(shaped(&on, says(false)).structured_output, Some(false));
    let blind = ProviderCapabilities {
        vision: false,
        ..base
    };
    let seeing = ModelShapeFacts {
        supports_vision: Some(true),
        ..ModelShapeFacts::default()
    };
    assert!(!shaped(&blind, seeing).vision);
}
