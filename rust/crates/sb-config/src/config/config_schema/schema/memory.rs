//! The fields of memory, its decay and consolidation.

use sb_js::zod::{self, Schema};

use super::super::parse::{bool_from_string, float_in, int_in, text};

pub(super) fn fields() -> Vec<(&'static str, Schema)> {
    vec![
        ("memoryEnabled", bool_from_string(true)),
        (
            "memoryDbPath",
            zod::string()
                .refine(|p| !text(p).contains(".."))
                .message("Path must not contain '..' (path traversal)")
                .default_value(".strada-memory"),
        ),
        (
            "memoryBackend",
            zod::enumeration(["agentdb", "file"]).default_value("agentdb"),
        ),
        ("memoryDimensions", int_in(64.0, 4096.0).prefault("1536")),
        ("memoryAutoTiering", bool_from_string(false)),
        (
            "memoryAutoTieringIntervalMs",
            int_in(10000.0, 3600000.0).prefault("300000"),
        ),
        (
            "memoryPromotionThreshold",
            int_in(1.0, 1000.0).prefault("5"),
        ),
        (
            "memoryDemotionTimeoutDays",
            int_in(1.0, 365.0).prefault("7"),
        ),
        (
            "memoryTierWorkingMax",
            int_in(10.0, 10000.0).prefault("100"),
        ),
        (
            "memoryTierEphemeralMax",
            int_in(10.0, 100000.0).prefault("1000"),
        ),
        (
            "memoryTierPersistentMax",
            int_in(10.0, 1000000.0).prefault("10000"),
        ),
        (
            "memoryEphemeralTtlHours",
            int_in(1.0, 8760.0).prefault("24"),
        ),
        ("memoryDecayEnabled", bool_from_string(true)),
        (
            "memoryDecayLambdaWorking",
            float_in(0.001, 1.0).prefault("0.10"),
        ),
        (
            "memoryDecayLambdaEphemeral",
            float_in(0.001, 1.0).prefault("0.05"),
        ),
        (
            "memoryDecayLambdaPersistent",
            float_in(0.001, 1.0).prefault("0.01"),
        ),
        (
            "memoryDecayExemptDomains",
            zod::string().default_value("instinct,analysis-cache"),
        ),
        (
            "memoryDecayTimeoutMs",
            int_in(1000.0, 300000.0).prefault("30000"),
        ),
        ("memoryConsolidationEnabled", bool_from_string(true)),
        (
            "memoryConsolidationIdleMinutes",
            int_in(1.0, 1440.0).prefault("5"),
        ),
        (
            "memoryConsolidationThreshold",
            float_in(0.5, 0.99).prefault("0.85"),
        ),
        (
            "memoryConsolidationBatchSize",
            int_in(5.0, 200.0).prefault("50"),
        ),
        (
            "memoryConsolidationMinClusterSize",
            int_in(2.0, 20.0).prefault("2"),
        ),
        (
            "memoryConsolidationMaxDepth",
            int_in(1.0, 10.0).prefault("3"),
        ),
        (
            "memoryConsolidationModelTier",
            zod::enumeration(["local", "cheap", "standard", "premium"]).default_value("cheap"),
        ),
    ]
}
