//! `agent-core/runner/orchestrator-port.ts`: everything the spine drives that belongs to the
//! orchestrator. The spine never sees the orchestrator itself; a later unit implements these
//! traits over it. The free helpers and the model call are not here: the spine calls them.
//!
//! A method the original declares `Promise<..>` returns a future that the spine `start`s, so an
//! implementation is an ordinary async function.

pub mod accounting;
pub mod checkpoints;
pub mod iteration;
pub mod limits;
pub mod phases;
pub mod setup;
pub mod terminal;
pub mod tools;

pub use accounting::*;
pub use checkpoints::*;
pub use iteration::*;
pub use limits::*;
pub use phases::*;
pub use setup::*;
pub use terminal::*;
pub use tools::*;

/// The whole port: the parts by responsibility.
pub trait OrchestratorPort:
    SetupPort
    + IterationPort
    + AccountingPort
    + CheckpointPort
    + PhasePort
    + ToolPort
    + LimitPort
    + TerminalPort
{
}

impl<T> OrchestratorPort for T where
    T: SetupPort
        + IterationPort
        + AccountingPort
        + CheckpointPort
        + PhasePort
        + ToolPort
        + LimitPort
        + TerminalPort
{
}
