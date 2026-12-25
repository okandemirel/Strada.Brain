//! The fields of rate limits and the unified budget.

use sb_js::json::Value;
use sb_js::number::{parse_float, parse_int};
use sb_js::zod::{self, Schema};

use super::super::parse::{bool_from_string, optional_number, ranged, text};

pub(super) fn fields() -> Vec<(&'static str, Schema)> {
    vec![
        ("rateLimitEnabled", bool_from_string(false)),
        (
            "rateLimitMessagesPerMinute",
            optional_number(|s| parse_int(s, 10), zod::number().int().min(0)),
        ),
        (
            "rateLimitMessagesPerHour",
            optional_number(|s| parse_int(s, 10), zod::number().int().min(0)),
        ),
        (
            "rateLimitTokensPerDay",
            optional_number(|s| parse_int(s, 10), zod::number().int().min(0)),
        ),
        (
            "rateLimitDailyBudgetUsd",
            optional_number(parse_float, zod::number().min(0)),
        ),
        (
            "rateLimitMonthlyBudgetUsd",
            optional_number(parse_float, zod::number().min(0)),
        ),
        ("stradaBudgetDailyUsd", budget_usd("-1", -1.0, 10000.0)),
        ("stradaBudgetMonthlyUsd", budget_usd("-1", -1.0, 100000.0)),
        ("stradaBudgetWarnPct", budget_usd("0.8", 0.1, 0.99)),
    ]
}

/// A budget: absent is no limit; "0" is a limit of zero.
fn budget_usd(default: &str, min: f64, max: f64) -> Schema {
    zod::string()
        .optional()
        .default_value(default)
        .transform(|v, _| Value::Number(parse_float(&text(&v))))
        .pipe(ranged(min, max))
}
