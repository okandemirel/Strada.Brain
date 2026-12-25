//! `src/security/dm-policy.ts`: whether an operation needs the person's confirmation.

mod approval_policy;
mod shell_risk;

pub use approval_policy::{AutonomousPreferences, DMPolicy};
pub use shell_risk::{
    DestructiveShellFlag, HistoryCommand, HistoryKind, destructive_shell_flag,
    history_shell_command,
};
