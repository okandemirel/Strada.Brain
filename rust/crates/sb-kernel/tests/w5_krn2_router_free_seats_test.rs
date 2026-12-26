//! `agent-core/routing/provider-router-free-seats.test.ts`. The log is read from the logger's
//! ring buffer, so the tests of this binary run one at a time.
#![allow(clippy::unwrap_used)]

mod w5_krn2_router_common;

use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use sb_contracts::agent_core::routing::routing_types::*;
use sb_js::json::{self, Value};
use sb_kernel::agent_core::routing::provider_router::*;
use sb_providers::agents::providers::provider_health::PartialHealthConfig;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_replay::TempDir;
use w5_krn2_router_common::*;

use RoutingPreset::{Balanced, Budget, Performance};

const PAID_SWITCH: &str = "Free seats unavailable — routing to paid seats";
const PAID: [&str; 2] = ["opencode2", "claude"];

static SERIAL: Mutex<()> = Mutex::new(());

/// Holds the log for one test and marks where it starts.
struct Log(#[allow(dead_code)] MutexGuard<'static, ()>);

const MARK: &str = "-- a test begins";

impl Log {
    fn new() -> Self {
        static DIR: OnceLock<TempDir> = OnceLock::new();
        let serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
        let dir = DIR.get_or_init(|| TempDir::new().unwrap());
        sb_log::create_logger("debug", &dir.join("free-seats.log")).unwrap();
        sb_log::get_logger().unwrap().info(MARK, None).unwrap();
        Self(serial)
    }

    fn since(&self) -> Vec<sb_log::LogEntry> {
        let mut entries = sb_log::get_log_ring_buffer();
        let mark = entries
            .iter()
            .rposition(|e| e.message.to_string_lossy() == MARK)
            .unwrap();
        entries.split_off(mark + 1)
    }

    fn warnings(&self) -> Vec<sb_log::LogEntry> {
        self.since()
            .into_iter()
            .filter(|e| e.message.to_string_lossy() == PAID_SWITCH)
            .collect()
    }
}

/// The paid seat is listed first so it wins every tie; a second paid seat with a strong profile
/// (claude) competes on capability. Invented model ids.
fn seats() -> Vec<AvailableProvider> {
    let same = || Some(capabilities(8192.0, false, 128_000.0, true, &[]));
    vec![
        provider("opencode2", "Paid seat", "gamma-pro", same()),
        provider("claude", "Claude", "claude-sonnet-4-6-20250514", same()),
        provider("opencode", "Free seat A", "alpha-coder-free", same()),
        provider("opencode3", "Free seat B", "beta-chat-free", same()),
    ]
}

/// The mock manager of this file has no catalog and no `describeAvailable`; the router reads
/// only the execution candidates, which both mocks answer alike.
fn seat_router(preset: RoutingPreset) -> ProviderRouter {
    router(seats(), preset)
}

fn gated(preset: RoutingPreset, health: Rc<dyn ProviderHealthRef>) -> ProviderRouter {
    router_with(
        seats(),
        preset,
        ProviderRouterOptions {
            provider_health: Some(health),
            ..Default::default()
        },
    )
}

fn task(kind: TaskType) -> TaskClassification {
    classified(kind, TaskComplexity::Complex, TaskCriticality::High)
}

fn pick(router: &ProviderRouter, kind: TaskType, phase: Option<&str>) -> RoutingDecision {
    resolve(router, task(kind), phase, "")
}

fn ranked(router: &ProviderRouter, kind: TaskType) -> Vec<String> {
    router.resolve_ranked(task(kind), None, &none()).unwrap()
}

fn sorted(names: &[String]) -> Vec<&str> {
    let mut names: Vec<&str> = names.iter().map(String::as_str).collect();
    names.sort_unstable();
    names
}

#[test]
fn never_picks_a_paid_seat_while_a_free_seat_is_live() {
    let log = Log::new();
    let types = [
        TaskType::Planning,
        TaskType::CodeGeneration,
        TaskType::CodeReview,
        TaskType::SimpleQuestion,
        TaskType::Conversational,
        TaskType::Analysis,
        TaskType::Refactoring,
        TaskType::DestructiveOperation,
        TaskType::Debugging,
    ];
    let phases = [
        None,
        Some("planning"),
        Some("executing"),
        Some("reflecting"),
        Some("completion-review"),
    ];
    for preset in [Balanced, Performance, Budget] {
        let router = seat_router(preset);
        let mut picked = BTreeSet::new();
        for kind in types {
            for phase in phases {
                for _ in 0..10 {
                    picked.insert(pick(&router, kind, phase).provider);
                }
            }
        }
        assert!(
            picked.iter().all(|name| !PAID.contains(&name.as_str())),
            "{picked:?}"
        );
        assert!(log.warnings().is_empty());
    }
}

#[test]
fn still_spreads_turns_between_the_free_seats_on_reflection() {
    let _log = Log::new();
    let router = seat_router(Balanced);
    let first = pick(&router, TaskType::CodeGeneration, None).provider;
    let reflect = pick(&router, TaskType::CodeGeneration, Some("reflecting")).provider;
    assert_eq!(
        BTreeSet::from([first, reflect]),
        BTreeSet::from(["opencode".to_owned(), "opencode3".to_owned()])
    );
}

#[test]
fn orders_the_fallback_chain_free_seats_first_with_the_paid_seats_kept_at_its_tail() {
    let _log = Log::new();
    let names = ranked(&seat_router(Performance), TaskType::Planning);
    assert_eq!(sorted(&names[..2]), ["opencode", "opencode3"]);
    assert_eq!(sorted(&names[2..]), ["claude", "opencode2"]);
}

#[test]
fn keeps_the_paid_seat_for_the_tail_when_one_free_seat_is_the_only_live_candidate() {
    let _log = Log::new();
    let router = gated(
        Performance,
        Rc::new(Health(|name: &str| name != "opencode3")),
    );
    let decision = pick(&router, TaskType::Planning, None);
    assert_eq!(decision.provider, "opencode");
    assert!(
        decision
            .reason
            .contains("paid seats held back while a free seat is live"),
        "{}",
        decision.reason
    );
    assert_eq!(ranked(&router, TaskType::Planning)[0], "opencode");
}

#[test]
fn opens_a_paid_seat_only_when_every_free_seat_is_benched_and_logs_the_switch_once() {
    let log = Log::new();
    let router = gated(Balanced, Rc::new(Health(|name: &str| PAID.contains(&name))));
    for _ in 0..10 {
        let decision = pick(&router, TaskType::CodeGeneration, Some("executing"));
        assert!(PAID.contains(&decision.provider.as_str()));
        assert!(
            decision.reason.contains("every free seat is benched"),
            "{}",
            decision.reason
        );
    }
    ranked(&router, TaskType::CodeGeneration);
    let warnings = log.warnings();
    assert_eq!(warnings.len(), 1);
    let meta = Value::Object(warnings[0].meta.clone().unwrap());
    assert_eq!(
        json::stringify(meta.get("component").unwrap()).unwrap(),
        "\"provider-router\""
    );
    assert_eq!(
        json::stringify(meta.get("freeSeats").unwrap()).unwrap(),
        r#"["opencode:alpha-coder-free","opencode3:beta-chat-free"]"#
    );
}

#[test]
fn keeps_the_paid_seats_closed_without_a_health_source_and_with_a_registry_that_recorded_nothing() {
    let log = Log::new();
    let registry = ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
    let is_paid = |router: &ProviderRouter| {
        PAID.contains(&pick(router, TaskType::Planning, None).provider.as_str())
    };
    for router in [
        seat_router(Performance),
        gated(Performance, Rc::new(registry.clone())),
    ] {
        assert!(!is_paid(&router));
    }

    let measured = gated(Performance, Rc::new(registry.clone()));
    registry.record_free_tier_exhausted("opencode", "429 free tier exhausted");
    registry.record_quota_exhausted("opencode3", "quota exceeded");
    assert!(is_paid(&measured));
    assert_eq!(log.warnings().len(), 1);
}

#[test]
fn leaves_a_pool_with_no_free_seat_to_scoring_with_no_log_line() {
    let log = Log::new();
    let paid_only = seats()
        .into_iter()
        .filter(|s| PAID.contains(&s.name.as_str()))
        .collect();
    let router = router(paid_only, Balanced);
    let first = pick(&router, TaskType::CodeGeneration, None).provider;
    let reflect = pick(&router, TaskType::CodeGeneration, Some("reflecting")).provider;
    assert_ne!(first, reflect);
    assert_eq!(
        sorted(&ranked(&router, TaskType::Planning)),
        ["claude", "opencode2"]
    );
    assert!(log.since().iter().all(|e| e.level != sb_log::Level::Warn));
}
