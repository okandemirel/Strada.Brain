//! `tests/helpers/campaign-billing-assertions.ts`: what a campaign-level provider call leaves
//! behind. It panics where the original's `expect` fails.

use sb_budget::budget::budget_types::BudgetSource;
use sb_values::common::cost_model::{CacheableTokenUsage, estimate_cost_with_cache};

use crate::tests::helpers::usage_ledger_harness::{Counted, UsageLedgerHarness};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BilledCall {
    pub input_tokens: f64,
    pub output_tokens: f64,
}

/// The warning `billed-call.ts` logs for a reply it could not measure.
pub const UNMEASURED_WARNING: &str =
    "Provider call usage not measured — nothing billed for this call";

/// One row per call, in call order; the counters hold the sum.
pub fn expect_billed_as_campaign_work(
    harness: &UsageLedgerHarness,
    purpose: &str,
    provider: &str,
    calls: &[BilledCall],
) {
    let input = calls.iter().fold(0.0, |n, c| n + c.input_tokens);
    let output = calls.iter().fold(0.0, |n, c| n + c.output_tokens);
    assert_eq!(
        harness.counted(),
        Counted {
            input,
            output,
            daily_tokens: input + output
        }
    );
    let booked = harness.booked();
    assert_eq!(booked.len(), calls.len(), "cost rows");
    for (call, row) in calls.iter().zip(booked) {
        let price = estimate_cost_with_cache(
            &CacheableTokenUsage {
                input_tokens: call.input_tokens,
                output_tokens: call.output_tokens,
                cache_creation_input_tokens: None,
                cache_read_input_tokens: None,
                model: None,
            },
            provider,
        );
        assert!(price > 0.0, "price {price}");
        assert_eq!(row.source, BudgetSource::Chat);
        assert_eq!(row.metadata.trigger_name.as_deref(), Some(purpose));
        assert_eq!(row.metadata.tokens_in, Some(call.input_tokens));
        assert_eq!(row.metadata.tokens_out, Some(call.output_tokens));
        // `toBeCloseTo(price, 12)`.
        assert!(
            (row.amount - price).abs() < 5e-13,
            "{} is not {price}",
            row.amount
        );
    }
}
