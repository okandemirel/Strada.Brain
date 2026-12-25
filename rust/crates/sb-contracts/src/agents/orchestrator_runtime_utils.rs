//! `StepErrorCategory` of `agents/orchestrator-runtime-utils.ts`.

use crate::str_union::str_union;

str_union!(StepErrorCategory {
    ProviderTimeout = "provider_timeout",
    Network = "network",
    ToolUnavailable = "tool_unavailable",
    BuildFailure = "build_failure",
    TestFailure = "test_failure",
    Validation = "validation",
    Auth = "auth",
    Abort = "abort",
    PlanRejected = "plan_rejected",
    Unknown = "unknown",
});
