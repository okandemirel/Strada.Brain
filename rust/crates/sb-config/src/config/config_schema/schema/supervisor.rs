//! The fields of the supervisor.

use sb_js::zod::{self, Schema};

use super::super::parse::{bool_from_string, float_in, int_in};

pub(super) fn fields() -> Vec<(&'static str, Schema)> {
    vec![
        ("stradaSupervisorEnabled", bool_from_string(true)),
        (
            "stradaSupervisorComplexityThreshold",
            zod::enumeration(["moderate", "complex"]).default_value("complex"),
        ),
        (
            "stradaSupervisorMaxParallelNodes",
            int_in(1.0, 16.0).prefault("4"),
        ),
        (
            "stradaSupervisorNodeTimeoutMs",
            int_in(10000.0, 7200000.0).prefault("3600000"),
        ),
        (
            "stradaSupervisorVerificationMode",
            zod::enumeration(["always", "critical-only", "sampling", "disabled"])
                .default_value("critical-only"),
        ),
        (
            "stradaSupervisorVerificationBudgetPct",
            int_in(0.0, 50.0).prefault("15"),
        ),
        (
            "stradaSupervisorTriageProvider",
            zod::string().default_value("groq"),
        ),
        (
            "stradaSupervisorMaxFailureBudget",
            int_in(0.0, 20.0).prefault("3"),
        ),
        (
            "stradaSupervisorDiversityCap",
            float_in(0.0, 1.0).prefault("0.6"),
        ),
    ]
}
