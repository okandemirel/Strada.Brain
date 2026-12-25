//! The fields of streaming, shell and the LLM timeouts.

use super::super::parse::{bool_from_string, int_in};
use sb_js::zod::Schema;

use crate::config::config_types::defaults::{
    DEFAULT_LLM_PROVIDER_FIRST_RESPONSE_TIMEOUT_MS, DEFAULT_LLM_STREAM_INITIAL_TIMEOUT_MS,
    DEFAULT_LLM_STREAM_STALL_TIMEOUT_MS,
};

pub(super) fn fields() -> Vec<(&'static str, Schema)> {
    vec![
        ("streamingEnabled", bool_from_string(true)),
        ("shellEnabled", bool_from_string(true)),
        (
            "llmStreamInitialTimeoutMs",
            int_in(1.0, 3600000.0)
                .prefault(DEFAULT_LLM_STREAM_INITIAL_TIMEOUT_MS.to_string().as_str()),
        ),
        (
            "llmStreamStallTimeoutMs",
            int_in(1.0, 3600000.0)
                .prefault(DEFAULT_LLM_STREAM_STALL_TIMEOUT_MS.to_string().as_str()),
        ),
        (
            "llmProviderFirstResponseTimeoutMs",
            int_in(1.0, 3600000.0).prefault(
                DEFAULT_LLM_PROVIDER_FIRST_RESPONSE_TIMEOUT_MS
                    .to_string()
                    .as_str(),
            ),
        ),
    ]
}
