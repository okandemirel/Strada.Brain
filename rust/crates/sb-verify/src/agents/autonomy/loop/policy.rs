//! The hard caps of text-only gates, and what a read-only stall says.

use sb_js::number::number_to_string;

use super::ReadOnlyStall;
use crate::agents::autonomy::constants::PROGRESS_MUTATION_TOOLS;

pub struct AdaptiveCapContext<'a> {
    pub phase: &'a str,
    pub total_step_count: f64,
    pub has_active_plan: bool,
    pub failed_approach_count: f64,
    /// Number of times a reflection override forced DONE into CONTINUE or REPLAN.
    pub reflection_override_count: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HardCap {
    pub replan: f64,
    pub block: f64,
}

/// `Math.max`: NaN wins.
fn max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

/// The configured values are the floor; headroom is added for what the agent is doing.
pub fn compute_adaptive_hard_cap(
    base_replan: f64,
    base_block: f64,
    ctx: &AdaptiveCapContext<'_>,
) -> HardCap {
    let mut replan = base_replan;
    let mut block = base_block;
    // Plan generation is text only by design.
    if ctx.phase == "planning" || ctx.phase == "replanning" {
        replan += 3.0;
        block += 3.0;
    }
    if ctx.total_step_count > 0.0 {
        replan += 2.0;
        block += 2.0;
    }
    if ctx.failed_approach_count >= 2.0 {
        replan += 1.0;
        block += 1.0;
    }
    let overrides = ctx.reflection_override_count.unwrap_or(0.0);
    let overrides = if overrides.is_nan() {
        overrides
    } else {
        overrides.min(3.0)
    };
    if overrides >= 1.0 {
        replan = max(base_replan, replan - overrides);
        block = max(replan + 2.0, block - overrides);
    }
    block = max(block, replan + 2.0);
    HardCap { replan, block }
}

/// What the model is told when a read-only streak trips. `level` is 1 when the caller gives none.
pub fn read_only_streak_gate(stall: &ReadOnlyStall, level: Option<f64>) -> String {
    let level = level.unwrap_or(1.0);
    let reason = &stall.reason;
    if level >= 2.0 {
        let level = number_to_string(level);
        return format!(
            "[READ-ONLY STREAK ×{level}] {reason} You were told this before and kept reading. \
             For your next turn the tool list holds ONLY tools that change the project: make one change now \
             (write, edit, generate, bind, place), or answer with a final report that names exactly what \
             blocks a change. There is nothing left to read."
        );
    }
    format!(
        "[READ-ONLY STREAK] {reason} Reading is not progress. \
         Your next turn must either CHANGE something with a write/generate/bind tool, or state in one \
         paragraph exactly what blocks a change and what you will do about it. Do not read more first."
    )
}

/// The progress-mutation tools only, or the whole list when it holds none.
pub fn restrict_to_progress_tools<T: Clone>(tools: &[T], name: impl Fn(&T) -> &str) -> Vec<T> {
    let kept: Vec<T> = tools
        .iter()
        .filter(|t| PROGRESS_MUTATION_TOOLS.contains(&name(t)))
        .cloned()
        .collect();
    if kept.is_empty() {
        tools.to_vec()
    } else {
        kept
    }
}
