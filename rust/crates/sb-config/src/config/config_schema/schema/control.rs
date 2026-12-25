//! The fields of conformance, the control loop, interaction, tasks, routing and consensus.

use sb_js::zod::{self, Schema};

use super::super::parse::{bool_from_string, float_in, int_in};

pub(super) fn fields() -> Vec<(&'static str, Schema)> {
    vec![
        ("providerChainStrict", bool_from_string(false)),
        ("conformanceEnabled", bool_from_string(true)),
        ("conformanceFrameworkPathsOnly", bool_from_string(true)),
        ("loopFingerprintThreshold", int_in(1.0, 100.0).prefault("3")),
        ("loopFingerprintWindow", int_in(1.0, 200.0).prefault("20")),
        ("loopDensityThreshold", int_in(1.0, 100.0).prefault("5")),
        ("loopDensityWindow", int_in(1.0, 200.0).prefault("30")),
        ("loopMaxRecoveryEpisodes", int_in(1.0, 50.0).prefault("5")),
        (
            "loopStaleAnalysisThreshold",
            int_in(1.0, 20.0).prefault("3"),
        ),
        ("loopHardCapReplan", int_in(2.0, 20.0).prefault("5")),
        ("loopHardCapBlock", int_in(3.0, 30.0).prefault("8")),
        ("progressAssessmentEnabled", bool_from_string(true)),
        ("daemonFullAutonomy", bool_from_string(false)),
        (
            "interactionMode",
            zod::enumeration(["silent-first", "standard", "phase-driven"])
                .default_value("phase-driven"),
        ),
        (
            "interactionHeartbeatAfterMs",
            int_in(0.0, 86400000.0).prefault("120000"),
        ),
        (
            "interactionHeartbeatIntervalMs",
            int_in(1000.0, 86400000.0).prefault("300000"),
        ),
        (
            "interactionEscalationPolicy",
            zod::enumeration(["hard-blockers-only", "standard"])
                .default_value("hard-blockers-only"),
        ),
        ("taskMaxConcurrent", int_in(1.0, 10.0).prefault("3")),
        (
            "taskMessageBurstWindowMs",
            int_in(0.0, 5000.0).prefault("350"),
        ),
        (
            "taskMessageBurstMaxMessages",
            int_in(1.0, 20.0).prefault("8"),
        ),
        (
            "taskInteractiveMaxIterations",
            int_in(1.0, 10000.0).prefault("25"),
        ),
        (
            "taskInteractiveTokenBudget",
            int_in(10000.0, 10000000.0).prefault("500000"),
        ),
        (
            "taskBackgroundEpochMaxIterations",
            int_in(1.0, 10000.0).prefault("50"),
        ),
        ("taskBackgroundAutoContinue", bool_from_string(true)),
        ("taskInteractiveAutoContinue", bool_from_string(false)),
        (
            "taskBackgroundMaxEpochs",
            int_in(0.0, 1000000.0).prefault("3"),
        ),
        (
            "routingPreset",
            zod::enumeration(["budget", "balanced", "performance"]).default_value("balanced"),
        ),
        ("routingPhaseSwitching", bool_from_string(true)),
        (
            "consensusMode",
            zod::enumeration(["auto", "critical-only", "always", "disabled"]).default_value("auto"),
        ),
        ("consensusThreshold", float_in(0.0, 1.0).prefault("0.5")),
        ("consensusMaxProviders", int_in(1.0, 5.0).prefault("3")),
    ]
}
