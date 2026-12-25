//! Forgetting benches earned by a different endpoint, model or key.

use sb_js::json::Value;
use sha2::{Digest, Sha256};

use super::ProviderHealthRegistry;
use super::state_machine::with;
use crate::agents::providers::js_value::{prop, to_text, truthy};

/// The first `n` hex digits of the SHA-256 of `text`.
fn sha256_prefix(text: &str, n: usize) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest
        .iter()
        .flat_map(|byte| [byte >> 4, byte & 15])
        .filter_map(|nibble| char::from_digit(nibble.into(), 16))
        .take(n)
        .collect()
}

impl ProviderHealthRegistry {
    /// The first `n` hex digits of a key's SHA-256: the hash `seat_identity` uses.
    pub(crate) fn key_hash(key: &str, n: usize) -> String {
        sha256_prefix(key, n)
    }

    /// Endpoint, model, and a truncated hash of the key.
    pub fn seat_identity(
        base_url: Option<&str>,
        model: Option<&str>,
        api_key: Option<&str>,
    ) -> String {
        let fingerprint = api_key
            .filter(|key| !key.is_empty())
            .map_or_else(|| "nokey".to_owned(), |key| sha256_prefix(key, 12));
        let base_url = base_url.unwrap_or("default");
        let model = model.unwrap_or("default");
        format!("{base_url}|{model}|{fingerprint}")
    }

    /// Stamps each seat's identity and clears a bench earned by another one. Returns the
    /// seats cleared.
    pub fn reconcile_seat_identities(&self, identities: &[(String, String)]) -> Vec<String> {
        let mut cleared = Vec::new();
        for (raw_name, identity) in identities {
            let normalized = self.norm(raw_name);
            self.0
                .state
                .borrow_mut()
                .seat_identities
                .set(normalized.clone(), identity.clone());
            let Some(entry) = self.entry_of(&normalized).filter(truthy) else {
                continue;
            };
            let stamped = prop(Some(&entry), "identity");
            let upgrade = stamped == Value::Undefined || {
                if stamped == Value::from(identity.as_str()) {
                    continue;
                }
                // A stamp from before the key fingerprint: the bench stands.
                identity.starts_with(&format!("{}|", to_text(&stamped).to_string_lossy()))
            };
            if upgrade {
                let next = with(&entry, "identity", Value::from(identity.as_str()));
                self.0.state.borrow_mut().entries.set(normalized, next);
                continue;
            }
            self.clear_provider_state(&normalized);
            cleared.push(normalized);
        }
        self.persist_now();
        cleared
    }

    /// Removes all state of a provider.
    pub fn clear_provider_state(&self, provider_name: &str) {
        let normalized = self.norm(provider_name);
        let key = Value::from(normalized.as_str());
        let mut state = self.0.state.borrow_mut();
        state.entries.delete(&normalized);
        state.down_episodes.delete(&normalized);
        state.thinking_disabled.retain(|k| *k != key);
        state.thinking_re_enable_counters.retain(|(k, _)| *k != key);
    }
}
