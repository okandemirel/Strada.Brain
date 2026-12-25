//! The fields of retrieval.

use sb_js::zod::{self, Schema};

use super::super::parse::{bool_from_string, int_in};

pub(super) fn fields() -> Vec<(&'static str, Schema)> {
    vec![
        ("ragEnabled", bool_from_string(true)),
        (
            "embeddingProvider",
            embedding_provider().default_value("auto"),
        ),
        ("embeddingModel", zod::string().optional()),
        ("embeddingBaseUrl", zod::string().optional()),
        ("embeddingDimensions", int_in(128.0, 3072.0).optional()),
        (
            "ragContextMaxTokens",
            int_in(500.0, 16000.0).prefault("4000"),
        ),
    ]
}

fn embedding_provider() -> Schema {
    zod::enumeration([
        "auto",
        "openai",
        "deepseek",
        "mistral",
        "together",
        "fireworks",
        "qwen",
        "gemini",
        "ollama",
    ])
}
