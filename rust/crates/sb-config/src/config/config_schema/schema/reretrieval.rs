//! The fields of memory re-retrieval.

use super::super::parse::{bool_from_string, float_in, int_in};
use sb_js::zod::Schema;

pub(super) fn fields() -> Vec<(&'static str, Schema)> {
    vec![
        ("stradaMemoryReRetrievalEnabled", bool_from_string(true)),
        (
            "stradaMemoryReRetrievalInterval",
            int_in(1.0, 100.0).prefault("5"),
        ),
        ("stradaMemoryTopicShiftEnabled", bool_from_string(true)),
        (
            "stradaMemoryTopicShiftThreshold",
            float_in(0.1, 1.0).prefault("0.4"),
        ),
        (
            "stradaMemoryMaxReRetrievals",
            int_in(1.0, 100.0).prefault("10"),
        ),
        (
            "stradaMemoryReRetrievalTimeoutMs",
            int_in(100.0, 60000.0).prefault("5000"),
        ),
        (
            "stradaMemoryReRetrievalMemoryLimit",
            int_in(1.0, 50.0).prefault("3"),
        ),
        (
            "stradaMemoryReRetrievalRagTopK",
            int_in(1.0, 50.0).prefault("6"),
        ),
    ]
}
