//! The `CancelReason` and `CancelToken` blocks of `agent-core/control/control-plane.test.ts`.

use std::cell::RefCell;
use std::rc::Rc;

use sb_rt::{CancelReason, CancelToken, ScopeLevel, Thrown, TokenResource, VerdictCause};

fn parent_cancelled(root: CancelReason) -> CancelReason {
    CancelReason::ParentCancelled {
        root_cause: Rc::new(root),
    }
}

type Heard = Rc<RefCell<Vec<CancelReason>>>;

fn listener(heard: &Heard) -> impl FnOnce(&CancelReason) -> Result<(), Thrown> + 'static {
    let heard = heard.clone();
    move |reason| {
        heard.borrow_mut().push(reason.clone());
        Ok(())
    }
}

const STALL: CancelReason = CancelReason::ProviderStall {
    scope: ScopeLevel::Call,
};

#[test]
fn is_benign_control_plane_kinds_are_benign_genuine_kinds_are_not() {
    assert!(CancelReason::UserCancel.is_benign());
    assert!(CancelReason::TaskWinddown.is_benign());
    assert!(CancelReason::FirstSuccessSatisfied.is_benign());
    assert!(!STALL.is_benign());
    let hard = CancelReason::HardTimeout {
        scope: ScopeLevel::Task,
    };
    assert!(!hard.is_benign());
    assert!(!CancelReason::TaskInactivity.is_benign());
    let budget = CancelReason::BudgetExhausted {
        resource: TokenResource::Tokens,
    };
    assert!(!budget.is_benign());
    let verdict = CancelReason::VerdictStop {
        cause: VerdictCause::Health,
    };
    assert!(!verdict.is_benign());
}

#[test]
fn is_benign_parent_cancelled_inherits_the_root_causes_benignity() {
    assert!(parent_cancelled(CancelReason::UserCancel).is_benign());
    let hard = CancelReason::HardTimeout {
        scope: ScopeLevel::Task,
    };
    assert!(!parent_cancelled(hard).is_benign());
}

#[test]
fn describe_cancel_reason_produces_a_stable_label() {
    assert_eq!(STALL.describe(), "provider-stall:call");
    assert_eq!(
        parent_cancelled(CancelReason::UserCancel).describe(),
        "parent-cancelled(user-cancel)"
    );
}

#[test]
fn fans_out_cancel_to_children_in_flight_ops_and_listeners_sets_reason() {
    let root = CancelToken::new();
    let child = root.child();
    let (in_flight, heard) = (Heard::default(), Heard::default());
    let _op = root.register_in_flight(listener(&in_flight)).unwrap();
    let _sub = child.on_abort(listener(&heard)).unwrap();

    root.cancel(CancelReason::UserCancel);

    assert!(root.aborted());
    assert_eq!(root.reason(), Some(CancelReason::UserCancel));
    assert_eq!(*in_flight.borrow(), [CancelReason::UserCancel]);
    assert!(child.aborted());
    assert_eq!(
        child.reason(),
        Some(parent_cancelled(CancelReason::UserCancel))
    );
    assert_eq!(heard.borrow().len(), 1);
}

#[test]
fn is_first_writer_wins_on_reason() {
    let token = CancelToken::new();
    token.cancel(STALL);
    token.cancel(CancelReason::UserCancel);
    assert_eq!(token.reason(), Some(STALL));
}

#[test]
fn a_child_created_after_the_parent_is_cancelled_is_born_cancelled() {
    let root = CancelToken::new();
    root.cancel(CancelReason::TaskWinddown);
    let child = root.child();
    assert!(child.aborted());
    assert!(child.is_benign());
}

#[test]
fn register_in_flight_aborts_immediately_if_already_cancelled_dispose_unregisters() {
    let token = CancelToken::new();
    token.cancel(CancelReason::UserCancel);
    let late = Heard::default();
    let _late = token.register_in_flight(listener(&late)).unwrap();
    assert_eq!(*late.borrow(), [CancelReason::UserCancel]);

    let second = CancelToken::new();
    let op = Heard::default();
    let registration = second.register_in_flight(listener(&op)).unwrap();
    registration.dispose();
    second.cancel(CancelReason::UserCancel);
    assert!(op.borrow().is_empty());
}

#[test]
fn signal_aborted_integrates_with_abort_signal() {
    let token = CancelToken::new();
    assert!(!token.signal().aborted());
    token.cancel(CancelReason::UserCancel);
    assert!(token.signal().aborted());
}
