//! `daemon/triggers/trigger-utils.ts`: shared by the triggers that run on a schedule.

use crate::croner::{Cron, CronError};

/// The start of the minute of an instant, for same-minute dedup.
pub fn floor_to_minute(at: f64) -> f64 {
    (at / 60_000.0).floor()
}

/// How far back an evaluation looks for an occurrence nobody saw (a restart, a slow tick).
pub const CATCH_UP_WINDOW_MS: f64 = 6.0 * 60.0 * 60_000.0;

/// Whether `cron` has an occurrence in (`last_checked`, `now`], looking back at most
/// `window_ms`. A look at the very instant of an occurrence counts it too.
pub fn is_occurrence_due(
    cron: &Cron,
    last_checked: f64,
    now: f64,
    window_ms: f64,
) -> Result<bool, CronError> {
    if cron.matches(now)? {
        return Ok(true);
    }
    let from = sb_js::number::js_max(last_checked, now - window_ms);
    Ok(cron.next_run(from)?.is_some_and(|next| next <= now))
}
