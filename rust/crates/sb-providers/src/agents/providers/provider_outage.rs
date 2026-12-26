//! `agents/providers/provider-outage.ts`: how long the whole chain is unavailable, and why.
//!
//! The declared chain members are module state, kept per thread. The health registry is passed in
//! where the original asks for the process's one.

use std::cell::RefCell;

use sb_js::number::{number_to_string, round, to_fixed};
use sb_js::{cmp16, to_lower_case, trim};

use super::provider_health::ProviderHealthRegistry;
use super::provider_identity::provider_record_key;

thread_local! {
    static LIVE_CHAIN_MEMBERS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// Called by bootstrap once the provider chain's final order is known.
pub fn set_live_chain_member_names(names: &[String]) {
    LIVE_CHAIN_MEMBERS.with_borrow_mut(|members| {
        members.clear();
        for name in names {
            if trim(name).is_empty() {
                continue;
            }
            let key = provider_record_key(name);
            if !key.is_empty() && !members.contains(&key) {
                members.push(key);
            }
        }
    });
}

fn declared() -> Vec<String> {
    LIVE_CHAIN_MEMBERS.with_borrow(Clone::clone)
}

pub fn is_current_chain_member_name(registry_name: &str) -> bool {
    if to_lower_case(registry_name).starts_with("chain(") {
        return false;
    }
    // Until bootstrap declares the chain, every name counts.
    let members = declared();
    members.is_empty() || members.contains(&provider_record_key(registry_name))
}

/// How long after its cooldown lapsed a still-"down" member reads as down.
pub const LAPSED_DOWN_GRACE_MS: f64 = 30_000.0;

/// Milliseconds until the soonest live chain member exits cooldown, or 0 when one is available.
pub fn all_providers_cooling_down_ms(registry: &ProviderHealthRegistry) -> f64 {
    let entries = registry.get_all_entries();
    let now = sb_rt::date_now();

    // A declared member with no health entry has never failed: it is capacity.
    let members = declared();
    if !members.is_empty() {
        let seen: Vec<String> = entries
            .iter()
            .map(|(name, _)| provider_record_key(name))
            .collect();
        if members.iter().any(|member| !seen.contains(member)) {
            return 0.0;
        }
    }

    let mut saw_member = false;
    let mut soonest_active = f64::INFINITY;
    let mut any_usable = false;
    for (name, entry) in &entries {
        if !is_current_chain_member_name(name) {
            continue;
        }
        saw_member = true;
        let until = entry.cooldown_until();
        if until > now {
            soonest_active = js_min(soonest_active, until);
            continue;
        }
        // Cooldown expired, but a member still down is not capacity for a short grace.
        if entry.status() == "down" && now - until < LAPSED_DOWN_GRACE_MS {
            soonest_active = js_min(soonest_active, until + LAPSED_DOWN_GRACE_MS);
            continue;
        }
        any_usable = true;
    }
    if !saw_member || any_usable {
        return 0.0;
    }
    if soonest_active == f64::INFINITY {
        // Every member is down with no timer to wait for.
        return 60_000.0;
    }
    let left = soonest_active - now;
    // `Math.max(0, x)`, which keeps a NaN.
    let left = if left.is_nan() { left } else { left.max(0.0) };
    left + 1_000.0
}

/// `Math.min`, which keeps a NaN.
fn js_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.min(b)
    }
}

/// How many provider failures were recorded at or after `since`.
pub fn provider_failures_since(since: f64) -> usize {
    ProviderHealthRegistry::failures_since(since)
}

/// Milliseconds since the newest failure any current chain member recorded, or infinity.
pub fn ms_since_newest_provider_failure(
    registry: &ProviderHealthRegistry,
    now: Option<f64>,
) -> f64 {
    let now = now.unwrap_or_else(sb_rt::date_now);
    let declared_any = !declared().is_empty();
    let mut newest = 0.0_f64;
    for (name, entry) in registry.get_all_entries() {
        if declared_any && !is_current_chain_member_name(&name) {
            continue;
        }
        // A real success since the failure means the provider answered afterwards.
        if entry.consecutive_failures() == 0.0 {
            continue;
        }
        if entry.last_failure_at() > newest {
            newest = entry.last_failure_at();
        }
    }
    if newest > 0.0 {
        (now - newest).max(0.0)
    } else {
        f64::INFINITY
    }
}

/// How many providers a one-line outage description names before counting.
const OUTAGE_NAMED_LIMIT: usize = 4;

/// The outage, in a clause that names its cause; empty when nothing is measurable.
pub fn describe_provider_outage(registry: &ProviderHealthRegistry, now: Option<f64>) -> String {
    let now = now.unwrap_or_else(sb_rt::date_now);
    let mut described: Vec<String> = registry
        .get_all_entries()
        .into_iter()
        .filter(|(name, _)| is_current_chain_member_name(name))
        .map(|(name, entry)| {
            let status = entry.status();
            let left_ms = entry.cooldown_until() - now;
            let left_ms = if left_ms.is_nan() {
                left_ms
            } else {
                left_ms.max(0.0)
            };
            if left_ms == 0.0 {
                return format!("{name} {status}");
            }
            let hours = left_ms / 3_600_000.0;
            let left = if hours >= 1.0 {
                format!("{}h", to_fixed(hours, 1).unwrap_or_default())
            } else {
                format!("{}min", number_to_string(round(left_ms / 60_000.0)))
            };
            format!("{name} {status} for {left}")
        })
        .collect();
    if described.is_empty() {
        return String::new();
    }
    described.sort_by(|a, b| cmp16(a, b));
    let total = described.len();
    described.truncate(OUTAGE_NAMED_LIMIT);
    // A trimmed list says it was trimmed.
    let tail = if total > described.len() {
        format!(", +{} more", total - described.len())
    } else {
        String::new()
    };
    format!(
        "every configured provider is unavailable — {}{tail}",
        described.join("; ")
    )
}
