//! The fields of multi-agent and delegation.

use sb_js::zod::{self, Schema};

use super::super::parse::{bool_from_string, float_in, int_in, int_text};

pub(super) fn fields() -> Vec<(&'static str, Schema)> {
    vec![
        ("multiAgentEnabled", bool_from_string(false)),
        (
            "agentDefaultBudgetUsd",
            float_in(0.01, 100.0).prefault("5.00"),
        ),
        ("agentMaxConcurrent", int_in(1.0, 10.0).prefault("3")),
        (
            "agentIdleTimeoutMs",
            int_text()
                .pipe(zod::number().int().min(60000.0))
                .prefault("3600000"),
        ),
        (
            "agentMaxMemoryEntries",
            int_text()
                .pipe(zod::number().int().min(100.0))
                .prefault("5000"),
        ),
        ("taskDelegationEnabled", bool_from_string(false)),
        ("agentMaxDelegationDepth", int_in(1.0, 5.0).prefault("2")),
        (
            "agentMaxConcurrentDelegations",
            int_in(1.0, 10.0).prefault("3"),
        ),
        ("delegationTierLocal", zod::string().default_value("")),
        ("delegationTierCheap", zod::string().default_value("")),
        ("delegationTierStandard", zod::string().default_value("")),
        ("delegationTierPremium", zod::string().default_value("")),
        (
            "delegationVerbosity",
            zod::enumeration(["quiet", "normal", "verbose"]).default_value("normal"),
        ),
        ("delegationTypes", zod::string().optional()),
    ]
}
