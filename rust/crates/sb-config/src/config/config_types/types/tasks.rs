//! Task execution and the interaction policy.

config_str_enum!(
    InteractionMode {
        SilentFirst = "silent-first",
        Standard = "standard",
        PhaseDriven = "phase-driven",
    }
);
config_str_enum!(
    EscalationPolicy {
        HardBlockersOnly = "hard-blockers-only",
        Standard = "standard",
    }
);

#[derive(Clone, Debug, PartialEq)]
pub struct TaskConfig {
    pub concurrency_limit: f64,
    pub message_burst_window_ms: f64,
    pub message_burst_max_messages: f64,
    pub interactive_max_iterations: f64,
    pub interactive_token_budget: f64,
    pub background_epoch_max_iterations: f64,
    pub background_auto_continue: bool,
    /// Let an interactive run roll into another epoch instead of stopping to ask. Off by default.
    pub interactive_auto_continue: bool,
    pub background_max_epochs: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InteractionConfig {
    pub mode: InteractionMode,
    pub heartbeat_after_ms: f64,
    pub heartbeat_interval_ms: f64,
    pub escalation_policy: EscalationPolicy,
}
