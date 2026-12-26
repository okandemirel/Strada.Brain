//! The control loop tracker: what the gates of a run repeat, and whether it only reads.

mod gates;
mod policy;
mod stall;

pub use gates::{ControlLoopGateEvent, ControlLoopGateKind, ControlLoopTrigger};
pub use policy::{
    AdaptiveCapContext, HardCap, compute_adaptive_hard_cap, read_only_streak_gate,
    restrict_to_progress_tools,
};
pub use stall::ReadOnlyStall;

use std::collections::HashMap;

use sb_js::JsString;

use gates::StoredGateEvent;

/// The `readOnly` member of the tool registry's metadata for a name.
pub type ToolMetadata = Box<dyn Fn(&str) -> Option<bool>>;

/// The clock and the thresholds of a tracker; each is the original's default when `None`.
#[derive(Default)]
pub struct ControlLoopConfig {
    /// Clock, for the time-based read-only stall.
    pub now: Option<Box<dyn Fn() -> f64>>,
    pub same_fingerprint_threshold: Option<f64>,
    pub same_fingerprint_window: Option<f64>,
    pub gate_density_threshold: Option<f64>,
    pub gate_density_window: Option<f64>,
    pub max_recovery_episodes: Option<f64>,
    pub stale_analysis_threshold: Option<f64>,
    /// Force replan after this many consecutive text-only gates.
    pub hard_cap_replan: Option<f64>,
    /// Force block after this many consecutive text-only gates.
    pub hard_cap_block: Option<f64>,
    pub tool_metadata: Option<ToolMetadata>,
}

pub struct ControlLoopTracker {
    events: Vec<StoredGateEvent>,
    recovery_episodes: HashMap<String, u32>,
    consecutive_no_tool_gates: u32,
    consecutive_read_only_tool_calls: u32,
    /// Read-only streaks reported this run: the escalation level.
    read_only_streak_reports: u32,
    /// Read-only stalls reported in this run since the last clean verification.
    stall_episodes: u32,
    last_read_only_fingerprint: Option<JsString>,
    same_read_only_fingerprint_count: u32,
    /// The last check with its result, and how many times in a row it came back the same.
    last_check_fingerprint: Option<JsString>,
    same_check_result_count: u32,
    mutations_since_last_reset: bool,
    /// When the current read-only streak began (epoch ms).
    read_only_since: Option<f64>,
    now: Box<dyn Fn() -> f64>,
    tool_metadata: Option<ToolMetadata>,
    prune_index: usize,
    last_intervention_at_ms: f64,
    fp_threshold: f64,
    has_custom_fp_threshold: bool,
    fp_window: f64,
    density_threshold: f64,
    density_window: f64,
    max_recovery_episodes: f64,
    stale_analysis_threshold: f64,
    hard_cap_replan: f64,
    hard_cap_block: f64,
}

impl Default for ControlLoopTracker {
    fn default() -> Self {
        Self::new(ControlLoopConfig::default())
    }
}

impl ControlLoopTracker {
    pub fn new(config: ControlLoopConfig) -> Self {
        Self {
            events: Vec::new(),
            recovery_episodes: HashMap::new(),
            consecutive_no_tool_gates: 0,
            consecutive_read_only_tool_calls: 0,
            read_only_streak_reports: 0,
            stall_episodes: 0,
            last_read_only_fingerprint: None,
            same_read_only_fingerprint_count: 0,
            last_check_fingerprint: None,
            same_check_result_count: 0,
            mutations_since_last_reset: false,
            read_only_since: None,
            now: config.now.unwrap_or_else(|| Box::new(sb_rt::date_now)),
            tool_metadata: config.tool_metadata,
            prune_index: 0,
            last_intervention_at_ms: 0.0,
            fp_threshold: config.same_fingerprint_threshold.unwrap_or(15.0),
            has_custom_fp_threshold: config.same_fingerprint_threshold.is_some(),
            fp_window: config.same_fingerprint_window.unwrap_or(20.0),
            density_threshold: config.gate_density_threshold.unwrap_or(20.0),
            density_window: config.gate_density_window.unwrap_or(30.0),
            max_recovery_episodes: config.max_recovery_episodes.unwrap_or(5.0),
            stale_analysis_threshold: config.stale_analysis_threshold.unwrap_or(3.0),
            hard_cap_replan: config.hard_cap_replan.unwrap_or(5.0),
            hard_cap_block: config.hard_cap_block.unwrap_or(8.0),
        }
    }

    pub fn max_recovery_episodes(&self) -> f64 {
        self.max_recovery_episodes
    }

    pub fn hard_cap_replan(&self) -> f64 {
        self.hard_cap_replan
    }

    pub fn hard_cap_block(&self) -> f64 {
        self.hard_cap_block
    }

    pub fn get_consecutive_text_only_gates(&self) -> u32 {
        self.consecutive_no_tool_gates
    }

    pub fn get_consecutive_read_only_tool_calls(&self) -> u32 {
        self.consecutive_read_only_tool_calls
    }

    pub fn had_mutations_since_last_reset(&self) -> bool {
        self.mutations_since_last_reset
    }

    pub fn mark_verification_clean(&mut self, _iteration: f64) {
        self.events.clear();
        self.prune_index = 0;
        self.consecutive_no_tool_gates = 0;
        self.reset_read_only_streak();
        self.mutations_since_last_reset = false;
        // Verified progress is the one thing that earns a fresh start.
        self.stall_episodes = 0;
    }

    /// When the pipeline last intervened; `None` is now.
    pub fn note_intervention(&mut self, at: Option<f64>) {
        self.last_intervention_at_ms = at.unwrap_or_else(sb_rt::date_now);
    }

    pub fn last_intervention_at(&self) -> f64 {
        self.last_intervention_at_ms
    }

    pub fn mark_recovery_attempt(&mut self, fingerprint: &str) -> u32 {
        let next = self
            .recovery_episodes
            .get(fingerprint)
            .copied()
            .unwrap_or(0)
            + 1;
        self.recovery_episodes.insert(fingerprint.to_owned(), next);
        self.events.clear();
        self.prune_index = 0;
        self.consecutive_no_tool_gates = 0;
        self.reset_read_only_streak();
        next
    }

    /// Left out of the product: the original's `incrementTextOnlyGate`, a test's hook.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn increment_text_only_gate(&mut self) {
        self.consecutive_no_tool_gates += 1;
    }

    /// Left out of the product: the original's `getStallEpisodes`, a test's hook.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn get_stall_episodes(&self) -> u32 {
        self.stall_episodes
    }
}
