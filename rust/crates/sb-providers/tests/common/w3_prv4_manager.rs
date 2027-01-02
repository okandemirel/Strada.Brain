//! The manager of the W3-PRV4 tests: the real registry and preference store over a temp
//! directory and a stand-in `fetch`. Include beside `mod common;`.
#![allow(dead_code, clippy::unwrap_used)]

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_manager::{
    ProviderManager, ProviderManagerDeps, ProviderManagerOptions,
};
use sb_providers::agents::providers::provider_preferences::{
    ProviderPreferenceStore, ProviderSelectionMode,
};
use sb_providers::agents::providers::provider_registry::ProviderCredential;
use sb_providers::common::cli_process::SyncResult;
use sb_replay::TempDir;
use sb_rt::Task;

use crate::common::Sync;
use crate::common::chain::{Scripted, health, logged};

pub const BIAS: ProviderSelectionMode = ProviderSelectionMode::StradaPreferenceBias;
pub const PIN: ProviderSelectionMode = ProviderSelectionMode::StradaHardPin;
pub const GLOBAL: &str = "__strada_global_default__";

/// A request the stand-in `fetch` saw.
pub struct Sent {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Value,
}

impl Sent {
    pub fn model(&self) -> String {
        self.body
            .get("model")
            .and_then(Value::as_str)
            .map(JsString::to_string_lossy)
            .unwrap_or_default()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// `None`: the request never settles.
type Reply = dyn Fn(&Sent) -> Option<(u16, String)>;

pub struct Http {
    reply: RefCell<Box<Reply>>,
    pub sent: RefCell<Vec<Sent>>,
}

struct Once(RefCell<VecDeque<Vec<u8>>>);

fn settled<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

impl BodyStream for Once {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        settled(Ok(self.0.borrow_mut().pop_front()))
    }
    fn cancel(&self) -> Task<Result<(), Thrown>> {
        self.0.borrow_mut().clear();
        settled(Ok(()))
    }
}

impl Fetch for Http {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let body = match &init.body {
            Some(sb_security::security::browser_security::FetchBody::Text(body)) => {
                json::parse(body).unwrap_or(Value::Null)
            }
            _ => Value::Null,
        };
        let sent = Sent {
            url: url.to_owned(),
            headers: init.headers.clone(),
            body,
        };
        let answer = (self.reply.borrow())(&sent);
        self.sent.borrow_mut().push(sent);
        let Some((status, answer)) = answer else {
            return Task::pending();
        };
        let stream = Rc::new(Once(RefCell::new(VecDeque::from([answer.into_bytes()]))));
        settled(Ok(Response::new(
            f64::from(status),
            Headers::new(),
            Some(stream as Rc<dyn BodyStream>),
        )))
    }
}

impl Http {
    pub fn answer(&self, reply: impl Fn(&Sent) -> Option<(u16, String)> + 'static) {
        *self.reply.borrow_mut() = Box::new(reply);
    }
}

pub fn completion(content: &str) -> String {
    format!(
        r#"{{"choices":[{{"index":0,"message":{{"role":"assistant","content":"{content}"}},"finish_reason":"stop"}}],"usage":{{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}}}}"#
    )
}

/// An invented key, put together so that no scanner takes it for one.
pub fn key(tail: &str) -> String {
    ["sk-", tail].concat()
}

pub fn keyed(api_key: &str) -> ProviderCredential {
    ProviderCredential {
        api_key: Some(api_key.to_owned()),
        ..ProviderCredential::default()
    }
}

/// A keyed credential for each name.
pub fn credentials(names: &[&str]) -> Vec<(String, ProviderCredential)> {
    names
        .iter()
        .map(|n| ((*n).to_owned(), keyed(&key(&format!("test-{n}")))))
        .collect()
}

pub fn pairs(entries: &[(&str, &str)]) -> Vec<(String, String)> {
    entries
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

pub fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|n| (*n).to_owned()).collect()
}

/// The arguments of one manager.
pub struct Spec {
    pub default_provider: Rc<dyn IAIProvider>,
    pub credentials: Vec<(String, ProviderCredential)>,
    pub overrides: Option<Vec<(String, String)>>,
    pub order: Vec<String>,
    pub ollama: Option<String>,
    pub base_urls: Option<Vec<(String, String)>>,
    pub timeout_ms: Option<f64>,
    pub strict: bool,
}

pub fn spec(
    credentials: Vec<(String, ProviderCredential)>,
    overrides: &[(&str, &str)],
    order: &[&str],
) -> Spec {
    Spec {
        default_provider: Scripted::answering("chain(qwen->kimi)", "ok"),
        credentials,
        overrides: Some(pairs(overrides)),
        order: names(order),
        ollama: None,
        base_urls: None,
        timeout_ms: None,
        strict: false,
    }
}

/// `qwen` and `kimi`, with the models the original's tests configure.
pub fn two() -> Spec {
    spec(
        credentials(&["qwen", "kimi"]),
        &[("qwen", "qwen-max"), ("kimi", "kimi-for-coding")],
        &["qwen", "kimi"],
    )
}

/// A preferences directory, a network and a health registry shared by the managers of a test.
pub struct Setup {
    pub dir: TempDir,
    pub http: Rc<Http>,
    pub health: ProviderHealthRegistry,
}

impl Setup {
    pub fn new() -> Self {
        Self {
            dir: TempDir::new().unwrap(),
            http: Rc::new(Http {
                reply: RefCell::new(Box::new(|_| Some((200, completion("ok"))))),
                sent: RefCell::default(),
            }),
            health: health(),
        }
    }

    pub fn deps(&self) -> ProviderDeps {
        let nowhere = self.dir.join("no-home");
        ProviderDeps {
            http: self.http.clone(),
            env: [("HOME", &nowhere), ("CODEX_HOME", &nowhere)]
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).clone()))
                .collect::<sb_log::runtime_paths::Env>()
                .into(),
            spawn_sync: Rc::new(Sync::returning(SyncResult {
                status: Some(0),
                stdout: Some("codex-cli 0.150.0\n".to_owned()),
                ..SyncResult::default()
            })),
        }
    }

    pub fn manager(&self, spec: Spec) -> Rc<ProviderManager> {
        ProviderManager::new(
            ProviderManagerOptions {
                default_provider: spec.default_provider,
                credentials: spec.credentials,
                model_overrides: spec.overrides,
                preferences_db_path: Some(self.dir.path()),
                default_provider_order: spec.order,
                ollama_base_url: spec.ollama,
                base_url_overrides: spec.base_urls,
                provider_response_timeout_ms: spec.timeout_ms,
                chain_is_exhaustive: spec.strict,
            },
            ProviderManagerDeps {
                db: sb_sqlite::Db::spawn().unwrap(),
                providers: self.deps(),
                health: self.health.clone(),
            },
        )
        .unwrap()
    }

    /// A second handle on the preference database, to seed it and to read it back.
    pub fn store(&self) -> ProviderPreferenceStore {
        let store = ProviderPreferenceStore::new(
            sb_sqlite::Db::spawn().unwrap(),
            self.dir.join("provider-preferences.db"),
        );
        store.initialize().unwrap();
        store
    }

    /// The model of the brain-wide mirror; `None` with no mirror, `Some(None)` with no model.
    pub fn global(&self) -> Option<Option<String>> {
        self.store().get(GLOBAL).unwrap().map(|p| p.model)
    }
}

/// The members of every chain built so far, in build order, as (provider name, model).
pub fn built() -> Vec<(String, String)> {
    logged("info", "Provider ready: ")
        .into_iter()
        .map(|line| {
            let meta = json::parse(&line.meta).unwrap();
            (
                line.message
                    .trim_start_matches("Provider ready: ")
                    .to_owned(),
                meta.get("model")
                    .and_then(Value::as_str)
                    .map(JsString::to_string_lossy)
                    .unwrap(),
            )
        })
        .collect()
}

/// The same object, not merely an equal one.
pub fn same(a: &Rc<dyn IAIProvider>, b: &Rc<dyn IAIProvider>) -> bool {
    std::ptr::addr_eq(Rc::as_ptr(a), Rc::as_ptr(b))
}
