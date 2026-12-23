//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub enum TerminalKey {
    Error,
    Done,
    TaskStuck,
    MaxStepsReached,
    TokenBudgetExceeded,
    CutShort,
    ProviderQuota,
    ProviderAbort,
    ProviderAskUser,
    Interrupted,
}
