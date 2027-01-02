//! The benches a cause earns.

use sb_js::JsError;
use sb_js::json::Value;
use sb_js::{JsString, trim_units};
use sb_log::sanitize_secrets;
use sb_rt::date_now;

use super::events::CredentialBenchEvent;
use super::state_machine::{entry, kept_error};
use super::{ProviderHealthRegistry, policy};
use crate::agents::providers::js_value::{is_nullish, max, prop, to_number};

impl ProviderHealthRegistry {
    /// HTTP 529 or 503: a medium, escalating cooldown.
    pub fn record_overloaded(&self, provider_name: &str, error: &str) {
        let normalized = self.norm(provider_name);
        self.mark_down(&normalized, policy::OVERLOAD_COOLDOWN_MS, error, true);
        self.persist_now();
    }

    /// The same for a lone provider: 30 s, not escalating.
    pub fn record_overloaded_short(&self, provider_name: &str, error: &str) {
        let normalized = self.norm(provider_name);
        self.mark_down(&normalized, 30_000.0, error, false);
    }

    /// HTTP 401, or a 403 that is not about quota. `continuing_on`: absent, nobody, or a seat.
    pub fn record_credential_rejected(
        &self,
        provider_name: &str,
        error: &str,
        continuing_on: Option<Option<String>>,
    ) -> Result<(), JsError> {
        let normalized = self.norm(provider_name);
        let now = date_now();
        let previous = self.entry_of(&normalized);
        let previous = previous.as_ref();
        let already_benched = prop(previous, "status") == Value::from("down")
            && to_number(&prop(previous, "cooldownUntil")) > now;
        let fresh = entry(
            "down",
            self.next_failure_count(&normalized),
            Value::Number(now),
            kept_error(error),
            Value::Number(now + policy::CREDENTIAL_COOLDOWN_MS),
        );
        let held = self.hold_active_bench(&normalized, fresh);
        self.set_entry(&normalized, held);
        if !already_benched {
            let masked = sanitize_secrets(error)?;
            let first = masked
                .units()
                .split(|u| *u == 0x0A)
                .next()
                .unwrap_or_default();
            let reason = JsString::from_units(trim_units(first).to_vec()).slice(0, Some(200));
            self.announce_credential_bench(&CredentialBenchEvent {
                provider: provider_name.to_owned(),
                reason,
                benched_for_ms: policy::CREDENTIAL_COOLDOWN_MS,
                continuing_on,
            });
        }
        Ok(())
    }

    /// A "down" bench of `ms` that never ends before one already running.
    fn bench_down(&self, normalized: &str, ms: f64, error: &str) {
        let existing = prop(self.entry_of(normalized).as_ref(), "cooldownUntil");
        let now = date_now();
        let desired = now + ms;
        let existing = if is_nullish(&existing) {
            Value::Number(0.0)
        } else {
            existing
        };
        let until = if to_number(&existing) > desired {
            existing
        } else {
            Value::Number(desired)
        };
        self.set_entry(
            normalized,
            entry(
                "down",
                self.next_failure_count(normalized),
                Value::Number(now),
                kept_error(error),
                until,
            ),
        );
        self.persist_now();
    }

    /// Quota or billing exhaustion: 8 hours.
    pub fn record_quota_exhausted(&self, provider_name: &str, error: &str) {
        let normalized = self.norm(provider_name);
        self.bench_down(&normalized, policy::QUOTA_COOLDOWN_MS, error);
    }

    /// The same for a lone provider: 15 minutes.
    pub fn record_quota_exhausted_short(&self, provider_name: &str, error: &str) {
        let normalized = self.norm(provider_name);
        self.bench_down(
            &normalized,
            policy::SINGLE_PROVIDER_QUOTA_COOLDOWN_MS,
            error,
        );
    }

    /// A spent free tier: 45 minutes.
    pub fn record_free_tier_exhausted(&self, provider_name: &str, error: &str) {
        let normalized = self.norm(provider_name);
        let now = date_now();
        let desired = now + policy::FREE_TIER_COOLDOWN_MS;
        let existing = prop(self.entry_of(&normalized).as_ref(), "cooldownUntil");
        let existing = if is_nullish(&existing) {
            0.0
        } else {
            to_number(&existing)
        };
        self.set_entry(
            &normalized,
            entry(
                "down",
                self.next_failure_count(&normalized),
                Value::Number(now),
                kept_error(error),
                Value::Number(max(existing, desired)),
            ),
        );
        self.persist_now();
    }

    /// A 429 that outlasts the retry budget: the Retry-After, capped.
    pub fn record_quota_hard_stop(&self, provider_name: &str, retry_after_ms: f64, error: &str) {
        let normalized = self.norm(provider_name);
        let cap = policy::max_quota_cooldown_ms(&self.0.env.now());
        let requested = if retry_after_ms.is_finite() && retry_after_ms > 0.0 {
            retry_after_ms.min(cap)
        } else {
            policy::QUOTA_COOLDOWN_MS
        };
        self.bench_down(&normalized, requested, error);
    }
}
