//! `learning/ledger.ts`: the auditable learning ledger.
//!
//! What a person asks about a piece of guidance: where it came from, what evidence there is for and
//! against it, which runs it influenced and how those ended, when its status changed and why, and
//! whether it still has an effect. [`find_suspect_guidance`] finds a bad rule without its id,
//! [`retire_guidance`] stops it, and [`build_instinct_ledger`] shows afterwards whether it did.
//!
//! No evidence is not good evidence: a rule nobody has measured is reported as unmeasured. And a
//! retired rule whose generated artifact is still active is still in effect.

pub mod ledger_commands;
pub mod ledger_query;
pub mod ledger_render;
mod stored;

pub use ledger_commands::*;
pub use ledger_query::*;
pub use ledger_render::*;
