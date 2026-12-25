//! `agent-core/control/capability-registry.test.ts`.
#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_js::JsString;
use sb_kernel::agent_core::control::*;

fn mk_with(config: CapabilityRegistryConfig) -> (FakeClock, CapabilityRegistry) {
    let clock = FakeClock::new(0.0);
    let reg = CapabilityRegistry::new(Rc::new(clock.clone()), config);
    (clock, reg)
}

fn mk() -> (FakeClock, CapabilityRegistry) {
    mk_with(DEFAULT_CAPABILITY_CONFIG)
}

const CAP: &str = "unity-bridge";

fn fail(reg: &CapabilityRegistry, id: &str, times: usize) {
    for _ in 0..times {
        reg.record_failure(id, &JsString::from("e"));
    }
}

fn state(reg: &CapabilityRegistry, id: &str) -> CapabilityState {
    reg.get_state(id).unwrap()
}

fn advertised(reg: &CapabilityRegistry, id: &str) -> (bool, bool) {
    let a = reg.advertisement(id);
    (a.advertise, a.warn)
}

#[test]
fn defaults_to_unknown_in_process_registers_live_re_register_is_idempotent() {
    let (_, reg) = mk();
    reg.register(CAP, None);
    assert_eq!(state(&reg, CAP).status, CapabilityStatus::Unknown);
    reg.register("in-process", CapabilityStatus::Live);
    assert!(reg.is_live("in-process"));
    reg.record_real_success(CAP);
    reg.register(CAP, None);
    assert!(reg.is_live(CAP));
}

#[test]
fn an_unregistered_capability_is_unknown_and_not_advertisable() {
    let (_, reg) = mk();
    assert_eq!(
        reg.effective_status("never-seen"),
        CapabilityStatus::Unknown
    );
    assert_eq!(advertised(&reg, "never-seen"), (false, false));
    assert!(!reg.is_live("never-seen"));
}

#[test]
fn a_real_success_heals_fully_to_live_and_clears_escalation() {
    let (_, reg) = mk();
    reg.register(CAP, None);
    fail(&reg, CAP, 5);
    assert_eq!(state(&reg, CAP).status, CapabilityStatus::Down);
    reg.record_real_success(CAP);
    let s = state(&reg, CAP);
    assert_eq!(s.status, CapabilityStatus::Live);
    assert_eq!(s.consecutive_failures, 0.0);
    assert_eq!(s.down_episodes, 0.0);
}

#[test]
fn a_probe_success_heals_only_to_degraded_and_keeps_down_episodes() {
    let (_, reg) = mk();
    reg.register(CAP, None);
    fail(&reg, CAP, 5);
    reg.record_probe_success(CAP);
    let s = state(&reg, CAP);
    assert_eq!(s.status, CapabilityStatus::Degraded);
    assert_eq!(s.down_episodes, 1.0);
}

#[test]
fn a_probe_never_downgrades_an_already_live_capability() {
    let (_, reg) = mk();
    reg.register(CAP, CapabilityStatus::Live);
    reg.record_probe_success(CAP);
    assert_eq!(state(&reg, CAP).status, CapabilityStatus::Live);
}

#[test]
fn a_probe_healed_capability_is_advertisable_not_silently_withheld() {
    let (_, reg) = mk();
    reg.register(CAP, None);
    fail(&reg, CAP, 5);
    reg.record_probe_success(CAP);
    assert_eq!(reg.effective_status(CAP), CapabilityStatus::Degraded);
    assert_eq!(advertised(&reg, CAP), (true, true));
    assert!(reg.can_attempt(CAP));
}

#[test]
fn escalates_unknown_to_degraded_to_down() {
    let (_, reg) = mk();
    reg.register(CAP, None);
    fail(&reg, CAP, 1);
    assert_eq!(state(&reg, CAP).status, CapabilityStatus::Unknown);
    fail(&reg, CAP, 1);
    assert_eq!(state(&reg, CAP).status, CapabilityStatus::Degraded);
    fail(&reg, CAP, 3);
    assert_eq!(state(&reg, CAP).status, CapabilityStatus::Down);
}

#[test]
fn a_sub_threshold_failure_does_not_degrade_a_live_capability() {
    let (_, reg) = mk();
    reg.register(CAP, CapabilityStatus::Live);
    fail(&reg, CAP, 1);
    assert_eq!(state(&reg, CAP).status, CapabilityStatus::Live);
    assert_eq!(state(&reg, CAP).consecutive_failures, 1.0);
}

#[test]
fn the_down_cooldown_doubles_per_down_episode() {
    let (_, reg) = mk_with(CapabilityRegistryConfig {
        down_cooldown_ms: 1000.0,
        max_cooldown_ms: 100_000.0,
        ..DEFAULT_CAPABILITY_CONFIG
    });
    reg.register(CAP, None);
    fail(&reg, CAP, 5);
    assert_eq!(state(&reg, CAP).cooldown_until, 1000.0);
    assert_eq!(state(&reg, CAP).down_episodes, 1.0);
    fail(&reg, CAP, 1);
    assert_eq!(state(&reg, CAP).cooldown_until, 2000.0);
    assert_eq!(state(&reg, CAP).down_episodes, 2.0);
}

fn one_second_down() -> CapabilityRegistryConfig {
    CapabilityRegistryConfig {
        down_cooldown_ms: 1000.0,
        ..DEFAULT_CAPABILITY_CONFIG
    }
}

#[test]
fn a_down_capability_auto_recovers_to_unknown_after_its_cooldown() {
    let (clock, reg) = mk_with(one_second_down());
    reg.register(CAP, None);
    fail(&reg, CAP, 5);
    assert_eq!(reg.effective_status(CAP), CapabilityStatus::Down);
    clock.advance(999.0);
    assert_eq!(reg.effective_status(CAP), CapabilityStatus::Down);
    clock.advance(2.0);
    assert_eq!(reg.effective_status(CAP), CapabilityStatus::Unknown);
}

#[test]
fn live_advertises_degraded_warns_down_and_unknown_are_withheld() {
    let (_, reg) = mk();
    reg.register("live-cap", CapabilityStatus::Live);
    assert_eq!(advertised(&reg, "live-cap"), (true, false));
    reg.register("deg-cap", None);
    fail(&reg, "deg-cap", 2);
    assert_eq!(advertised(&reg, "deg-cap"), (true, true));
    reg.register("down-cap", None);
    fail(&reg, "down-cap", 5);
    assert_eq!(advertised(&reg, "down-cap"), (false, false));
    assert_eq!(advertised(&reg, "unknown-cap"), (false, false));
}

#[test]
fn can_attempt_is_false_only_for_a_still_cooling_down_capability() {
    let (clock, reg) = mk_with(one_second_down());
    reg.register(CAP, CapabilityStatus::Live);
    assert!(reg.can_attempt(CAP));
    fail(&reg, CAP, 5);
    assert!(!reg.can_attempt(CAP));
    clock.advance(1001.0);
    assert!(reg.can_attempt(CAP));
}

#[test]
fn build_blocked_and_format_blocked_produce_the_stable_wire_shape() {
    let with_feature = build_blocked(
        "unity-bridge",
        JsString::from("bridge disconnected"),
        Some("compile"),
    );
    assert_eq!(with_feature.capability, "unity-bridge");
    assert_eq!(with_feature.feature.as_deref(), Some("compile"));
    assert_eq!(with_feature.needs, "unity-bridge#compile");
    assert_eq!(
        format_blocked(&with_feature),
        JsString::from("BLOCKED needs=unity-bridge#compile — bridge disconnected")
    );
    let no_feature = build_blocked("network", JsString::from("offline"), None);
    assert_eq!(no_feature.needs, "network");
    assert_eq!(no_feature.feature, None);
    assert_eq!(
        format_blocked(&no_feature),
        JsString::from("BLOCKED needs=network — offline")
    );
}

#[test]
fn the_default_config_mirrors_the_provider_health_thresholds() {
    assert_eq!(DEFAULT_CAPABILITY_CONFIG.degraded_threshold, 2.0);
    assert_eq!(DEFAULT_CAPABILITY_CONFIG.down_threshold, 5.0);
}
