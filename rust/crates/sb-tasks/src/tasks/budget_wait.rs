//! `tasks/budget-wait.ts`.

/// Written into a budget stop's notice so the next boot can tell a WAIT from a verdict, and so a
/// campaign can tell it from a sprint that failed. The text is user-visible on purpose: a stop
/// that will lift itself should say so (Codex 2026-09-11 F#7).
pub const BUDGET_WAIT_MARKER: &str = "(the budget window re-opens on its own)";
