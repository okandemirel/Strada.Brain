//! `agents/providers/opencode.ts`: OpenCode Zen/Go.

use std::sync::OnceLock;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    AssistantMessage, ProviderCapabilities, ReasoningEffort,
};
use sb_js::JsString;
use sb_js::json::Object;
use sb_js::number::to_number;
use sb_log::runtime_paths::{self, Env};

use super::chat_scope::{chat_session_id, current_chat_id};
use super::openai::{
    Dialect, OpenAiProvider, ProviderDeps, ProviderSpec, assistant_tool_call_message, features,
    retained_reasoning_content, set_header,
};
use super::uuid::random_uuid;

pub const OPENCODE_ZEN_BASE_URL: &str = "https://opencode.ai/zen/v1";
pub const OPENCODE_GO_BASE_URL: &str = "https://opencode.ai/zen/go/v1";

/// What the original computes once, when the module loads: right after the first `.env`, so that
/// a reload does not change it.
struct Loaded {
    max_tokens: f64,
    context_window: f64,
}

fn number_of(env: &Env, name: &str) -> f64 {
    env.get(name).map_or(f64::NAN, |v| to_number(v))
}

fn loaded(env: &Env) -> &'static Loaded {
    static LOADED: OnceLock<Loaded> = OnceLock::new();
    LOADED.get_or_init(|| {
        let first = runtime_paths::loaded_env();
        let env = first.as_ref().unwrap_or(env);
        Loaded {
            max_tokens: max_tokens_from(env),
            context_window: context_window_from(env),
        }
    })
}

/// `OPENCODE_MAX_TOKENS`: floored before the positivity check.
pub fn max_tokens_from(env: &Env) -> f64 {
    let raw = number_of(env, "OPENCODE_MAX_TOKENS").floor();
    if raw.is_finite() && raw >= 1.0 {
        raw
    } else {
        16_384.0
    }
}

/// `OPENCODE_CONTEXT_WINDOW`: floor 8192.
pub fn context_window_from(env: &Env) -> f64 {
    let raw = number_of(env, "OPENCODE_CONTEXT_WINDOW").floor();
    if raw.is_finite() && raw >= 8192.0 {
        raw
    } else {
        128_000.0
    }
}

/// `OPENCODE_FIRST_RESPONSE_TIMEOUT_MS`, when it is a usable number.
fn timeout_override(env: &Env) -> Option<f64> {
    let raw = env.get("OPENCODE_FIRST_RESPONSE_TIMEOUT_MS")?;
    if sb_js::trim(raw).is_empty() {
        return None;
    }
    let parsed = to_number(raw);
    (parsed.is_finite() && parsed > 0.0).then_some(parsed)
}

struct OpencodeDialect {
    session_id: String,
}

impl Dialect for OpencodeDialect {
    fn overrides_headers(&self) -> bool {
        true
    }

    fn adapt_headers(&self, headers: &mut Vec<(String, String)>) {
        set_header(headers, "User-Agent", "Strada.Brain/1.0");
        // One id per conversation: the chat's when the call serves one.
        let session =
            current_chat_id().map_or_else(|| self.session_id.clone(), |id| chat_session_id(&id));
        set_header(headers, "x-opencode-session", &session);
    }

    /// The reasoning goes back on tool-call turns; the API demands the field.
    fn assistant_tool_call_message(&self, msg: &AssistantMessage, _model: &str) -> Object {
        let mut built = assistant_tool_call_message(msg, |_, _| {});
        let reasoning = retained_reasoning_content(msg)
            .unwrap_or_else(|| JsString::from("(reasoning not retained)"));
        built.insert("reasoning_content", reasoning);
        built
    }
}

/// `new OpencodeProvider(apiKey, model, baseUrl, label)`: the label is this instance's name,
/// and a leading `opencode/` is cut from the model.
pub fn new(
    api_key: &str,
    model: &str,
    base_url: &str,
    label: &str,
    deps: ProviderDeps,
) -> Result<OpenAiProvider, AppError> {
    let loaded = loaded(&deps.env);
    let effort = deps
        .env
        .get("OPENCODE_REASONING_EFFORT")
        .map_or("low", |v| v);
    let parsed = ReasoningEffort::parse(effort);
    // An empty value is an effort too: it is not sent, and a refusal still corrects it.
    let raw_effort = parsed.is_none().then(|| effort.to_owned());
    let capabilities = ProviderCapabilities {
        max_tokens: loaded.max_tokens,
        streaming: true,
        structured_streaming: false,
        tool_calling: true,
        vision: true,
        system_prompt: true,
        context_window: Some(loaded.context_window),
        thinking_supported: Some(false),
        structured_output: None,
        reasoning_effort: parsed,
        first_response_timeout_ms: Some(timeout_override(&deps.env).unwrap_or(300_000.0)),
        special_features: Some(features(["coding", "function_calling", "json_mode"])),
    };
    let model = model.strip_prefix("opencode/").unwrap_or(model);
    let session_id = random_uuid()?;
    OpenAiProvider::with_spec(
        ProviderSpec {
            name: label.to_owned(),
            auth: api_key.into(),
            model: model.to_owned(),
            base_url: base_url.to_owned(),
            capabilities: Some(capabilities),
            dialect: Box::new(OpencodeDialect { session_id }),
            raw_effort,
        },
        deps,
    )
}
