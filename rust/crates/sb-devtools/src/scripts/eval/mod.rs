//! The eval scripts under `scripts/eval/`.

// ── Owner list W11-18: the prompt-cache hit-rate report. It takes the log readers and the default
// paths from the scorecard's `daemon_log` and `cli`; removing the report touches neither.
pub mod cache_hit_report;
// ── Owner list W11-02: the north-star scorecard.
pub mod north_star_scorecard;
