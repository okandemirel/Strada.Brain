//! The fields of learning, goals, provider concurrency, tool chains and cross-session settings.

use sb_js::json::{self, Value};
use sb_js::zod::{self, Schema};

use super::super::parse::{bool_from_string, float_in, int_in, text};

pub(super) fn fields() -> Vec<(&'static str, Schema)> {
    vec![
        ("bayesianEnabled", bool_from_string(true)),
        (
            "bayesianDeprecatedThreshold",
            float_in(0.1, 0.5).prefault("0.3"),
        ),
        (
            "bayesianActiveThreshold",
            float_in(0.5, 0.9).prefault("0.7"),
        ),
        (
            "bayesianEvolutionThreshold",
            float_in(0.8, 0.99).prefault("0.9"),
        ),
        (
            "bayesianAutoEvolveThreshold",
            float_in(0.9, 1.0).prefault("0.95"),
        ),
        ("bayesianMaxInitial", float_in(0.3, 0.8).prefault("0.5")),
        ("bayesianCoolingPeriodDays", int_in(1.0, 30.0).prefault("7")),
        (
            "bayesianCoolingMinObservations",
            int_in(3.0, 50.0).prefault("10"),
        ),
        (
            "bayesianCoolingMaxFailures",
            int_in(2.0, 10.0).prefault("3"),
        ),
        (
            "bayesianPromotionMinObservations",
            int_in(10.0, 100.0).prefault("25"),
        ),
        (
            "bayesianVerdictCleanSuccess",
            float_in(0.5, 1.0).prefault("0.9"),
        ),
        (
            "bayesianVerdictRetrySuccess",
            float_in(0.3, 0.8).prefault("0.6"),
        ),
        ("bayesianVerdictFailure", float_in(0.0, 0.5).prefault("0.2")),
        ("stradaConfidenceWeights", confidence_weights()),
        (
            "stradaMaxInstincts",
            int_in(10.0, 100000.0).prefault("1000"),
        ),
        (
            "stradaDetectionWindowSize",
            int_in(5.0, 200.0).prefault("20"),
        ),
        (
            "stradaPeriodicExtractionInterval",
            int_in(10000.0, 3600000.0).prefault("300000"),
        ),
        ("goalMaxDepth", int_in(1.0, 5.0).prefault("3")),
        (
            "providerMaxConcurrentRequests",
            int_in(1.0, 20.0).prefault("3"),
        ),
        ("toolChainEnabled", bool_from_string(true)),
        ("toolChainMinOccurrences", int_in(2.0, 20.0).prefault("3")),
        (
            "toolChainSuccessRateThreshold",
            float_in(0.5, 1.0).prefault("0.8"),
        ),
        ("toolChainMaxActive", int_in(1.0, 50.0).prefault("10")),
        ("toolChainMaxAgeDays", int_in(1.0, 365.0).prefault("30")),
        (
            "toolChainLlmBudgetPerCycle",
            int_in(1.0, 20.0).prefault("3"),
        ),
        ("toolChainMinChainLength", int_in(2.0, 5.0).prefault("2")),
        ("toolChainMaxChainLength", int_in(3.0, 10.0).prefault("5")),
        (
            "toolChainDetectionIntervalMs",
            int_in(60000.0, 3600000.0).prefault("300000"),
        ),
        ("chainRollbackEnabled", bool_from_string(false)),
        ("chainParallelEnabled", bool_from_string(false)),
        ("chainMaxParallelBranches", int_in(1.0, 10.0).prefault("4")),
        (
            "chainCompensationTimeoutMs",
            int_in(1000.0, 300000.0).prefault("30000"),
        ),
        ("crossSessionEnabled", bool_from_string(true)),
        ("crossSessionMaxAgeDays", int_in(1.0, 365.0).prefault("90")),
        (
            "crossSessionScopeFilter",
            zod::enumeration(["project-only", "project+universal", "all"])
                .default_value("project+universal"),
        ),
        (
            "crossSessionRecencyBoost",
            float_in(0.5, 3.0).prefault("1.0"),
        ),
        ("crossSessionScopeBoost", float_in(0.5, 3.0).prefault("1.1")),
        (
            "crossSessionPromotionThreshold",
            int_in(2.0, 10.0).prefault("3"),
        ),
    ]
}

/// The five weights as JSON; text that is no JSON gives the defaults.
fn confidence_weights() -> Schema {
    const DEFAULTS: [f64; 5] = [0.15, 0.25, 0.15, 0.30, 0.15];
    zod::string()
        .transform(|v, _| {
            json::parse(&text(&v))
                .unwrap_or_else(|_| Value::Array(DEFAULTS.map(Value::Number).to_vec()))
        })
        .pipe(zod::array(zod::number()).length(5))
        .prefault("[0.15, 0.25, 0.15, 0.30, 0.15]")
}
