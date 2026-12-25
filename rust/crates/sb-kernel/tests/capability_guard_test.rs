//! `agent-core/control/capability-guard.test.ts`.
#![allow(clippy::unwrap_used)]

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::JsString;
use sb_kernel::agent_core::control::*;
use sb_rt::{Task, start};

const CAP: &str = "unity-bridge";

fn mk_reg(config: CapabilityRegistryConfig) -> Rc<CapabilityRegistry> {
    Rc::new(CapabilityRegistry::new(
        Rc::new(FakeClock::new(0.0)),
        config,
    ))
}

fn fail(reg: &CapabilityRegistry, times: usize) {
    for _ in 0..times {
        reg.record_failure(CAP, &JsString::from("boom"));
    }
}

fn down_reg() -> Rc<CapabilityRegistry> {
    let reg = mk_reg(CapabilityRegistryConfig {
        down_cooldown_ms: 1000.0,
        ..DEFAULT_CAPABILITY_CONFIG
    });
    reg.register(CAP, None);
    fail(&reg, 5);
    reg
}

struct Adapter {
    revived: bool,
    calls: Cell<u32>,
}

impl Adapter {
    fn new(revived: bool) -> Rc<Self> {
        Rc::new(Self {
            revived,
            calls: Cell::new(0),
        })
    }
}

impl CapabilityAdapter for Adapter {
    fn capability_id(&self) -> &str {
        CAP
    }
    fn revive(&self) -> Task<Result<bool, AppError>> {
        self.calls.set(self.calls.get() + 1);
        let revived = self.revived;
        start(async move { Ok(revived) })
    }
}

type Answer = Result<&'static str, AppError>;

/// `guardExecute` with a `run` that answers `answer`; also how often it beat.
fn guarded(
    reg: Rc<CapabilityRegistry>,
    adapter: Option<Rc<Adapter>>,
    answer: Answer,
) -> (Result<GuardExecuteResult<&'static str>, AppError>, u32) {
    let beats = Rc::new(Cell::new(0));
    let counted = beats.clone();
    let out = Rc::new(Cell::new(None));
    let slot = out.clone();
    sb_rt::run(async move {
        let beat = move || counted.set(counted.get() + 1);
        let params = GuardExecuteParams {
            registry: &reg,
            capability_id: CAP,
            adapter: adapter.as_deref().map(|a| a as &dyn CapabilityAdapter),
            emit_heartbeat: Some(&beat),
            run: Box::new(move || start(async move { answer })),
            cancel_reason: None,
        };
        slot.set(Some(guard_execute(params).await));
    })
    .unwrap();
    (out.take().unwrap(), beats.get())
}

fn ok_value(res: Result<GuardExecuteResult<&'static str>, AppError>) -> &'static str {
    match res {
        Ok(GuardExecuteResult::Ok(value)) => value,
        _ => panic!("not ok"),
    }
}

fn needs(res: Result<GuardExecuteResult<&'static str>, AppError>) -> String {
    match res {
        Ok(GuardExecuteResult::Blocked(blocked)) => blocked.needs,
        _ => panic!("not blocked"),
    }
}

fn thrown(res: Result<GuardExecuteResult<&'static str>, AppError>) -> String {
    match res {
        Err(e) => e.message,
        Ok(_) => panic!("did not throw"),
    }
}

fn class(message: &str, reason: Option<CancelReason>) -> &'static str {
    classify_tool_error(&AppError::new(message), reason.as_ref()).as_str()
}

fn call_stall() -> CancelReason {
    CancelReason::ProviderStall {
        scope: ScopeLevel::Call,
    }
}

#[test]
fn a_substrate_cancel_reason_is_a_capability_failure() {
    assert_eq!(class("aborted", Some(call_stall())), "capability-failure");
    let hard = CancelReason::HardTimeout {
        scope: ScopeLevel::Call,
    };
    assert_eq!(class("aborted", Some(hard)), "capability-failure");
}

#[test]
fn a_transport_signature_is_a_capability_failure() {
    for text in [
        "connect ECONNREFUSED 127.0.0.1:9000",
        "socket hang up",
        "fetch failed",
    ] {
        assert_eq!(class(text, None), "capability-failure");
    }
}

#[test]
fn a_plain_tool_error_or_non_substrate_reason_is_tool_logic() {
    assert_eq!(class("invalid argument: path required", None), "tool-logic");
    assert_eq!(
        classify_tool_error(&JsString::from("file not found"), None).as_str(),
        "tool-logic"
    );
    assert_eq!(
        class("aborted", Some(CancelReason::UserCancel)),
        "tool-logic"
    );
    let budget = CancelReason::BudgetExhausted {
        resource: TokenResource::Tokens,
    };
    assert_eq!(class("aborted", Some(budget)), "tool-logic");
}

#[test]
fn a_benign_cancel_reason_is_authoritative_over_transport_looking_text() {
    for (text, reason) in [
        ("connection closed", CancelReason::FirstSuccessSatisfied),
        ("socket hang up", CancelReason::UserCancel),
        ("ECONNRESET", CancelReason::TaskWinddown),
    ] {
        assert_eq!(class(text, Some(reason)), "tool-logic");
    }
}

#[test]
fn a_live_capability_runs_directly_and_a_real_success_heals_to_live() {
    let reg = mk_reg(DEFAULT_CAPABILITY_CONFIG);
    reg.register(CAP, CapabilityStatus::Live);
    let (res, beats) = guarded(reg.clone(), None, Ok("42"));
    assert_eq!(ok_value(res), "42");
    assert!(reg.is_live(CAP));
    assert_eq!(beats, 0);
}

#[test]
fn a_tool_that_returns_an_error_is_an_ok_result_and_heals_to_live() {
    let reg = mk_reg(DEFAULT_CAPABILITY_CONFIG);
    reg.register(CAP, None);
    let (res, _) = guarded(reg.clone(), None, Ok("compile error CS1002"));
    assert_eq!(ok_value(res), "compile error CS1002");
    assert!(reg.is_live(CAP));
}

#[test]
fn revive_succeeds_and_the_run_proceeds_with_a_heartbeat_around_it() {
    let reg = down_reg();
    assert!(!reg.can_attempt(CAP));
    let adapter = Adapter::new(true);
    let (res, beats) = guarded(reg.clone(), Some(adapter.clone()), Ok("ok"));
    assert_eq!(ok_value(res), "ok");
    assert_eq!(adapter.calls.get(), 1);
    assert!(beats >= 2);
    assert!(reg.is_live(CAP));
}

#[test]
fn revive_fails_and_the_call_is_blocked_with_a_heartbeat() {
    let adapter = Adapter::new(false);
    let (res, beats) = guarded(down_reg(), Some(adapter.clone()), Ok("ok"));
    assert_eq!(needs(res), CAP);
    assert_eq!(adapter.calls.get(), 1);
    assert!(beats >= 2);
}

#[test]
fn no_adapter_on_a_down_capability_is_blocked() {
    let (res, _) = guarded(down_reg(), None, Ok("ok"));
    assert_eq!(needs(res), CAP);
}

#[test]
fn a_capability_failure_that_knocks_the_substrate_down_is_blocked() {
    let reg = mk_reg(DEFAULT_CAPABILITY_CONFIG);
    reg.register(CAP, None);
    fail(&reg, 4);
    assert!(reg.can_attempt(CAP));
    let (res, _) = guarded(reg, None, Err(AppError::new("ECONNRESET")));
    assert_eq!(needs(res), CAP);
}

#[test]
fn a_tool_logic_error_rethrows_and_leaves_health_unchanged() {
    let reg = mk_reg(DEFAULT_CAPABILITY_CONFIG);
    reg.register(CAP, CapabilityStatus::Live);
    let (res, _) = guarded(reg.clone(), None, Err(AppError::new("invalid argument")));
    assert_eq!(thrown(res), "invalid argument");
    assert!(reg.is_live(CAP));
}

#[test]
fn a_transient_blip_below_the_down_threshold_rethrows() {
    let reg = mk_reg(DEFAULT_CAPABILITY_CONFIG);
    reg.register(CAP, CapabilityStatus::Live);
    let (res, _) = guarded(reg.clone(), None, Err(AppError::new("ETIMEDOUT")));
    assert_eq!(thrown(res), "ETIMEDOUT");
    assert!(reg.can_attempt(CAP));
    assert_eq!(
        reg.get_state(CAP).map(|s| s.consecutive_failures),
        Some(1.0)
    );
}
