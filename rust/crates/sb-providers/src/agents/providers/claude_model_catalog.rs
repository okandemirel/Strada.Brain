//! `agents/providers/claude-model-catalog.ts`: the Claude rows of the static model catalogue.

/// A `ModelInfo` without its `lastUpdated`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClaudeModelRow {
    pub id: &'static str,
    pub provider: &'static str,
    pub context_window: f64,
    pub max_output_tokens: f64,
    pub input_price_per_million: f64,
    pub output_price_per_million: f64,
    pub supports_vision: bool,
    pub supports_thinking: bool,
    pub supports_tool_calling: bool,
    pub supports_streaming: bool,
}

const fn row(
    id: &'static str,
    context_window: f64,
    max_output_tokens: f64,
    input_price_per_million: f64,
    output_price_per_million: f64,
) -> ClaudeModelRow {
    ClaudeModelRow {
        id,
        provider: "claude",
        context_window,
        max_output_tokens,
        input_price_per_million,
        output_price_per_million,
        supports_vision: true,
        supports_thinking: true,
        supports_tool_calling: true,
        supports_streaming: true,
    }
}

/// Anthropic model ids are complete as published: a date suffix is never appended to an alias.
pub const CLAUDE_MODEL_CATALOG: [ClaudeModelRow; 6] = [
    row("claude-opus-5", 1_000_000.0, 128_000.0, 5.0, 25.0),
    row("claude-sonnet-5", 1_000_000.0, 128_000.0, 3.0, 15.0),
    row("claude-opus-4-8", 1_000_000.0, 128_000.0, 5.0, 25.0),
    row("claude-sonnet-4-6", 1_000_000.0, 128_000.0, 3.0, 15.0),
    row("claude-opus-4-6", 1_000_000.0, 128_000.0, 5.0, 25.0),
    row("claude-haiku-4-5", 200_000.0, 64_000.0, 1.0, 5.0),
];

/// The cap for a model the rows do not name: too high is a 400 on every call.
const UNLISTED_CLAUDE_MAX_OUTPUT_TOKENS: f64 = 8_192.0;

/// The largest `max_tokens` the Anthropic SDK sends without streaming:
/// `floor(128_000 * 10 / 60)`.
pub const CLAUDE_NONSTREAMING_MAX_TOKENS: f64 = 21_333.0;

/// `model` without a `-YYYYMMDD` suffix.
fn undated(model: &str) -> &str {
    model
        .rsplit_once('-')
        .filter(|(_, date)| {
            date.encode_utf16().count() == 8 && date.bytes().all(|b| b.is_ascii_digit())
        })
        .map_or(model, |(alias, _)| alias)
}

fn catalog_row(model: &str) -> Option<&'static ClaudeModelRow> {
    let undated = undated(model);
    CLAUDE_MODEL_CATALOG
        .iter()
        .find(|row| row.id == model || row.id == undated)
}

pub fn is_listed_claude_model(model: &str) -> bool {
    catalog_row(model).is_some()
}

/// The output limit, thinking included, of a model id as configured (dated or not).
pub fn claude_max_output_tokens(model: &str) -> f64 {
    catalog_row(model).map_or(UNLISTED_CLAUDE_MAX_OUTPUT_TOKENS, |row| {
        row.max_output_tokens
    })
}
