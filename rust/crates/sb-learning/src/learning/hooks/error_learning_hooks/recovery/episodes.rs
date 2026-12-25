//! The errors tracked for correlation with their resolution, oldest first, and what was shown
//! for each.

use sb_contracts::learning::hooks::error_learning_hooks::ErrorContext;
use sb_js::number::number_to_string;

use super::hooks::ErrorLearningHooks;
use crate::host::date_now;

/// Most unresolved errors tracked for correlation at once.
pub const MAX_TRACKED_ERRORS: usize = 256;

/// How long an unresolved error stays correlatable: far past every window a resolution is
/// reported in.
pub const TRACKED_ERROR_TTL_MS: f64 = 30.0 * 60.0 * 1000.0;

/// What was shown for one active error, and when.
#[derive(Clone)]
pub(super) struct Shown {
    pub(super) instinct_ids: Vec<String>,
    pub(super) shown_at: f64,
}

/// The key this episode's durable exposure rows live under: the run's own id when the producer
/// knows it, else the correlation id, the same value at exposure and at judgement.
pub(super) fn exposure_episode(error_id: &str, task_run_id: Option<&str>) -> String {
    task_run_id
        .map(sb_js::trim)
        .filter(|r| !r.is_empty())
        .unwrap_or(error_id)
        .to_owned()
}

/// A deterministic id of the error's characteristics.
pub(super) fn generate_error_id(context: &ErrorContext) -> String {
    format!(
        "{}:{}:{}",
        context.tool_name,
        context.error_output.slice(0, Some(100)).to_string_lossy(),
        number_to_string(context.timestamp)
    )
}

impl ErrorLearningHooks {
    /// Tracks an error for correlation, then drops what is too old or too many.
    pub(super) fn track_error(&self, error_id: &str) {
        let now = date_now();
        {
            let mut active = self.inner.active_errors.borrow_mut();
            // Re-inserted, so a re-analysed error counts as the newest.
            active.remove(error_id);
            active.insert(error_id.to_owned(), now);
        }
        loop {
            let oldest = {
                let active = self.inner.active_errors.borrow();
                let Some((id, tracked_at)) = active.front() else {
                    break;
                };
                let over_cap = active.len() > MAX_TRACKED_ERRORS;
                // The rest are newer.
                if (!over_cap && now - tracked_at <= TRACKED_ERROR_TTL_MS) || id == error_id {
                    break;
                }
                id.clone()
            };
            self.forget_error(&oldest);
        }
    }

    /// Stops tracking an error nobody will ever resolve.
    pub fn discard_exposure(&self, correlation_id: &str) {
        let id = sb_js::trim(correlation_id);
        if !id.is_empty() {
            self.forget_error(id);
        }
    }

    fn forget_error(&self, id: &str) {
        self.inner.active_errors.borrow_mut().remove(id);
        self.inner.shown_guidance.borrow_mut().remove(id);
    }
}
