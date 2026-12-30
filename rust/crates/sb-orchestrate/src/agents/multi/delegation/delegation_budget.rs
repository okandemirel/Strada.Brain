//! `agents/multi/delegation/delegation-budget.ts`: how long a delegation may run, learned from
//! how the last ones ended. Consecutive timeouts of a type double its budget (capped); once the
//! type has timed out repeatedly at the cap, the delegation is refused up front.

use sb_js::number::number_to_string;
use sb_rt::date_now;

pub const DELEGATION_TIMEOUT_CAP_MS: f64 = 600_000.0;
/// Consecutive timeouts at the cap after which the type is refused.
pub const DELEGATION_REFUSE_AFTER: usize = 3;
/// How far back an outcome still says something about the current model.
pub const DELEGATION_HISTORY_WINDOW_MS: f64 = 6.0 * 60.0 * 60.0 * 1000.0;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DelegationOutcomeLike {
    pub status: String,
    pub duration_ms: Option<f64>,
    /// When the delegation started (epoch ms). Outcomes older than the window are not evidence.
    pub started_at: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DelegationBudget {
    pub timeout_ms: f64,
    /// How many of the newest outcomes were timeouts, newest first.
    pub consecutive_timeouts: usize,
    /// Set when the type should not be delegated at all right now.
    pub refusal: Option<String>,
}

/// `recent` is newest first. `now` defaults to `Date.now()`.
pub fn resolve_delegation_budget(
    r#type: &str,
    configured_timeout_ms: f64,
    recent: &[DelegationOutcomeLike],
    now: Option<f64>,
) -> DelegationBudget {
    let now = now.unwrap_or_else(date_now);
    let mut consecutive_timeouts = 0;
    for entry in recent {
        // A blocked run stopped short; it is not the success that proves the budget suffices.
        if entry.status == "blocked" {
            continue;
        }
        if entry.status != "timeout" {
            break;
        }
        if entry
            .started_at
            .is_some_and(|at| now - at > DELEGATION_HISTORY_WINDOW_MS)
        {
            break;
        }
        consecutive_timeouts += 1;
    }
    if consecutive_timeouts == 0 {
        return DelegationBudget {
            timeout_ms: configured_timeout_ms,
            consecutive_timeouts,
            refusal: None,
        };
    }

    let raised = configured_timeout_ms * 2f64.powf(consecutive_timeouts as f64);
    // `Math.min`, which keeps a NaN.
    let timeout_ms = if raised.is_nan() {
        raised
    } else {
        raised.min(DELEGATION_TIMEOUT_CAP_MS)
    };
    // Timeouts that already had (about) the capped budget count toward refusal. The blocked
    // entries among the first ones are counted here as in the original: by position.
    let at_cap = recent
        .iter()
        .take(consecutive_timeouts)
        .take_while(|entry| entry.duration_ms.unwrap_or(0.0) >= DELEGATION_TIMEOUT_CAP_MS * 0.95)
        .count();
    let refusal = (at_cap >= DELEGATION_REFUSE_AFTER).then(|| {
        format!(
            "Delegation \"{}\" refused: its last {at_cap} runs all timed out at the {} s cap ({consecutive_timeouts} timeouts in a row) — the current model cannot finish this kind of sub-task; do it in this agent instead.",
            r#type,
            number_to_string((DELEGATION_TIMEOUT_CAP_MS / 1000.0).round()),
        )
    });
    DelegationBudget {
        timeout_ms,
        consecutive_timeouts,
        refusal,
    }
}
