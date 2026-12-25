//! The types of `agents/providers/model-intelligence.ts` this unit needs.

#[derive(Clone, Debug, PartialEq)]
pub struct ModelInfo {
    pub id: String,
    pub provider: String,
    pub context_window: f64,
    pub max_output_tokens: f64,
    /// Absent: the price is unknown. 0 means free by rule, never "not stated".
    pub input_price_per_million: Option<f64>,
    pub output_price_per_million: Option<f64>,
    pub supports_vision: bool,
    pub supports_thinking: bool,
    pub supports_tool_calling: bool,
    pub supports_streaming: bool,
    pub last_updated: f64,
}
