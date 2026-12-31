//! A real provider manager whose only fake is `fetch`.

#![allow(dead_code, clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown as NetThrown};
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_manager::{
    ProviderManager, ProviderManagerDeps, ProviderManagerOptions,
};
use sb_providers::agents::providers::provider_registry::{
    ChainOverrides, ProviderCredential, build_provider_chain,
};
use sb_providers::common::cli_process::{SpawnSync, SyncOptions, SyncResult};
use sb_rt::start;
use sb_security::security::browser_security::FetchBody;
use sb_sqlite::Db;

struct Chunks(RefCell<VecDeque<Vec<u8>>>);

impl BodyStream for Chunks {
    fn read(&self) -> sb_rt::Task<Result<Option<Vec<u8>>, NetThrown>> {
        let next = self.0.borrow_mut().pop_front();
        start(async move { Ok(next) })
    }
    fn cancel(&self) -> sb_rt::Task<Result<(), NetThrown>> {
        self.0.borrow_mut().clear();
        start(async { Ok(()) })
    }
}

fn reply(content_type: &str, body: &str) -> Response {
    let mut headers = Headers::new();
    headers.push("content-type".to_owned(), content_type.to_owned());
    let stream = Chunks(RefCell::new(VecDeque::from([body.as_bytes().to_vec()])));
    Response::new(200.0, headers, Some(Rc::new(stream)))
}

/// Answers every request with a short reply in the OpenAI shape, or the Anthropic one for a
/// `/messages` address.
#[derive(Default)]
pub struct Wire {
    pub asked: RefCell<Vec<String>>,
    /// The model each request named.
    pub models: RefCell<Vec<String>>,
    /// The body of each request, as sent.
    pub bodies: RefCell<Vec<String>>,
    /// The tokens a reply reports, in and out; 10 and 5 unless set.
    pub usage: Cell<Option<(u32, u32)>>,
}

impl Fetch for Wire {
    fn fetch(&self, url: &str, init: RequestInit) -> sb_rt::Task<Result<Response, NetThrown>> {
        self.asked.borrow_mut().push(url.to_owned());
        let model = match &init.body {
            Some(FetchBody::Text(text)) => sb_js::json::parse(text).ok().and_then(|body| {
                let model = body.as_object()?.get("model")?.as_str()?;
                Some(model.to_string_lossy())
            }),
            _ => None,
        }
        .unwrap_or_default();
        self.models.borrow_mut().push(model.clone());
        if let Some(FetchBody::Text(text)) = &init.body {
            self.bodies.borrow_mut().push(text.to_string());
        }
        let (input, output) = self.usage.get().unwrap_or((10, 5));
        let response = if url.contains("/messages") {
            reply(
                "application/json",
                &format!(
                    concat!(
                        r#"{{"id":"m","type":"message","role":"assistant","model":"{}","#,
                        r#""content":[{{"type":"text","text":"done"}}],"stop_reason":"end_turn","#,
                        r#""usage":{{"input_tokens":{},"output_tokens":{}}}}}"#
                    ),
                    model, input, output
                ),
            )
        } else if url.contains("/api/chat") {
            reply(
                "application/json",
                &format!(
                    concat!(
                        r#"{{"model":"{}","message":{{"role":"assistant","content":"done"}},"#,
                        r#""done":true,"prompt_eval_count":{},"eval_count":{}}}"#
                    ),
                    model, input, output
                ),
            )
        } else {
            reply(
                "application/json",
                &format!(
                    concat!(
                        r#"{{"model":"{}","choices":[{{"index":0,"#,
                        r#""message":{{"role":"assistant","content":"done"}},"#,
                        r#""finish_reason":"stop"}}],"#,
                        r#""usage":{{"prompt_tokens":{},"completion_tokens":{},"total_tokens":{}}}}}"#
                    ),
                    model,
                    input,
                    output,
                    input + output
                ),
            )
        };
        start(async move { Ok(response) })
    }
}

struct NoSpawn;

impl SpawnSync for NoSpawn {
    fn spawn_sync(
        &self,
        _: &str,
        _: &[&str],
        _: SyncOptions,
    ) -> Result<SyncResult, sb_contracts::AppError> {
        Err(sb_contracts::AppError::new("no test starts a program"))
    }
}

/// Provider dependencies that answer from a [`Wire`] and start no program.
pub fn deps() -> ProviderDeps {
    deps_over(Rc::new(Wire::default()))
}

pub fn deps_over(wire: Rc<Wire>) -> ProviderDeps {
    ProviderDeps {
        http: wire,
        env: Default::default(),
        spawn_sync: Rc::new(NoSpawn),
    }
}

pub struct Providers {
    pub manager: Rc<ProviderManager>,
    pub health: ProviderHealthRegistry,
    pub wire: Rc<Wire>,
}

/// A manager over `seats`, each with an invented key; preferences under `root`.
pub fn providers(root: &str, seats: &[&str]) -> Providers {
    // The process's logger, which the manager and the campaign layer write to.
    static LOG: std::sync::OnceLock<sb_replay::TempDir> = std::sync::OnceLock::new();
    let log = LOG.get_or_init(|| sb_replay::TempDir::new().unwrap());
    sb_log::logger::create_logger_with_console(
        "debug",
        &log.join("global.log"),
        Box::new(std::io::sink()),
    )
    .unwrap();
    let wire = Rc::new(Wire::default());
    let deps = ProviderDeps {
        http: wire.clone(),
        env: Default::default(),
        spawn_sync: Rc::new(NoSpawn),
    };
    let health = ProviderHealthRegistry::new(Default::default(), Default::default());
    let credentials: Vec<(String, ProviderCredential)> = seats
        .iter()
        .map(|seat| {
            let credential = ProviderCredential {
                api_key: Some(["invented-", "key-", seat].concat()),
                ..ProviderCredential::default()
            };
            ((*seat).to_owned(), credential)
        })
        .collect();
    let order: Vec<String> = seats.iter().map(|s| (*s).to_owned()).collect();
    let chain = build_provider_chain(
        &order,
        &credentials,
        ChainOverrides::default(),
        &deps,
        &health,
    )
    .unwrap();
    let manager = ProviderManager::new(
        ProviderManagerOptions {
            default_provider: chain,
            credentials,
            model_overrides: None,
            preferences_db_path: Some(format!("{root}/prefs")),
            default_provider_order: order,
            ollama_base_url: None,
            base_url_overrides: None,
            provider_response_timeout_ms: None,
            chain_is_exhaustive: false,
        },
        ProviderManagerDeps {
            db: Db::spawn().unwrap(),
            providers: deps,
            health: health.clone(),
        },
    )
    .unwrap();
    Providers {
        manager,
        health,
        wire,
    }
}
