//! `src/agents/providers/quota-reset-from-message.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_js::JsString;
use sb_log::runtime_paths::Env;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_turn::agents::orchestrator_runtime_utils::{
    HealthFailureOptions, record_provider_health_failure,
};

const NAME: &str = "q-reset-probe";

/// Records `message` in a registry of its own and returns how long the bench still has.
fn remaining_ms(message: &str, retry_after_ms: Option<f64>) -> f64 {
    let registry = ProviderHealthRegistry::new(PartialHealthConfig::default(), Env::default());
    record_provider_health_failure(
        &registry,
        NAME,
        &JsString::from(message),
        HealthFailureOptions {
            retry_after_ms,
            ..HealthFailureOptions::default()
        },
    )
    .unwrap();
    let until = registry
        .get_all_entries()
        .iter()
        .find(|(name, _)| name == NAME)
        .map_or(0.0, |(_, entry)| entry.cooldown_until());
    until - sb_rt::date_now()
}

mod a_stated_reset_sizes_the_quota_bench {
    use super::*;

    #[test]
    fn uses_the_reset_the_message_states_when_the_structured_value_is_gone() {
        let left = remaining_ms(
            "OpenAI usage quota exhausted (resets in ~1h): The usage limit has been reached",
            None,
        );
        // ~1h, not the 8h default.
        assert!(left > 50.0 * 60_000.0, "{left}");
        assert!(left < 70.0 * 60_000.0, "{left}");
    }

    #[test]
    fn still_falls_back_to_the_default_when_the_message_states_nothing() {
        let left = remaining_ms("OpenAI usage quota exhausted: no reset given", None);
        assert!(left > 2.0 * 3_600_000.0, "{left}");
    }

    #[test]
    fn prefers_the_structured_value_over_the_sentence() {
        let left = remaining_ms(
            "OpenAI usage quota exhausted (resets in ~1h)",
            Some(4.0 * 3_600_000.0),
        );
        assert!(left > 3.0 * 3_600_000.0, "{left}");
    }
}
