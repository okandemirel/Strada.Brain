//! `framework-store-handoff.test.ts`. Its fourth case reads the boot path of `bootstrap.ts`; the
//! Rust product has no boot wiring of the framework sync yet, so that case is left.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_app::core::framework_store_handoff::{FrameworkStoreHandoff, FrameworkSyncOutcome};

type Seen = Rc<RefCell<Vec<FrameworkSyncOutcome<&'static str>>>>;

fn consumer() -> (Seen, impl Fn(&FrameworkSyncOutcome<&'static str>) + 'static) {
    let seen = Seen::default();
    let into = seen.clone();
    (seen, move |outcome| into.borrow_mut().push(outcome.clone()))
}

fn outcome(store: &'static str, failure: Option<&str>) -> FrameworkSyncOutcome<&'static str> {
    FrameworkSyncOutcome {
        store: Some(store),
        failure: failure.map(str::to_owned),
    }
}

#[test]
fn framework_store_handoff_audited_2026_09_02_does_not_hand_over_a_store_that_exists_but_whose_sync_has_not_settled()
 {
    let handoff = FrameworkStoreHandoff::new();
    let (seen, consume) = consumer();
    handoff.on_settled(consume);
    assert!(!handoff.settled());
    assert!(seen.borrow().is_empty());

    handoff.settle(outcome("unsynced-yet", None));
    assert_eq!(*seen.borrow(), [outcome("unsynced-yet", None)]);
}

#[test]
fn framework_store_handoff_audited_2026_09_02_hands_over_immediately_when_the_sync_settled_before_the_consumer_registered()
 {
    let handoff = FrameworkStoreHandoff::new();
    handoff.settle(outcome("synced", None));

    let (seen, consume) = consumer();
    handoff.on_settled(consume);
    assert_eq!(*seen.borrow(), [outcome("synced", None)]);
}

#[test]
fn framework_store_handoff_audited_2026_09_02_carries_a_failed_sync_s_reason_alongside_whatever_store_was_opened()
 {
    let handoff = FrameworkStoreHandoff::new();
    let (seen, consume) = consumer();
    handoff.on_settled(consume);

    let failed = outcome(
        "persisted-snapshots",
        Some("git clone failed: network unreachable"),
    );
    handoff.settle(failed.clone());
    assert_eq!(*seen.borrow(), [failed]);
    // A second settlement (e.g. a retry) cannot re-fire the wiring.
    handoff.settle(outcome("again", None));
    assert_eq!(seen.borrow().len(), 1);
}
