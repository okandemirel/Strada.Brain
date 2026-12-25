//! The constants, the credential union and the per-stream state of `openai.ts`.

use sb_contracts::agents::providers::provider_core_interface::StopReason;
use sb_js::JsString;

pub const MAX_SSE_BUFFER_BYTES: usize = 1024 * 1024; // 1 MB

pub const OPENAI_CHATGPT_RESPONSES_BASE_URL: &str = "https://chatgpt.com/backend-api/codex";

/// The client identity the official codex CLI sends as `originator`.
pub const CODEX_ORIGINATOR: &str = "codex_cli_rs";
/// The Responses-API beta marker the codex CLI sends.
pub const CODEX_OPENAI_BETA: &str = "responses=experimental";

pub(crate) const MAX_RETRIES: f64 = 3.0;
pub(crate) const OFFICIAL_REASONING_MAX_TOKENS: f64 = 32_768.0;

/// `OPENAI_STOP_REASON_MAP[finish_reason] ?? "end_turn"`.
pub fn openai_stop_reason(finish_reason: Option<&JsString>) -> StopReason {
    match finish_reason.and_then(JsString::to_utf8).as_deref() {
        Some("tool_calls") => StopReason::ToolUse,
        Some("length") => StopReason::MaxTokens,
        _ => StopReason::EndTurn,
    }
}

/// `OpenAIProviderAuth`.
#[derive(Clone)]
pub enum OpenAiProviderAuth {
    ApiKey {
        api_key: String,
    },
    ChatGptSubscription(ChatGptSubscriptionAuth),
}

#[derive(Clone, Default)]
pub struct ChatGptSubscriptionAuth {
    pub access_token: Option<String>,
    pub account_id: Option<String>,
    pub auth_file: Option<String>,
    /// The model was picked from this account's served list: send it, not the pinned one.
    pub account_listed_model: Option<bool>,
}

impl From<&str> for OpenAiProviderAuth {
    fn from(api_key: &str) -> Self {
        Self::ApiKey {
            api_key: api_key.to_owned(),
        }
    }
}

/// Per-stream state the extract hooks may keep across deltas.
#[derive(Debug, Default)]
pub struct StreamParseState {
    /// MiniMax: inside a `<think>` block that has not closed yet.
    pub in_think_block: bool,
}
