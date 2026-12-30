//! The errors delegation throws: the display of each is the original's message.

use sb_contracts::AppError;

#[derive(Debug, thiserror::Error)]
pub enum DelegationError {
    #[error("Unknown delegation type: \"{0}\"")]
    UnknownType(String),
    #[error("Delegation {0} not started: the calling run was cancelled")]
    CallingRunCancelled(String),
    #[error("Delegation {0} not started: the calling run's budget is exhausted")]
    RunBudgetExhausted(String),
    /// The wording of `resolveDelegationBudget`.
    #[error("{0}")]
    Refused(String),
    #[error("Parent agent budget exceeded (${used} / ${cap}) — delegation rejected before spawn.")]
    AgentBudgetExceeded { used: String, cap: String },
    #[error(
        "Parent agent budget committed (${used} spent + ${reserved} reserved by delegations already in flight / ${cap} cap) — delegation rejected before spawn."
    )]
    AgentBudgetCommitted {
        used: String,
        reserved: String,
        cap: String,
    },
    #[error("Max concurrent delegations ({limit}) exceeded for parent {parent}")]
    TooManyConcurrent { limit: String, parent: String },
    #[error("All providers are in cooldown — delegation skipped to prevent thundering herd")]
    AllProvidersCoolingDown,
    #[error(
        "Delegation tier \"{tier}\" names provider \"{provider}\", which is outside the configured PROVIDER_CHAIN, and no provider in the chain can serve it"
    )]
    OutsideChain {
        tier: &'static str,
        provider: String,
    },
    #[error("Could not resolve delegation provider for tier \"{0}\"")]
    UnresolvedTier(&'static str),
    #[error(
        "No model configured for delegation provider \"{0}\". Add it to config.delegation.tiers (e.g. \"{0}:<model-id>\") or to PROVIDER_PRESETS."
    )]
    NoModel(String),
    #[error("Delegation {0} cancelled with its calling run")]
    Cancelled(String),
    #[error("Delegation {kind} timed out after {ms}ms")]
    TimedOut { kind: String, ms: String },
    /// `waitForAbort`.
    #[error("Aborted: delegation({kind}, sub={sub}, timeoutMs={ms}) (This operation was aborted)")]
    Aborted {
        kind: String,
        sub: String,
        ms: String,
    },
    /// The worker's own reason, or its summary.
    #[error("{0}")]
    WorkerFailed(String),
    #[error(
        "Delegated workspace commit failed — the sub-agent's work was not published{kept}: {reason}"
    )]
    CommitFailed { kept: String, reason: String },
    #[error(
        "Delegated workspace commit failed — it did not publish the sub-agent's work{kept}: {loss}"
    )]
    NothingPublished { kept: String, loss: String },
}

impl From<DelegationError> for AppError {
    fn from(error: DelegationError) -> Self {
        AppError::new(error.to_string())
    }
}
