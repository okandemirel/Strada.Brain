//! What the registry is asked.

use sb_js::json::Value;
use sb_js::{JsError, date};
use sb_rt::date_now;

use super::{ProviderHealthEntry, ProviderHealthRegistry, ProviderHealthStatus, policy};
use crate::agents::providers::js_value::{greater, max, prop, to_date, to_number, to_text, truthy};

fn is_healthy(entry: &Value) -> bool {
    prop(Some(entry), "status") == Value::from("healthy")
}

fn expired(entry: &Value) -> bool {
    date_now() >= to_number(&prop(Some(entry), "cooldownUntil"))
}

impl ProviderHealthRegistry {
    /// The seat that takes over from `rejected`: the next available one after it in chain
    /// order, else any other; `None` when none is.
    pub fn live_successor(&self, chain: &[String], rejected: &str) -> Option<String> {
        let at = chain.iter().position(|name| name == rejected);
        let (before, after) = match at {
            Some(at) => (
                chain.get(..at).unwrap_or_default(),
                chain.get(at + 1..).unwrap_or_default(),
            ),
            None => (&[][..], chain),
        };
        after
            .iter()
            .chain(before)
            .find(|name| *name != rejected && self.is_available(name))
            .cloned()
    }

    /// Healthy, or past its cooldown.
    pub fn is_available(&self, provider_name: &str) -> bool {
        match self.entry_of(&self.norm(provider_name)) {
            Some(entry) if truthy(&entry) => is_healthy(&entry) || expired(&entry),
            _ => true,
        }
    }

    /// The status as the entry holds it.
    pub(crate) fn raw_status(&self, provider_name: &str) -> Value {
        match self.entry_of(&self.norm(provider_name)) {
            Some(entry) if truthy(&entry) => {
                if !is_healthy(&entry) && expired(&entry) {
                    Value::from("healthy")
                } else {
                    prop(Some(&entry), "status")
                }
            }
            _ => Value::from("healthy"),
        }
    }

    /// A status a file holds that is none of the three reads as degraded.
    pub fn get_status(&self, provider_name: &str) -> ProviderHealthStatus {
        ProviderHealthStatus::parse(&to_text(&self.raw_status(provider_name)).to_string_lossy())
            .unwrap_or(ProviderHealthStatus::Degraded)
    }

    pub fn get_entry(&self, provider_name: &str) -> Option<ProviderHealthEntry> {
        self.entry_of(&self.norm(provider_name))
            .map(ProviderHealthEntry)
    }

    /// Every entry, in the order the providers were first recorded.
    pub fn get_all_entries(&self) -> Vec<(String, ProviderHealthEntry)> {
        self.0
            .state
            .borrow()
            .entries
            .iter()
            .map(|(k, v)| (k.clone(), ProviderHealthEntry(v.clone())))
            .collect()
    }

    pub fn get_down_episodes(&self, provider_name: &str) -> f64 {
        let normalized = self.norm(provider_name);
        let state = self.0.state.borrow();
        state.down_episodes.get(&normalized).copied().unwrap_or(0.0)
    }

    fn names(&self) -> Vec<String> {
        let state = self.0.state.borrow();
        state.entries.iter().map(|(k, _)| k.clone()).collect()
    }

    /// True when something is tracked and none of it is available. A chain's own alias is
    /// no provider.
    pub fn are_all_unavailable(&self) -> bool {
        let mut saw_member = false;
        for name in self.names() {
            if name.starts_with("chain(") {
                continue;
            }
            saw_member = true;
            if self.is_available(&name) {
                return false;
            }
        }
        saw_member
    }

    /// Past the cooldown and not yet proven healthy.
    pub fn is_recovering(&self, provider_name: &str) -> bool {
        match self.entry_of(&self.norm(provider_name)) {
            Some(entry) if truthy(&entry) => !is_healthy(&entry) && expired(&entry),
            _ => false,
        }
    }

    /// How long to wait for the soonest of `names` (all tracked ones when `None`), when every
    /// one is unavailable and that is soon enough.
    pub fn suggest_recovery_wait_ms(&self, now: f64, names: Option<&[String]>) -> Option<f64> {
        let names = names.map_or_else(|| self.names(), <[String]>::to_vec);
        if names.is_empty() {
            return None;
        }
        // As the file holds it: a cooldown that is no number is compared, never waited for.
        let mut soonest = Value::Number(f64::INFINITY);
        for name in &names {
            if self.is_available(name) {
                return None;
            }
            if let Some(entry) = self.entry_of(&self.norm(name)) {
                let until = prop(Some(&entry), "cooldownUntil");
                if greater(&soonest, &until) {
                    soonest = until;
                }
            }
        }
        let Value::Number(soonest) = soonest else {
            return None;
        };
        if !soonest.is_finite() {
            return None;
        }
        let wait = max(0.0, soonest - now);
        (wait <= policy::recovery_wait_ms(&self.0.env.now())).then_some(wait)
    }

    /// Who is not usable now and until when. Fails where `toISOString` would.
    pub fn unavailable_providers(&self) -> Result<Vec<String>, JsError> {
        let mut out = Vec::new();
        for (name, entry) in self.get_all_entries() {
            if self.is_available(&name) {
                continue;
            }
            let until = prop(Some(&entry.0), "cooldownUntil");
            let until = if truthy(&until) {
                let text = date::to_iso_string(to_date(&until)).ok_or_else(|| JsError {
                    kind: sb_js::ErrorKind::RangeError,
                    message: "Invalid time value".to_owned(),
                })?;
                format!(" until {text}")
            } else {
                String::new()
            };
            let status = to_text(&prop(Some(&entry.0), "status")).to_string_lossy();
            out.push(format!("{name} ({status}{until})"));
        }
        Ok(out)
    }
}
