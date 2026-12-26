//! The hand-written registry, and how the feeds fill it.

use std::cell::OnceCell;
use std::rc::Rc;

use sb_rt::date_now;

use super::{ModelInfo, Models};
use crate::agents::providers::claude_model_catalog::CLAUDE_MODEL_CATALOG;
use crate::agents::providers::selection::model_facts::ModelFactsStore;

/// id, provider, context window, max output, input price, output price, vision, thinking.
/// Every row supports tool calling and streaming.
type Row = (&'static str, &'static str, f64, f64, f64, f64, bool, bool);

#[rustfmt::skip]
const DECLARED: [Row; 19] = [
    ("gpt-5.4", "openai", 1_050_000.0, 128_000.0, 2.5, 15.0, true, true),
    ("gpt-5.2", "openai", 128_000.0, 128_000.0, 1.75, 14.0, true, true),
    ("gemini-3.1-pro-preview", "gemini", 1_000_000.0, 65_000.0, 2.0, 12.0, true, true),
    ("gemini-3-flash-preview", "gemini", 1_000_000.0, 65_000.0, 0.5, 3.0, true, false),
    ("deepseek-chat", "deepseek", 128_000.0, 8_000.0, 0.28, 0.42, false, true),
    ("kimi-for-coding", "kimi", 262_000.0, 65_000.0, 0.6, 2.5, false, false),
    ("MiniMax-M2.7", "minimax", 204_800.0, 131_072.0, 0.30, 1.20, false, true),
    ("MiniMax-M2.7-highspeed", "minimax", 204_800.0, 131_072.0, 0.30, 1.20, false, true),
    ("MiniMax-M2.5", "minimax", 196_608.0, 65_536.0, 0.12, 0.99, false, true),
    ("MiniMax-M2.5-highspeed", "minimax", 196_608.0, 65_536.0, 0.12, 0.99, false, true),
    ("qwen3.5-plus", "qwen", 1_000_000.0, 65_000.0, 0.18, 1.56, false, true),
    ("mistral-large-3", "mistral", 262_000.0, 8_000.0, 0.5, 1.5, true, false),
    ("llama3.3", "ollama", 8_000.0, 4_000.0, 0.0, 0.0, false, false),
    // OpenCode (Zen/Go). Only the Zen default is keyed bare; the others keep the namespace,
    // whose bare names the feeds list under their makers.
    ("qwen3.6-plus", "opencode", 128_000.0, 8_192.0, 0.60, 3.00, true, false),
    ("opencode/gpt-5.5", "opencode", 128_000.0, 8_192.0, 1.75, 14.00, true, true),
    ("opencode/claude-sonnet-4-6", "opencode", 128_000.0, 8_192.0, 3.00, 15.00, true, true),
    ("opencode/deepseek-v4-flash", "opencode", 128_000.0, 8_192.0, 0.50, 2.00, false, true),
    ("opencode/glm-5.1", "opencode", 128_000.0, 8_192.0, 0.30, 1.20, false, false),
    ("opencode/kimi-k2.6", "opencode", 128_000.0, 8_192.0, 0.60, 3.00, false, false),
];

fn build() -> Models {
    let now = date_now();
    let claude = CLAUDE_MODEL_CATALOG.iter().map(|row| ModelInfo {
        id: row.id.to_owned(),
        provider: row.provider.to_owned(),
        context_window: row.context_window,
        max_output_tokens: row.max_output_tokens,
        input_price_per_million: Some(row.input_price_per_million),
        output_price_per_million: Some(row.output_price_per_million),
        supports_vision: row.supports_vision,
        supports_thinking: row.supports_thinking,
        supports_tool_calling: row.supports_tool_calling,
        supports_streaming: row.supports_streaming,
        last_updated: now,
    });
    let others = DECLARED.iter().map(|row| {
        let &(id, provider, context_window, max_output_tokens, input, output, vision, thinking) =
            row;
        ModelInfo {
            id: id.to_owned(),
            provider: provider.to_owned(),
            context_window,
            max_output_tokens,
            input_price_per_million: Some(input),
            output_price_per_million: Some(output),
            supports_vision: vision,
            supports_thinking: thinking,
            supports_tool_calling: true,
            supports_streaming: true,
            last_updated: now,
        }
    });
    claude
        .chain(others)
        .map(|model| (model.id.clone(), model))
        .collect()
}

thread_local! {
    static HARDCODED: OnceCell<Rc<Models>> = const { OnceCell::new() };
}

/// `HARDCODED_MODELS`. The original stamps it when the module is loaded; here, at first use.
pub fn hardcoded_models() -> Rc<Models> {
    HARDCODED.with(|held| held.get_or_init(|| Rc::new(build())).clone())
}

/// Adds the declared models. A declared row keeps its id and provider and fills what the feeds
/// do not state; where a feed lists the model under that provider, the feed wins.
pub(super) fn fill_from_static_catalog(models: &mut Models, facts: &ModelFactsStore) {
    for (id, declared) in hardcoded_models().iter() {
        let mut row = declared.clone();
        if let Some(feed) = facts.get(&declared.provider, id) {
            row.context_window = feed.context_window.unwrap_or(row.context_window);
            row.max_output_tokens = feed.max_output_tokens.unwrap_or(row.max_output_tokens);
            row.input_price_per_million = feed.input_price_per_million;
            row.output_price_per_million = feed.output_price_per_million;
            row.supports_vision = feed.supports_vision.unwrap_or(row.supports_vision);
            row.supports_tool_calling = feed
                .supports_tool_calling
                .unwrap_or(row.supports_tool_calling);
            row.supports_thinking = feed.supports_thinking.unwrap_or(row.supports_thinking);
        }
        models.replace(id.clone(), row);
    }
}
