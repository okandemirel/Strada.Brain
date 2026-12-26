//! What a strict chain admits, and the order providers fall back in.

use sb_log::{Meta, get_logger, get_logger_safe};

use super::ProviderManager;
use super::selection::canonical_or_lower;
use crate::agents::providers::provider_identity::provider_record_key;

impl ProviderManager {
    /// May work be routed to this provider at all? Asked wherever a provider is materialized.
    pub fn allows_provider(&self, name: &str) -> bool {
        if !self.chain_is_exhaustive || self.default_provider_order.is_empty() {
            return true;
        }
        // Compared by seat: "anthropic" and "claude" are one.
        let seat = provider_record_key(name);
        self.default_provider_order
            .iter()
            .any(|entry| provider_record_key(entry) == seat)
    }

    pub(super) fn build_fallback_order(&self, primary_name: &str) -> Vec<String> {
        let primary = canonical_or_lower(primary_name);
        let mut seen: Vec<String> = Vec::new();
        let mut order: Vec<String> = Vec::new();

        // A strict chain admits no newcomers.
        if !primary.is_empty() && !self.allows_provider(&primary) {
            for name in &self.default_provider_order {
                let name = canonical_or_lower(name);
                if !order.contains(&name) {
                    order.push(name);
                }
            }
            if let Ok(logger) = get_logger() {
                let mut meta = Meta::new();
                meta.insert("requested", primary.as_str());
                meta.insert("chain", order.clone());
                let _ = logger.info(
                    "Requested provider is outside the strict chain — using the configured chain",
                    Some(meta),
                );
            }
            return order;
        }

        // Deduplicated by seat, not spelling.
        if !primary.is_empty() {
            seen.push(provider_record_key(&primary));
            order.push(primary);
        }
        for name in &self.default_provider_order {
            let name = canonical_or_lower(name);
            if name.is_empty() {
                continue;
            }
            let seat = provider_record_key(&name);
            if seen.contains(&seat) {
                continue;
            }
            seen.push(seat);
            order.push(name);
        }
        order
    }

    pub(super) fn default_primary_name(&self) -> String {
        let own = self.default_provider.name();
        let first = self.default_provider_order.first().unwrap_or(&own);
        crate::agents::providers::provider_identity::canonicalize_provider_name(Some(first))
            .unwrap_or_else(|| sb_js::to_lower_case(sb_js::trim(&own)))
    }

    /// [`list_available`](Self::list_available) narrowed to a strict chain.
    pub fn list_routable(
        &self,
    ) -> Vec<sb_contracts::agents::providers::provider_types::ProviderExecutionCandidate> {
        let all = self.list_available();
        if !self.chain_is_exhaustive || self.default_provider_order.is_empty() {
            return all;
        }
        let in_chain: Vec<_> = all
            .iter()
            .filter(|entry| self.allows_provider(&entry.name))
            .cloned()
            .collect();
        if !in_chain.is_empty() {
            return in_chain;
        }
        // Routing nothing stalls every run, so the deployment keeps working and says so.
        let mut meta = Meta::new();
        meta.insert("chain", self.default_provider_order.clone());
        meta.insert(
            "available",
            all.iter().map(|p| p.name.clone()).collect::<Vec<_>>(),
        );
        let _ = get_logger_safe().warn(
            "PROVIDER_CHAIN matches no available provider — routing on what is available",
            Some(meta),
        );
        all
    }
}
