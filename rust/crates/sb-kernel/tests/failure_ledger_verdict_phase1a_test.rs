//! `agent-core/control/failure-ledger.verdict.phase1a.test.ts`.

mod common;

use std::cell::Cell;
use std::rc::Rc;

use common::*;
use sb_kernel::agent_core::control::*;

#[derive(Default)]
struct StubHealthCore {
    abort: Cell<bool>,
    ask: Cell<bool>,
    consec: Cell<f64>,
    backoff: Cell<f64>,
    successes: Cell<u32>,
    failures: Cell<u32>,
}

impl HealthCore for StubHealthCore {
    fn record_success(&self) {
        self.successes.set(self.successes.get() + 1);
    }
    fn record_failure(&self) {
        self.failures.set(self.failures.get() + 1);
    }
    fn should_abort(&self) -> bool {
        self.abort.get()
    }
    fn should_ask_user(&self) -> bool {
        self.ask.get()
    }
    fn backoff_ms(&self) -> f64 {
        self.backoff.get()
    }
    fn consecutive(&self) -> f64 {
        self.consec.get()
    }
}

fn stubbed() -> (Rc<StubHealthCore>, Rc<dyn FailureLedger>) {
    let stub = Rc::new(StubHealthCore::default());
    let ledger = create_failure_ledger(stub.clone());
    (stub, ledger)
}

const HEALTH_STOP: RunVerdict = RunVerdict::Stop {
    reason: CancelReason::VerdictStop {
        cause: VerdictCause::Health,
    },
    finalize: Finalize::Hard,
};

#[test]
fn should_abort_stops_hard() {
    let (stub, ledger) = stubbed();
    stub.abort.set(true);
    stub.consec.set(5.0);
    assert_eq!(ledger.verdict(&vin()), HEALTH_STOP);
}

#[test]
fn should_ask_user_asks_with_the_served_backoff() {
    let (stub, ledger) = stubbed();
    stub.ask.set(true);
    stub.consec.set(3.0);
    stub.backoff.set(30_000.0);
    let v = ledger.verdict(&vin());
    assert!(
        matches!(v, RunVerdict::AskUser { backoff_ms, .. } if backoff_ms == 30_000.0),
        "{v:?}"
    );
}

#[test]
fn consecutive_failures_retry_with_the_served_backoff() {
    let (stub, ledger) = stubbed();
    stub.consec.set(1.0);
    stub.backoff.set(10_000.0);
    let v = ledger.verdict(&vin());
    assert!(
        matches!(v, RunVerdict::Retry { backoff_ms, .. } if backoff_ms == 10_000.0),
        "{v:?}"
    );
}

#[test]
fn all_inert_continues() {
    let (_, ledger) = stubbed();
    assert_eq!(ledger.verdict(&vin()).decision(), "continue");
}

#[test]
fn inert_terminator_inputs_never_drive_the_verdict() {
    let (stub, ledger) = stubbed();
    assert_eq!(ledger.verdict(&vin()).decision(), "continue");
    stub.abort.set(true);
    assert_eq!(ledger.verdict(&vin()), HEALTH_STOP);
}

#[test]
fn a_real_success_resets_the_core_a_probe_success_does_not() {
    let (stub, ledger) = stubbed();
    ledger.record_success("p", SuccessKind::Probe);
    assert_eq!(stub.successes.get(), 0);
    ledger.record_success("p", SuccessKind::Real);
    assert_eq!(stub.successes.get(), 1);
}

#[test]
fn benign_failures_never_poison_health() {
    let (stub, ledger) = stubbed();
    ledger.record_failure("p", true);
    assert_eq!(stub.failures.get(), 0);
    ledger.record_failure("p", false);
    assert_eq!(stub.failures.get(), 1);
}
