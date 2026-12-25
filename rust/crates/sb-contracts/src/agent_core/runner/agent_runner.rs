//! `TerminalStatus` of `agent-core/runner/agent-runner.ts`.

use crate::str_union::str_union;

str_union!(TerminalStatus {
    Completed = "completed",
    Failed = "failed",
    Blocked = "blocked",
});
