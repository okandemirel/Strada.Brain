//! `src/agents/quota-cycle-cooldown.test.ts`.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;

use sb_contracts::AppError;
use sb_js::JsString;
use sb_turn::agents::orchestrator_runtime_utils::{
    HealthFailureOptions, HealthFailureRegistry, record_provider_health_failure,
};

#[derive(Default)]
struct Calls(RefCell<Vec<&'static str>>);

impl Calls {
    fn push(&self, call: &'static str) -> Result<(), AppError> {
        self.0.borrow_mut().push(call);
        Ok(())
    }
}

impl HealthFailureRegistry for Calls {
    fn record_failure(&self, _: &str, _: &str) -> Result<(), AppError> {
        self.push("failure")
    }
    fn record_quota_exhausted(&self, _: &str, _: &str) -> Result<(), AppError> {
        self.push("quota-long")
    }
    fn record_overloaded(&self, _: &str, _: &str) -> Result<(), AppError> {
        self.push("overload-long")
    }
    fn has_quota_exhausted_short(&self) -> bool {
        true
    }
    fn record_quota_exhausted_short(&self, _: &str, _: &str) -> Result<(), AppError> {
        self.push("quota-short")
    }
    fn has_overloaded_short(&self) -> bool {
        true
    }
    fn record_overloaded_short(&self, _: &str, _: &str) -> Result<(), AppError> {
        self.push("overload-short")
    }
    fn has_quota_hard_stop(&self) -> bool {
        true
    }
    fn record_quota_hard_stop(&self, _: &str, _: f64, _: &str) -> Result<(), AppError> {
        self.push("hard-stop")
    }
}

fn route(message: &str, single: bool) -> String {
    let registry = Calls::default();
    record_provider_health_failure(
        &registry,
        "kimi",
        &JsString::from(message),
        HealthFailureOptions {
            is_single_provider: Some(single),
            ..HealthFailureOptions::default()
        },
    )
    .unwrap();
    registry.0.take().join(",")
}

const CYCLE: &str = "Kimi (Moonshot) API error 403: {\"error\":{\"message\":\"You've reached your usage limit for this billing cycle. Your quota will be refreshed in the next cycle.\"}}";

mod how_long_a_provider_stays_benched {
    use super::*;

    #[test]
    fn benches_a_billing_cycle_quota_for_the_long_cooldown_even_when_it_is_the_only_provider() {
        assert_ne!(route(CYCLE, true), "quota-short");
    }

    #[test]
    fn still_benches_it_long_when_other_providers_exist() {
        assert_ne!(route(CYCLE, false), "quota-short");
    }

    #[test]
    fn keeps_the_short_cooldown_for_a_quota_that_says_nothing_about_a_cycle() {
        let bare = "API error 403: {\"error\":{\"message\":\"quota exceeded\"}}";
        assert_eq!(route(bare, true), "quota-short");
        assert_eq!(route(bare, false), "quota-long");
    }

    #[test]
    fn does_not_treat_a_per_minute_rate_limit_as_a_cycle_exhaustion() {
        let per_minute =
            "API error 403: {\"error\":{\"message\":\"usage limit reached, retry in 20s\"}}";
        assert_eq!(route(per_minute, true), "quota-short");
    }
}
