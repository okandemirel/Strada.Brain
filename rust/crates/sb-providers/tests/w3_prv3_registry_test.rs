//! `provider-registry.test.ts`, `selection/model-pins.test.ts` and the cases of
//! `tests/unit/live-verify-providers.test.ts` that reach this crate. The original reads the
//! built class and its protected `model` and `baseUrl`; here they are read off the request the
//! provider sends to a stand-in `fetch`.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use common::Sync;
use common::chain::*;
use sb_config::config::config_types::types::providers::{AnthropicAuthMode, OpenAiAuthMode};
use sb_config::config::model_selection_settings::ModelPin;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ToolDefinition;
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, ProviderCallOptions, supports_streaming,
};
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_providers::agents::providers::openai::{OpenAiProvider, ProviderDeps};
use sb_providers::agents::providers::provider_registry::*;
use sb_providers::agents::providers::selection::model_pins::{install_model_pins, pin_for};
use sb_providers::agents::providers::{
    deepseek, fireworks, gemini, groq, kimi, minimax, mistral, qwen, together,
};
use sb_providers::common::cli_process::SyncResult;
use sb_rt::Task;

// ─── the stand-in `fetch` ────────────────────────────────────────────────────

struct Sent {
    url: String,
    headers: Vec<(String, String)>,
    body: Value,
}

impl Sent {
    fn model(&self) -> String {
        text(self.body.get("model"))
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

fn text(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

type Reply = dyn Fn(usize, &Sent) -> (u16, String);

struct Http {
    reply: Box<Reply>,
    sent: RefCell<Vec<Sent>>,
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
        let n = self.sent.borrow().len();
        let (status, answer) = (self.reply)(n, &sent);
        self.sent.borrow_mut().push(sent);
        let stream = Rc::new(Once(RefCell::new(VecDeque::from([answer.into_bytes()]))));
        settled(Ok(Response::new(
            f64::from(status),
            Headers::new(),
            Some(stream as Rc<dyn BodyStream>),
        )))
    }
}

impl Http {
    fn new(reply: impl Fn(usize, &Sent) -> (u16, String) + 'static) -> Rc<Self> {
        Rc::new(Self {
            reply: Box::new(reply),
            sent: RefCell::default(),
        })
    }

    fn ok() -> Rc<Self> {
        Self::new(|_, _| (200, completion("ok")))
    }

    fn models(&self) -> Vec<String> {
        self.sent.borrow().iter().map(Sent::model).collect()
    }
}

fn completion(content: &str) -> String {
    format!(
        r#"{{"choices":[{{"index":0,"message":{{"role":"assistant","content":"{content}"}},"finish_reason":"stop"}}],"usage":{{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}}}}"#
    )
}

fn deps(http: &Rc<Http>) -> ProviderDeps {
    ProviderDeps {
        http: http.clone(),
        env: [
            ("HOME", "/nonexistent-w3-prv3"),
            ("CODEX_HOME", "/nonexistent-w3-prv3"),
        ]
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect::<sb_log::runtime_paths::Env>()
        .into(),
        spawn_sync: Rc::new(Sync::returning(SyncResult {
            status: Some(0),
            stdout: Some("codex-cli 0.150.0\n".to_owned()),
            ..SyncResult::default()
        })),
    }
}

// ─── configurations ──────────────────────────────────────────────────────────

/// An invented key, put together so that no scanner takes it for one.
fn key(tail: &str) -> String {
    ["sk-", tail].concat()
}

fn keyed(api_key: &str) -> ProviderCredential {
    ProviderCredential {
        api_key: Some(api_key.to_owned()),
        ..ProviderCredential::default()
    }
}

fn config(name: &str, credential: ProviderCredential) -> ProviderConfig {
    ProviderConfig {
        name: name.to_owned(),
        credential,
        ..ProviderConfig::default()
    }
}

fn claude_subscription() -> ProviderCredential {
    ProviderCredential {
        anthropic_auth_mode: Some(AnthropicAuthMode::ClaudeSubscription),
        anthropic_auth_token: Some("claude-subscription-token-123456".to_owned()),
        ..ProviderCredential::default()
    }
}

fn chatgpt_subscription() -> ProviderCredential {
    ProviderCredential {
        openai_auth_mode: Some(OpenAiAuthMode::ChatgptSubscription),
        openai_chatgpt_auth_file: Some("~/.codex/auth.json".to_owned()),
        ..ProviderCredential::default()
    }
}

fn create(config: ProviderConfig) -> Result<Rc<dyn IAIProvider>, AppError> {
    create_provider(&config, &deps(&Http::ok()))
}

fn refusal(config: ProviderConfig) -> String {
    create(config).err().unwrap().message
}

async fn say(provider: &dyn IAIProvider) {
    provider
        .chat(&JsString::from("s"), user("hi"), Vec::new(), None)
        .await
        .unwrap();
}

/// The request the provider of this configuration sends.
async fn request_of(config: ProviderConfig) -> (String, String) {
    let http = Http::ok();
    let provider = create_provider(&config, &deps(&http)).unwrap();
    say(provider.as_ref()).await;
    let sent = http.sent.borrow();
    (sent[0].url.clone(), sent[0].model())
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|n| (*n).to_owned()).collect()
}

fn record(entries: &[(&str, ProviderCredential)]) -> Vec<(String, ProviderCredential)> {
    entries
        .iter()
        .map(|(n, c)| ((*n).to_owned(), c.clone()))
        .collect()
}

fn pairs(entries: &[(&str, &str)]) -> Vec<(String, String)> {
    entries
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

fn chain_name(seats: &[&str], credentials: &[(&str, ProviderCredential)]) -> String {
    build_provider_chain(
        &names(seats),
        &record(credentials),
        ChainOverrides::default(),
        &deps(&Http::ok()),
        &health(),
    )
    .unwrap()
    .name()
}

// ─── PROVIDER_PRESETS ────────────────────────────────────────────────────────

#[test]
fn includes_all_major_providers() {
    for name in [
        "openai",
        "deepseek",
        "qwen",
        "kimi",
        "minimax",
        "groq",
        "mistral",
        "together",
        "fireworks",
        "gemini",
    ] {
        assert!(provider_preset(name).is_some(), "{name}");
    }
}

#[test]
fn each_preset_has_base_url_default_model_and_label() {
    for preset in PROVIDER_PRESETS {
        assert!(
            !preset.base_url.is_empty(),
            "{} missing baseUrl",
            preset.name
        );
        assert!(
            !preset.default_model.is_empty(),
            "{} missing defaultModel",
            preset.name
        );
        assert!(!preset.label.is_empty(), "{} missing label", preset.name);
    }
}

#[test]
fn tracks_the_current_minimax_default_worker_model() {
    assert_eq!(
        provider_preset("minimax").unwrap().default_model,
        "MiniMax-M2.7"
    );
}

// ─── createProvider ──────────────────────────────────────────────────────────

#[test]
fn creates_claude_provider() {
    world(|| async {
        let provider = create(config("claude", keyed(&key("test")))).unwrap();
        assert_eq!(provider.name(), "claude");
    });
}

#[test]
fn creates_claude_provider_from_a_subscription_auth_token() {
    world(|| async {
        let provider = create(config("claude", claude_subscription())).unwrap();
        assert_eq!(provider.name(), "claude");
    });
}

#[test]
fn ignores_a_stale_claude_auth_token_unless_subscription_mode_is_selected() {
    world(|| async {
        let stale = ProviderCredential {
            anthropic_auth_mode: Some(AnthropicAuthMode::ApiKey),
            anthropic_auth_token: Some("stale-claude-subscription-token-123456".to_owned()),
            ..ProviderCredential::default()
        };
        assert_eq!(
            refusal(config("claude", stale)),
            "Claude provider requires an API key or Claude subscription auth token"
        );
    });
}

#[test]
fn creates_ollama_provider() {
    world(|| async {
        let provider = create(config("ollama", ProviderCredential::default())).unwrap();
        assert_eq!(provider.name(), "ollama");
    });
}

#[test]
fn creates_openai_compatible_provider_from_preset_with_correct_label() {
    world(|| async {
        let provider = create(config("deepseek", keyed(&key("deep")))).unwrap();
        assert_eq!(provider.name(), "DeepSeek");
    });
}

#[test]
fn uses_preset_label_for_kimi_provider() {
    world(|| async {
        let provider = create(config("kimi", keyed(&key("kimi")))).unwrap();
        assert_eq!(provider.name(), "Kimi (Moonshot)");
    });
}

#[test]
fn throws_for_unknown_provider_without_base_url() {
    world(|| async {
        assert!(refusal(config("unknown", keyed("x"))).contains("Unknown provider \"unknown\""));
    });
}

#[test]
fn throws_when_api_key_missing_for_claude() {
    world(|| async {
        let said = refusal(config("claude", ProviderCredential::default()));
        assert!(said.contains("requires an API key"));
    });
}

#[test]
fn throws_when_api_key_missing_for_openai_compatible() {
    world(|| async {
        let said = refusal(config("openai", ProviderCredential::default()));
        assert!(said.contains("requires an API key"));
    });
}

#[test]
fn accepts_openai_chatgpt_codex_subscription_auth_without_an_api_key() {
    world(|| async {
        let provider = create(config("openai", chatgpt_subscription())).unwrap();
        assert_eq!(provider.name(), "OpenAI");
    });
}

#[test]
fn uses_correct_label_for_openai_provider() {
    world(|| async {
        let provider = create(config("openai", keyed(&key("test")))).unwrap();
        assert_eq!(provider.name(), "OpenAI");
    });
}

type Make = fn(&str, &str, &str, ProviderDeps) -> Result<OpenAiProvider, AppError>;

fn openai_new(
    api_key: &str,
    model: &str,
    base: &str,
    deps: ProviderDeps,
) -> Result<OpenAiProvider, AppError> {
    OpenAiProvider::new(api_key, model, base, "OpenAI", deps)
}

/// The "class" of a seat is its vendor's constructor: what the registry builds has the name,
/// the capabilities and the request of what that constructor builds.
#[test]
fn returns_correct_class_instances_for_each_provider() {
    world(|| async {
        let cases: [(&str, Make); 10] = [
            ("openai", openai_new),
            ("gemini", gemini::new),
            ("deepseek", deepseek::new),
            ("qwen", qwen::new),
            ("kimi", kimi::new),
            ("minimax", minimax::new),
            ("groq", groq::new),
            ("mistral", mistral::new),
            ("together", together::new),
            ("fireworks", fireworks::new),
        ];
        for (name, make) in cases {
            let preset = provider_preset(name).unwrap();
            let (built_http, direct_http) = (Http::ok(), Http::ok());
            let built =
                create_provider(&config(name, keyed(&key("test"))), &deps(&built_http)).unwrap();
            let direct = make(
                &key("test"),
                preset.default_model,
                preset.base_url,
                deps(&direct_http),
            )
            .unwrap();
            assert_eq!(built.name(), direct.name(), "{name}");
            assert_eq!(built.capabilities(), direct.capabilities(), "{name}");
            say(built.as_ref()).await;
            say(&direct).await;
            let (a, b) = (built_http.sent.borrow(), direct_http.sent.borrow());
            assert_eq!(a[0].url, b[0].url, "{name}");
            assert_eq!(a[0].body, b[0].body, "{name}");
            assert_eq!(a[0].headers.len(), b[0].headers.len(), "{name}");
        }
    });
}

#[test]
fn flows_an_opencode_model_override_through_to_the_provider_model() {
    world(|| async {
        let mut asked = config("opencode", keyed(&key("opencode")));
        asked.model = Some("opencode/grok-code".to_owned());
        let (_, model) = request_of(asked).await;
        assert_eq!(model, "grok-code");
        assert_ne!(model, "qwen3.6-plus");
    });
}

#[test]
fn defaults_opencode_base_url_to_zen_when_no_override_is_supplied() {
    world(|| async {
        let (url, _) = request_of(config("opencode", keyed(&key("opencode")))).await;
        assert_eq!(url, "https://opencode.ai/zen/v1/chat/completions");
    });
}

#[test]
fn flows_an_opencode_base_url_override_through_to_the_provider_base_url() {
    world(|| async {
        let mut asked = config("opencode", keyed(&key("opencode")));
        asked.base_url = Some("https://opencode.ai/go/v1".to_owned());
        let (url, _) = request_of(asked).await;
        assert_eq!(url, "https://opencode.ai/go/v1/chat/completions");
    });
}

#[test]
fn flows_a_model_override_for_s_through_to_the_provider_model() {
    world(|| async {
        for (name, model) in [
            ("deepseek", "deepseek-v4-flash"),
            ("kimi", "kimi-k2.6"),
            ("qwen", "qwen-3.6-plus"),
            ("minimax", "MiniMax-M2.5"),
            ("together", "meta-llama/Llama-4-Scout-17B-16E-Instruct"),
        ] {
            let mut asked = config(name, keyed(&key("test")));
            asked.model = Some(model.to_owned());
            let (_, sent) = request_of(asked).await;
            assert_eq!(sent, model, "{name}");
            assert_ne!(sent, provider_preset(name).unwrap().default_model, "{name}");
        }
    });
}

// ─── buildProviderChain ──────────────────────────────────────────────────────

#[test]
fn builds_single_provider() {
    world(|| async {
        let name = chain_name(&["claude"], &[("claude", keyed(&key("test")))]);
        assert_eq!(name, "chain(claude)");
    });
}

#[test]
fn builds_fallback_chain_from_multiple_providers() {
    world(|| async {
        let name = chain_name(
            &["claude", "deepseek"],
            &[
                ("claude", keyed(&key("ant"))),
                ("deepseek", keyed(&key("deep"))),
            ],
        );
        assert_eq!(name, "chain(claude→DeepSeek)");
    });
}

#[test]
fn skips_providers_with_missing_keys() {
    world(|| async {
        let name = chain_name(
            &["claude", "openai", "deepseek"],
            &[("claude", keyed(&key("ant")))],
        );
        assert_eq!(name, "chain(claude)");
    });
}

#[test]
fn throws_when_no_valid_providers() {
    world(|| async {
        let built = build_provider_chain(
            &names(&["openai", "deepseek"]),
            &[],
            ChainOverrides::default(),
            &deps(&Http::ok()),
            &health(),
        );
        assert_eq!(
            built.err().unwrap().message,
            "No valid providers configured"
        );
    });
}

#[test]
fn includes_ollama_without_api_key() {
    world(|| async {
        let name = chain_name(&["claude", "ollama"], &[("claude", keyed(&key("ant")))]);
        assert_eq!(name, "chain(claude→ollama)");
    });
}

#[test]
fn builds_openai_from_chatgpt_codex_subscription_credentials() {
    world(|| async {
        let name = chain_name(&["openai"], &[("openai", chatgpt_subscription())]);
        assert_eq!(name, "chain(OpenAI)");
    });
}

#[test]
fn builds_claude_from_subscription_token_credentials() {
    world(|| async {
        let name = chain_name(&["claude"], &[("claude", claude_subscription())]);
        assert_eq!(name, "chain(claude)");
    });
}

#[test]
fn threads_opencode_model_base_url_overrides_through_to_the_chained_provider() {
    world(|| async {
        let http = Http::ok();
        let chain = build_provider_chain(
            &names(&["opencode"]),
            &record(&[("opencode", keyed(&key("opencode")))]),
            ChainOverrides {
                models: pairs(&[("opencode", "opencode/grok-code")]),
                base_urls: pairs(&[("opencode", "https://opencode.ai/go/v1")]),
                ..ChainOverrides::default()
            },
            &deps(&http),
            &health(),
        )
        .unwrap();
        say(chain.as_ref()).await;
        let sent = http.sent.borrow();
        assert_eq!(sent[0].model(), "grok-code");
        assert_eq!(sent[0].url, "https://opencode.ai/go/v1/chat/completions");
    });
}

// ─── MODEL_PINS ──────────────────────────────────────────────────────────────

const OPENCODE_STUB: &str = "http://127.0.0.1:1/v1";
const KIMI_STUB: &str = "http://127.0.0.1:2/v1";

fn pins(list: &[(&str, &str)]) -> Box<dyn Fn()> {
    install_model_pins(Rc::new(
        list.iter()
            .map(|(seat, model)| ModelPin {
                seat: (*seat).to_owned(),
                model: (*model).to_owned(),
            })
            .collect(),
    ))
}

/// Kimi's account is out of quota; every other request is answered.
fn kimi_refuses() -> Rc<Http> {
    Http::new(|_, sent| {
        if sent.url.starts_with(KIMI_STUB) {
            (
                403,
                r#"{"error":{"message":"usage quota exceeded"}}"#.to_owned(),
            )
        } else {
            (200, completion("ok"))
        }
    })
}

#[test]
fn is_what_a_provider_built_for_another_model_on_the_seat_sends() {
    world(|| async {
        let uninstall = pins(&[("opencode", "pinned-model")]);
        let http = kimi_refuses();
        let mut asked = config("opencode", keyed(&key("invented")));
        asked.base_url = Some(OPENCODE_STUB.to_owned());
        asked.model = Some("other-model".to_owned());
        let provider = create_provider(&asked, &deps(&http)).unwrap();
        say(provider.as_ref()).await;
        assert_eq!(http.models(), ["pinned-model"]);
        uninstall();
    });
}

#[test]
fn is_what_the_seat_sends_when_a_chain_falls_back_to_it() {
    world(|| async {
        let uninstall = pins(&[("opencode", "pinned-model")]);
        let http = kimi_refuses();
        let chain = build_provider_chain(
            &names(&["kimi", "opencode"]),
            &record(&[
                ("opencode", keyed(&key("invented"))),
                ("kimi", keyed(&key("other"))),
            ]),
            ChainOverrides {
                base_urls: pairs(&[("opencode", OPENCODE_STUB), ("kimi", KIMI_STUB)]),
                models: pairs(&[("kimi", "kimi-model"), ("opencode", "configured-model")]),
                ..ChainOverrides::default()
            },
            &deps(&http),
            &health(),
        )
        .unwrap();
        say(chain.as_ref()).await;
        assert_eq!(http.models(), ["kimi-model", "pinned-model"]);
        uninstall();
    });
}

#[test]
fn keeps_a_request_for_one_of_a_seat_s_pins_and_leaves_other_seats_alone() {
    world(|| async {
        let uninstall = pins(&[("opencode", "first"), ("opencode", "second")]);
        assert_eq!(
            [
                pin_for("opencode", Some("opencode/second")),
                pin_for("opencode", Some("third")),
                pin_for("kimi", Some("third")),
            ],
            [
                Some("opencode/second".to_owned()),
                Some("first".to_owned()),
                None
            ]
        );
        uninstall();
    });
}

// ─── live verify: the provider the script drives ─────────────────────────────

/// Answers the three checks of the script as the endpoint would; `reject` answers 401 and
/// echoes the key.
fn endpoint(reject: bool) -> Rc<Http> {
    Http::new(move |_, sent| {
        if reject {
            let bearer = sent.header("authorization").unwrap_or_default();
            let echoed = bearer.trim_start_matches("Bearer ");
            return (
                401,
                format!(r#"{{"error":{{"message":"Invalid API key: {echoed}"}}}}"#),
            );
        }
        if sent.body.get("stream") == Some(&Value::Bool(true)) {
            return (
                200,
                "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"1 2 3 4 5\"}}]}\n\n\
                 data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n\
                 data: [DONE]\n\n"
                    .to_owned(),
            );
        }
        (200, completion("pong"))
    })
}

fn live_key() -> String {
    ["ocz-", "live-verify-TEST-invented"].concat()
}

fn live_provider(http: &Rc<Http>) -> Rc<dyn IAIProvider> {
    let mut asked = config("opencode", keyed(&live_key()));
    asked.base_url = Some("http://127.0.0.1:4010/v1".to_owned());
    asked.model = Some("glm-5.1".to_owned());
    create_provider(&asked, &deps(http)).unwrap()
}

fn capped() -> Option<ProviderCallOptions> {
    Some(ProviderCallOptions {
        max_tokens: Some(64.0),
        ..ProviderCallOptions::default()
    })
}

#[test]
fn passes_all_three_checks_through_the_compiled_opencode_provider() {
    world(|| async {
        let http = endpoint(false);
        let provider = live_provider(&http);
        let system = JsString::from("s");
        let reply = provider
            .chat(&system, user("ping"), Vec::new(), capped())
            .await
            .unwrap();
        assert_eq!(reply.text.to_string_lossy(), "pong");
        let streamed = supports_streaming(provider.clone()).unwrap();
        let reply = streamed
            .chat_stream(
                &system,
                user("count"),
                Vec::new(),
                Rc::new(|_| {}),
                capped(),
            )
            .await
            .unwrap();
        assert_eq!(reply.text.to_string_lossy(), "1 2 3 4 5");
        let tool = ToolDefinition {
            name: "get_verification_code".to_owned(),
            description: "d".to_owned(),
            input_schema: sb_js::json::Object::new(),
        };
        provider
            .chat(&system, user("code"), vec![tool], capped())
            .await
            .unwrap();
        let sent = http.sent.borrow();
        assert_eq!(sent.len(), 3);
        for request in sent.iter() {
            let bearer = format!("Bearer {}", live_key());
            assert_eq!(request.header("authorization"), Some(bearer.as_str()));
            assert!(
                request
                    .header("x-opencode-session")
                    .is_some_and(|s| !s.is_empty())
            );
            assert_eq!(request.model(), "glm-5.1");
            assert_eq!(request.body.get("max_tokens"), Some(&Value::Number(64.0)));
        }
        let streams = |s: &&Sent| s.body.get("stream") == Some(&Value::Bool(true));
        assert_eq!(sent.iter().filter(streams).count(), 1);
    });
}

#[test]
fn fails_with_exit_1_when_the_endpoint_rejects_the_key() {
    world(|| async {
        let http = endpoint(true);
        let error = live_provider(&http)
            .chat(&JsString::from("s"), user("ping"), Vec::new(), capped())
            .await
            .unwrap_err();
        assert!(error.message.contains("401"), "{}", error.message);
    });
}

/// Not in the TypeScript files: `__proto__` finds the prototype of the class table.
#[test]
fn a_seat_named_like_the_class_tables_prototype_cannot_be_built() {
    world(|| async {
        let error = create(ProviderConfig {
            name: "__proto__".to_owned(),
            credential: keyed("k"),
            base_url: Some("http://127.0.0.1:9/v1".to_owned()),
            ..ProviderConfig::default()
        })
        .err()
        .unwrap();
        assert_eq!(
            (error.name.as_str(), error.message.as_str()),
            ("TypeError", "ProviderClass is not a constructor")
        );
    });
}
