//! `agents/tools/introspection-helpers.ts`: shared by the introspection tools, the markdown section and the per-tool rate limit.

use std::cell::RefCell;

use sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult;

use super::js::fail;

/// A markdown section with a heading and bullet points.
pub fn build_section(heading: &str, items: &[String]) -> String {
    let mut out = format!("## {heading}");
    for item in items {
        out.push_str("\n- ");
        out.push_str(item);
    }
    out
}

/// The placeholder of data that is not there.
pub fn unavailable_section(heading: &str, reason: &str) -> String {
    format!("## {heading}\n\nNot available ({reason}).")
}

/// Calls allowed per tool in one window.
const RATE_LIMIT: usize = 10;
const WINDOW_MS: f64 = 60_000.0;

thread_local! {
    /// The times of each tool's allowed calls. One thread owns the process's state.
    static TOOL_CALLS: RefCell<Vec<(String, Vec<f64>)>> = const { RefCell::new(Vec::new()) };
}

#[cfg(any(test, feature = "test-hooks"))]
thread_local! {
    static CLOCK: std::cell::Cell<Option<f64>> = const { std::cell::Cell::new(None) };
}

/// Pins what the rate limit reads as `Date.now()` on this thread; `None` unpins it.
#[cfg(any(test, feature = "test-hooks"))]
pub fn set_introspection_clock(now: Option<f64>) {
    CLOCK.set(now);
}

/// Forgets every call the rate limit counted on this thread.
#[cfg(any(test, feature = "test-hooks"))]
pub fn reset_rate_limits() {
    TOOL_CALLS.with_borrow_mut(Vec::clear);
}

fn now() -> f64 {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(now) = CLOCK.get() {
        return now;
    }
    sb_rt::date_now()
}

/// The refusal of a call over the limit, or `None` when it is allowed (and then counted).
pub fn check_tool_rate_limit(tool_name: &str) -> Option<ToolExecutionResult> {
    let now = now();
    let cutoff = now - WINDOW_MS;
    TOOL_CALLS.with_borrow_mut(|calls| {
        let at = calls
            .iter()
            .position(|(name, _)| name == tool_name)
            .unwrap_or_else(|| {
                calls.push((tool_name.to_owned(), Vec::new()));
                calls.len() - 1
            });
        let (_, times) = calls.get_mut(at)?;
        times.retain(|time| *time > cutoff);
        if times.len() >= RATE_LIMIT {
            return Some(fail(
                format!(
                    "Rate limited: {tool_name} can be called at most {RATE_LIMIT} times per minute."
                )
                .as_str(),
            ));
        }
        times.push(now);
        None
    })
}
