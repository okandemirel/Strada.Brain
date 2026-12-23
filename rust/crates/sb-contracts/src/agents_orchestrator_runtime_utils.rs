//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub enum StepErrorCategory {
    ProviderTimeout,
    Network,
    ToolUnavailable,
    BuildFailure,
    TestFailure,
    Validation,
    Auth,
    Abort,
    PlanRejected,
    Unknown,
}
