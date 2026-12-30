//! `campaign/types.ts`: `generateCampaignId`. The clock and `Math.random` are passed in.

use std::cell::Cell;

thread_local! {
    static CAMPAIGN_COUNTER: Cell<u64> = const { Cell::new(0) };
}

/// `campaign_<Date.now()>_<counter><random>`.
pub fn generate_campaign_id(now_ms: f64, random: impl FnOnce() -> f64) -> String {
    let counter = CAMPAIGN_COUNTER.with(|c| {
        c.set(c.get() + 1);
        c.get()
    });
    format!(
        "campaign_{}_{}{}",
        sb_js::number::number_to_string(now_ms),
        sb_js::number::to_radix_string(i64::try_from(counter).unwrap_or(i64::MAX), 36)
            .unwrap_or_default(),
        random_suffix(random())
    )
}

/// `Math.random().toString(36).slice(2, 6)`.
pub fn random_suffix(value: f64) -> String {
    sb_js::number::fraction_digits_36(value)
        .chars()
        .take(4)
        .collect()
}
