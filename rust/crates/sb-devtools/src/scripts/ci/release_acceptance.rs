//! `scripts/ci/release-acceptance.mjs`: the release acceptance matrix. Three scenarios are
//! really performed (clean install, upgrade, restore) and two are printed as NOT RUN with
//! their reason, because a scenario nobody ran is never summarized as a pass.
//!
//! What runs an installed release is its own `dist/index.js`: the published file set has no
//! sources, and the `strada` binary starts a program from the sources.

mod machinery;
mod previous;
mod report;
mod scenarios;

pub use previous::{
    PackedRelease, PreviousOptions, PreviousRelease, compare_versions, previous_version,
    resolve_previous_release,
};
pub use report::{
    ACCEPTANCE_SCENARIOS, Flags, Scenario, ScenarioResult, State, Step, StepState, Summary,
    exit_code_for_acceptance, format_acceptance_report, parse_acceptance_args,
    summarize_acceptance,
};
pub use scenarios::{Context, PreviousOverrides, Tools, main, scenario_upgrade};
