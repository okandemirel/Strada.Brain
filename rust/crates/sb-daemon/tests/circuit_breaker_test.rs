//! `daemon/resilience/circuit-breaker.test.ts`, case by case.

mod support_a;

use sb_daemon::daemon::resilience::circuit_breaker::{CircuitBreaker, CircuitState};
use sb_rt::pass_virtual_time;
use support_a::frozen;

const FAILURE_THRESHOLD: u8 = 3;
const BASE_COOLDOWN_MS: u64 = 60_000;

fn breaker() -> CircuitBreaker {
    CircuitBreaker::new(f64::from(FAILURE_THRESHOLD), 60_000.0, 3_600_000.0)
}

fn trip(breaker: &CircuitBreaker) {
    for _ in 0..FAILURE_THRESHOLD {
        breaker.record_failure();
    }
}

const CLOSED: CircuitState = CircuitState::Closed;
const OPEN: CircuitState = CircuitState::Open;
const HALF_OPEN: CircuitState = CircuitState::HalfOpen;

#[test]
fn starts_in_closed_state_with_is_open_returning_false() {
    frozen(|| {
        let b = breaker();
        assert_eq!(b.get_state(), CLOSED);
        assert!(!b.is_open());
    });
}

#[test]
fn transitions_to_open_after_failure_threshold_consecutive_failures() {
    frozen(|| {
        let b = breaker();
        b.record_failure();
        b.record_failure();
        assert_eq!(b.get_state(), CLOSED);
        b.record_failure();
        assert_eq!(b.get_state(), OPEN);
    });
}

#[test]
fn is_open_returns_true_when_in_open_state() {
    frozen(|| {
        let b = breaker();
        trip(&b);
        assert!(b.is_open());
    });
}

#[test]
fn transitions_to_half_open_after_cooldown_expires_is_open_returns_false() {
    frozen(|| {
        let b = breaker();
        trip(&b);
        assert_eq!(b.get_state(), OPEN);
        pass_virtual_time(BASE_COOLDOWN_MS);
        assert!(!b.is_open());
        assert_eq!(b.get_state(), HALF_OPEN);
    });
}

#[test]
fn record_success_in_half_open_transitions_to_closed_resets_failures_and_cooldown() {
    frozen(|| {
        let b = breaker();
        trip(&b);
        pass_virtual_time(BASE_COOLDOWN_MS);
        b.is_open();
        b.record_success();
        assert_eq!(b.get_state(), CLOSED);
        assert!(!b.is_open());
    });
}

#[test]
fn record_failure_in_half_open_transitions_to_open_with_doubled_cooldown() {
    frozen(|| {
        let b = breaker();
        trip(&b);
        pass_virtual_time(BASE_COOLDOWN_MS);
        b.is_open();
        b.record_failure();
        assert_eq!(b.get_state(), OPEN);
        pass_virtual_time(BASE_COOLDOWN_MS);
        assert!(b.is_open());
        pass_virtual_time(BASE_COOLDOWN_MS);
        assert!(!b.is_open());
        assert_eq!(b.get_state(), HALF_OPEN);
    });
}

#[test]
fn cooldown_doubles_on_each_half_open_failure_capped_at_max_cooldown_ms() {
    frozen(|| {
        let b = CircuitBreaker::new(1.0, 1000.0, 4000.0);
        b.record_failure();
        assert_eq!(b.get_state(), OPEN);
        for cooldown in [1000, 2000, 4000] {
            pass_virtual_time(cooldown);
            b.is_open();
            assert_eq!(b.get_state(), HALF_OPEN);
            b.record_failure();
            assert_eq!(b.get_state(), OPEN);
        }
        pass_virtual_time(4000);
        b.is_open();
        assert_eq!(b.get_state(), HALF_OPEN);
    });
}

#[test]
fn reset_forces_closed_state_regardless_of_current_state() {
    frozen(|| {
        let b = breaker();
        trip(&b);
        assert_eq!(b.get_state(), OPEN);
        b.reset();
        assert_eq!(b.get_state(), CLOSED);
        assert!(!b.is_open());
    });
}

#[test]
fn get_state_returns_correct_circuit_state_at_each_stage() {
    frozen(|| {
        let b = breaker();
        assert_eq!(b.get_state(), CLOSED);
        trip(&b);
        assert_eq!(b.get_state(), OPEN);
        pass_virtual_time(BASE_COOLDOWN_MS);
        b.is_open();
        assert_eq!(b.get_state(), HALF_OPEN);
        b.record_success();
        assert_eq!(b.get_state(), CLOSED);
    });
}

#[test]
fn serialize_deserialize_round_trips_state_for_persistence() {
    frozen(|| {
        let b = breaker();
        trip(&b);
        let serialized = b.serialize();
        assert_eq!(serialized.state, OPEN);
        assert_eq!(
            serialized.consecutive_failures,
            f64::from(FAILURE_THRESHOLD)
        );
        assert!(serialized.last_failure_time > 0.0);
        assert_eq!(serialized.cooldown_ms, 60_000.0);

        let restored = CircuitBreaker::deserialize(serialized, 3.0, 60_000.0, 3_600_000.0);
        assert_eq!(restored.get_state(), OPEN);
        assert!(restored.is_open());
    });
}

#[test]
fn record_success_in_closed_state_is_a_no_op_stays_closed() {
    frozen(|| {
        let b = breaker();
        b.record_success();
        assert_eq!(b.get_state(), CLOSED);
    });
}

#[test]
fn a_success_in_closed_clears_the_failure_streak_failures_days_apart_never_add_up_to_a_trip() {
    frozen(|| {
        let b = breaker();
        for _ in 0..3 {
            b.record_failure();
            for _ in 0..500 {
                b.record_success();
            }
        }
        assert_eq!(b.serialize().consecutive_failures, 0.0);
        assert_eq!(b.get_state(), CLOSED);
        assert!(!b.is_open());

        b.record_failure();
        b.record_failure();
        b.record_failure();
        assert_eq!(b.get_state(), OPEN);
    });
}

#[test]
fn partial_failures_below_threshold_do_not_transition_to_open() {
    frozen(|| {
        let b = breaker();
        b.record_failure();
        b.record_failure();
        assert_eq!(b.get_state(), CLOSED);
        assert!(!b.is_open());
    });
}
