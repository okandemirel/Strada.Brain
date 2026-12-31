//! `providers/credential-bench-event.test.ts`: the event, who carries on, and the notice the
//! task system builds from it. The original rewrites a bench's end to the past; here the clock
//! is moved past it.
#![allow(clippy::unwrap_used, dead_code)]

#[path = "../../sb-providers/tests/common/chain.rs"]
mod chain;

use std::cell::RefCell;
use std::rc::Rc;

use chain::*;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::JsString;
use sb_providers::agents::providers::fallback_chain::{
    FallbackChainOptions, FallbackChainProvider,
};
use sb_providers::agents::providers::provider_health::{
    CredentialBenchEvent, ProviderHealthRegistry,
};
use sb_rt::sleep;
use sb_tasks::tasks::provider_bench_notice::build_provider_bench_notice;
use sb_turn::agents::orchestrator_runtime_utils::providers::health_recording::{
    HealthFailureOptions, record_provider_health_failure,
};

const HOUR_MS: f64 = 60.0 * 60.0 * 1000.0;

type Heard = Rc<RefCell<Vec<CredentialBenchEvent>>>;

/// A registry and what a listener of it has heard.
fn listening() -> (ProviderHealthRegistry, Heard) {
    let registry = health();
    let heard = Heard::default();
    let into = heard.clone();
    let _keep = registry.on_credential_bench(Rc::new(move |event| {
        into.borrow_mut().push(event.clone());
        Ok(())
    }));
    (registry, heard)
}

fn rejected(registry: &ProviderHealthRegistry, seat: &str, error: &str, on: Option<Option<&str>>) {
    registry
        .record_credential_rejected(seat, error, on.map(|seat| seat.map(str::to_owned)))
        .unwrap();
}

/// An invented key, put together so that no scanner takes it for one.
fn fake_key(tail: &str) -> String {
    ["sk-", tail].concat()
}

#[test]
fn announces_a_refused_key_once_with_the_seat_the_reason_the_length_and_who_carries_on() {
    world(|| async {
        let (registry, heard) = listening();
        rejected(
            &registry,
            "alpha",
            "alpha API error 401: invalid api key\nsecond line",
            Some(Some("beta")),
        );
        assert_eq!(
            *heard.borrow(),
            [CredentialBenchEvent {
                provider: "alpha".to_owned(),
                reason: JsString::from("alpha API error 401: invalid api key"),
                benched_for_ms: 8.0 * HOUR_MS,
                continuing_on: Some(Some("beta".to_owned())),
            }]
        );
    });
}

#[test]
fn says_nothing_when_the_seat_is_already_benched() {
    world(|| async {
        let (registry, heard) = listening();
        rejected(&registry, "alpha", "401", Some(Some("beta")));
        rejected(&registry, "alpha", "401 again", Some(Some("beta")));
        assert_eq!(heard.borrow().len(), 1);
    });
}

#[test]
fn announces_nothing_for_a_cooldown_that_heals_on_its_own() {
    world(|| async {
        let (registry, heard) = listening();
        registry.record_overloaded_short("alpha", "503");
        registry.record_failure("alpha", "overloaded 529");
        assert!(heard.borrow().is_empty());
    });
}

#[test]
fn carries_a_known_nobody_left_as_null_and_masks_secrets_in_the_reason() {
    world(|| async {
        let (registry, heard) = listening();
        let error = format!(
            "401 key {} rejected",
            fake_key("abcdefghijklmnopqrstuvwxyz0123456789ABCD")
        );
        rejected(&registry, "alpha", &error, Some(None));
        let heard = heard.borrow();
        assert_eq!(heard.len(), 1);
        assert_eq!(heard[0].continuing_on, Some(None));
        assert!(
            !heard[0]
                .reason
                .to_string_lossy()
                .contains(&fake_key("abcdefghijklmnopqrstuvwxyz"))
        );
    });
}

#[test]
fn a_listener_that_throws_never_stops_the_bench_and_a_later_listener_still_hears_it() {
    world(|| async {
        let (registry, _heard) = listening();
        let unsubscribe =
            registry.on_credential_bench(Rc::new(|_| Err(AppError::new("listener broke"))));
        let later = Heard::default();
        let into = later.clone();
        let _keep = registry.on_credential_bench(Rc::new(move |event| {
            into.borrow_mut().push(event.clone());
            Ok(())
        }));
        rejected(&registry, "alpha", "401", Some(Some("beta")));
        assert!(!registry.is_available("alpha"));
        assert_eq!(later.borrow().len(), 1);
        unsubscribe();
    });
}

#[test]
fn stops_announcing_to_a_listener_that_unsubscribed() {
    world(|| async {
        let (registry, _heard) = listening();
        let quiet = Heard::default();
        let into = quiet.clone();
        registry.on_credential_bench(Rc::new(move |event| {
            into.borrow_mut().push(event.clone());
            Ok(())
        }))();
        rejected(&registry, "alpha", "401", Some(Some("beta")));
        assert!(quiet.borrow().is_empty());
    });
}

#[test]
fn live_successor_takes_the_next_available_seat_after_the_refused_one_then_wraps_else_null() {
    world(|| async {
        let (registry, _heard) = listening();
        let chain = ["a", "b", "c"].map(str::to_owned);
        let successor = |after: &str| registry.live_successor(&chain, after);
        assert_eq!(successor("b").as_deref(), Some("c"));
        assert_eq!(successor("c").as_deref(), Some("a"));
        rejected(&registry, "c", "401", None);
        assert_eq!(successor("b").as_deref(), Some("a"));
        rejected(&registry, "a", "401", None);
        assert_eq!(successor("b"), None);
    });
}

#[test]
fn a_recovery_probe_answered_with_401_names_the_healthy_sibling_that_carries_on() {
    world(|| async {
        let (registry, heard) = listening();
        let dead = Scripted::failing("dead", "HTTP 401: invalid_api_key");
        let backup = Scripted::answering("backup", "from-backup");
        // Benched for quota; the bench has just expired, so the chain probes the seat.
        registry.record_quota_exhausted("dead", "HTTP 403: quota exceeded");
        sleep(8.0 * HOUR_MS + 1000.0).await;
        let members: Vec<Rc<dyn IAIProvider>> = vec![dead, backup];
        FallbackChainProvider::new(members, FallbackChainOptions::default(), &registry)
            .unwrap()
            .chat(&JsString::from("sys"), Vec::new(), Vec::new(), None)
            .await
            .unwrap();
        let heard = heard.borrow();
        assert_eq!(heard.len(), 1);
        assert_eq!(heard[0].provider, "dead");
        assert_eq!(heard[0].continuing_on, Some(Some("backup".to_owned())));
    });
}

#[test]
fn a_bare_providers_401_with_a_healthy_sibling_elsewhere_never_claims_nobody_is_left() {
    world(|| async {
        let (registry, heard) = listening();
        assert!(registry.is_available("kimi"));
        record_provider_health_failure(
            &registry,
            "deepseek",
            &JsString::from("DeepSeek API error 401: invalid api key"),
            HealthFailureOptions::default(),
        )
        .unwrap();
        let heard = heard.borrow();
        assert_eq!(heard.len(), 1);
        assert_eq!(heard[0].continuing_on, None);
        let notice = build_provider_bench_notice(&JsString::from("Draft the report"), &heard[0]);
        let sentence = notice.sentence.to_string_lossy();
        assert!(!sentence.contains("no other provider"));
        assert!(!sentence.contains("continues on"));
        assert!(!notice.note.to_string_lossy().contains("no other provider"));
    });
}
