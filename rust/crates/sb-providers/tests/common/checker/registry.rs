//! Providers and chains built from a configuration.

use std::cell::RefCell;
use std::rc::Rc;

use crate::common::Sync;
use sb_config::config::config_types::types::providers::{AnthropicAuthMode, OpenAiAuthMode};
use sb_config::config::model_selection_settings::ModelPin;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::json::{self, Value};
use sb_net::net::{Fetch, RequestInit, Response, Thrown as NetThrown};
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_registry::*;
use sb_providers::agents::providers::selection::model_pins::install_model_pins;
use sb_providers::agents::providers::selection::seat_price::feed_provider_for_seat;
use sb_providers::common::cli_process::SyncResult;
use sb_rt::Task;

use super::overlap::message_of;
use super::values::*;

#[derive(Default)]
struct Http(RefCell<Vec<Value>>);

impl Fetch for Http {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, NetThrown>> {
        let model = match &init.body {
            Some(sb_security::security::browser_security::FetchBody::Text(body)) => {
                json::parse(body).ok().and_then(|b| b.get("model").cloned())
            }
            _ => None,
        };
        let header = |name: &str| {
            let held = init
                .headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name));
            or_null(held.map(|(_, v)| v.as_str()))
        };
        self.0.borrow_mut().push(Value::Array(vec![
            s(url),
            or_null(model),
            header("authorization"),
            header("x-api-key"),
        ]));
        let task = Task::pending();
        task.settle(Err(NetThrown::Undefined));
        task
    }
}

fn deps(http: &Rc<Http>) -> ProviderDeps {
    let nowhere = "/nonexistent-w3-prv3";
    ProviderDeps {
        http: http.clone(),
        env: sb_log::runtime_paths::Env::from(
            ["HOME", "CODEX_HOME"].map(|k| (k.to_owned(), nowhere.to_owned())),
        )
        .into(),
        spawn_sync: Rc::new(Sync::returning(SyncResult {
            status: Some(1),
            ..SyncResult::default()
        })),
    }
}

fn credential(v: &Value) -> ProviderCredential {
    ProviderCredential {
        api_key: opt(v, "apiKey"),
        anthropic_auth_mode: AnthropicAuthMode::parse(&text(v, "anthropicAuthMode")),
        anthropic_auth_token: opt(v, "anthropicAuthToken"),
        openai_auth_mode: OpenAiAuthMode::parse(&text(v, "openaiAuthMode")),
        openai_chatgpt_auth_file: None,
        openai_subscription_access_token: opt(v, "openaiSubscriptionAccessToken"),
        openai_subscription_account_id: opt(v, "openaiSubscriptionAccountId"),
    }
}

fn pins_of(input: &Value) -> Vec<ModelPin> {
    let pin = |p: &Value| ModelPin {
        seat: text(p, "seat"),
        model: text(p, "model"),
    };
    list(input, "pins").iter().map(pin).collect()
}

/// By name, as the recorder sorts them.
fn capabilities_json(c: &ProviderCapabilities) -> Value {
    let or_absent = |v: Option<Value>| v.unwrap_or(Value::Undefined);
    let features = c.special_features.as_ref();
    obj([
        (
            "contextWindow",
            or_absent(c.context_window.map(Value::from)),
        ),
        (
            "firstResponseTimeoutMs",
            or_absent(c.first_response_timeout_ms.map(Value::from)),
        ),
        ("maxTokens", c.max_tokens.into()),
        (
            "reasoningEffort",
            or_absent(c.reasoning_effort.map(|e| s(e.as_str()))),
        ),
        (
            "specialFeatures",
            or_absent(features.map(|f| Value::Array(f.iter().map(s).collect()))),
        ),
        ("streaming", c.streaming.into()),
        (
            "structuredOutput",
            or_absent(c.structured_output.map(Value::from)),
        ),
        ("structuredStreaming", c.structured_streaming.into()),
        ("systemPrompt", c.system_prompt.into()),
        (
            "thinkingSupported",
            or_absent(c.thinking_supported.map(Value::from)),
        ),
        ("toolCalling", c.tool_calling.into()),
        ("vision", c.vision.into()),
    ])
}

pub async fn create(input: &Value) -> Result<Value, AppError> {
    let http = Rc::new(Http::default());
    let remove = install_model_pins(Rc::new(pins_of(input)));
    let config = ProviderConfig {
        name: text(input, "name"),
        credential: credential(input.get("credential").unwrap()),
        model: opt(input, "model"),
        base_url: opt(input, "baseUrl"),
        account_listed_model: flag(input, "accountListedModel"),
    };
    let built = create_provider(&config, &deps(&http));
    remove();
    let provider = built?;
    if flag(input, "asks") == Some(true) {
        let hi = vec![message_of(&obj([
            ("role", s("user")),
            ("content", s("hi")),
        ]))];
        // Only the request counts.
        let _ = provider.chat(&"s".into(), hi, Vec::new(), None).await;
    }
    let sent = http.0.borrow().first().cloned();
    Ok(obj([
        ("name", s(provider.name())),
        ("capabilities", capabilities_json(&provider.capabilities())),
        ("sent", or_null(sent)),
        ("feed", s(feed_provider_for_seat(&config.name))),
    ]))
}

fn member_of(m: &Value) -> ChainMember {
    ChainMember {
        seat: text(m, "seat"),
        model: opt(m, "model"),
        newcomer: flag(m, "newcomer"),
        account_listed_model: flag(m, "accountListedModel"),
    }
}

pub fn build(input: &Value) -> Value {
    let record = |key: &str| -> Vec<(String, String)> {
        let held = pairs(input, key).into_iter();
        held.map(|(k, v)| (k, string(&v).unwrap())).collect()
    };
    let remove = install_model_pins(Rc::new(pins_of(input)));
    let held = pairs(input, "credentials").into_iter();
    let credentials: Vec<_> = held.map(|(k, v)| (k, credential(&v))).collect();
    let overrides = ChainOverrides {
        models: record("models"),
        base_urls: record("baseUrls"),
        members: input
            .get("members")
            .map(|_| list(input, "members").iter().map(member_of).collect()),
        ..ChainOverrides::default()
    };
    let deps = deps(&Rc::new(Http::default()));
    let built = build_provider_chain(
        &strings(input, "names"),
        &credentials,
        overrides,
        &deps,
        &new_health(),
    );
    remove();
    match built {
        Ok(chain) => obj([
            ("name", s(chain.name())),
            ("count", (chain.provider_count().unwrap() as f64).into()),
            ("capabilities", capabilities_json(&chain.capabilities())),
            ("logs", log_lines()),
        ]),
        Err(e) => obj([("threw", s(e.message)), ("logs", log_lines())]),
    }
}
