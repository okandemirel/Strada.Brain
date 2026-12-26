//! The pipeline, and the decision to run it.

use sb_js::{JsError, JsString};

use crate::agents::message::{Message, message};

use super::model::{estimate_tokens, flatten, group_messages};
use super::stages::{hard_truncation, summarization, tool_result_compaction};
use super::summary::{cap_rolling_summary, partition_summary};

/// Trigger compaction when tokens exceed this fraction of the context window.
pub const COMPACTION_TRIGGER_RATIO: f64 = 0.7;
/// Target token budget as a fraction of the context window.
pub const COMPACTION_TARGET_RATIO: f64 = 0.6;
/// Context window when the provider's capabilities are unavailable.
pub const DEFAULT_CONTEXT_WINDOW: f64 = 128_000.0;

#[derive(Clone, Debug, Default)]
pub struct CompactionOptions {
    /// Target token budget.
    pub max_tokens: f64,
    /// Number of recent groups to always preserve. Default: 4.
    pub preserve_recent: Option<usize>,
    /// Accepted as the callers pass it; no stage reads it.
    pub max_groups: Option<usize>,
    /// Summary of a previous compaction, counted and merged into the new one.
    pub previous_summary: Option<JsString>,
}

#[derive(Clone, Debug)]
pub struct CompactionResult {
    /// The compacted conversation, free of system-role entries.
    pub messages: Vec<Message>,
    pub summary: Option<JsString>,
    pub compacted: bool,
    pub stage_applied: Option<&'static str>,
    pub original_tokens: f64,
    pub final_tokens: f64,
}

fn with_summary(messages: &[Message], previous: Option<&JsString>) -> Vec<Message> {
    let mut working = Vec::with_capacity(messages.len() + 1);
    if let Some(previous) = previous.filter(|p| !p.is_empty()) {
        working.push(message("system", previous.clone()));
    }
    working.extend_from_slice(messages);
    working
}

/// Runs the pipeline, stopping as soon as the total is within the budget.
pub fn compact_session(
    messages: &[Message],
    options: &CompactionOptions,
) -> Result<CompactionResult, JsError> {
    let max_tokens = options.max_tokens;
    let preserve_recent = options.preserve_recent.unwrap_or(4);
    let previous = options.previous_summary.as_ref().filter(|p| !p.is_empty());
    let working = with_summary(messages, previous);
    let original_tokens = estimate_tokens(&working, 0.0)?;

    if original_tokens <= max_tokens {
        return Ok(CompactionResult {
            messages: messages.to_vec(),
            // Capped here too, so this path never carries an over-cap summary on.
            summary: previous.map(cap_rolling_summary),
            compacted: false,
            stage_applied: None,
            original_tokens,
            final_tokens: original_tokens,
        });
    }

    let finished = |flat: &[Message], stage, final_tokens| {
        let (messages, summary) = partition_summary(flat)?;
        Ok::<_, JsError>(CompactionResult {
            messages,
            summary,
            compacted: true,
            stage_applied: Some(stage),
            original_tokens,
            final_tokens,
        })
    };

    let mut groups = tool_result_compaction(group_messages(&working)?)?;
    let flat = flatten(&groups);
    let tokens = estimate_tokens(&flat, 0.0)?;
    if tokens <= max_tokens {
        return finished(&flat, "tool_result_compaction", tokens);
    }

    groups = summarization(groups, preserve_recent)?;
    let flat = flatten(&groups);
    let tokens = estimate_tokens(&flat, 0.0)?;
    if tokens <= max_tokens {
        return finished(&flat, "summarization", tokens);
    }

    let flat = hard_truncation(&flat, max_tokens)?;
    let tokens = estimate_tokens(&flat, 0.0)?;
    finished(&flat, "hard_truncation", tokens)
}

/// Floor for the retry target so a short conversation is not shredded.
pub const RETRY_COMPACTION_FLOOR_TOKENS: f64 = 8_000.0;

/// Whether the message of what was thrown names a hard timeout; "" for a thrown value that is
/// neither an error nor a string.
pub fn is_hard_timeout_error(message: &str) -> bool {
    message.contains("hard-timeout")
}

/// `Math.max`.
fn js_max(values: &[f64]) -> f64 {
    values.iter().fold(f64::NEG_INFINITY, |most, &value| {
        if most.is_nan() || value.is_nan() {
            f64::NAN
        } else {
            most.max(value)
        }
    })
}

/// Compact to half the current estimate (never below the floor), keeping the last two groups.
pub fn compact_for_retry(
    messages: &[Message],
    previous_summary: Option<JsString>,
) -> Result<CompactionResult, JsError> {
    let working = with_summary(messages, previous_summary.as_ref());
    let estimate = estimate_tokens(&working, 0.0)?;
    let max_tokens = js_max(&[RETRY_COMPACTION_FLOOR_TOKENS, (estimate / 2.0).floor()]);
    compact_session(
        messages,
        &CompactionOptions {
            max_tokens,
            preserve_recent: Some(2),
            max_groups: Some(20),
            previous_summary,
        },
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompactionDecision {
    /// The larger of the estimate (tools included) and the provider's observed input tokens.
    pub token_estimate: f64,
    pub trigger: bool,
    /// Target for the pipeline when triggered.
    pub max_tokens: f64,
    /// Tool schema tokens as a share of the window.
    pub tool_share: f64,
    /// Compaction cannot make room, the offer of tools must shrink.
    pub tool_share_exceeded: bool,
}

pub const COMPACTION_TARGET_FLOOR_TOKENS: f64 = 8_000.0;
/// The conversation keeps at least this share of the window whatever the tool schemas cost.
pub const COMPACTION_CONVERSATION_FLOOR_RATIO: f64 = 0.35;
pub const TOOL_SHARE_WARN_RATIO: f64 =
    COMPACTION_TARGET_RATIO - COMPACTION_CONVERSATION_FLOOR_RATIO;

#[derive(Clone, Copy, Debug, Default)]
pub struct CompactionDecisionInput {
    pub estimated_tokens: f64,
    pub tool_tokens: Option<f64>,
    pub observed_input_tokens: Option<f64>,
    pub context_window: f64,
}

pub fn decide_compaction(input: CompactionDecisionInput) -> CompactionDecision {
    let tool_tokens = js_max(&[0.0, input.tool_tokens.unwrap_or(0.0)]);
    let observed = js_max(&[0.0, input.observed_input_tokens.unwrap_or(0.0)]);
    let token_estimate = js_max(&[input.estimated_tokens + tool_tokens, observed]);
    let trigger = token_estimate > input.context_window * COMPACTION_TRIGGER_RATIO;
    let tool_share = if input.context_window > 0.0 {
        tool_tokens / input.context_window
    } else {
        0.0
    };
    let max_tokens = js_max(&[
        COMPACTION_TARGET_FLOOR_TOKENS,
        (input.context_window * COMPACTION_CONVERSATION_FLOOR_RATIO).floor(),
        (input.context_window * COMPACTION_TARGET_RATIO).floor() - tool_tokens,
    ]);
    CompactionDecision {
        token_estimate,
        trigger,
        max_tokens,
        tool_share,
        tool_share_exceeded: tool_share > TOOL_SHARE_WARN_RATIO,
    }
}

/// About 4 characters per token.
pub fn tool_schema_tokens(tool_chars: f64) -> f64 {
    (js_max(&[0.0, tool_chars]) / 4.0).ceil()
}
