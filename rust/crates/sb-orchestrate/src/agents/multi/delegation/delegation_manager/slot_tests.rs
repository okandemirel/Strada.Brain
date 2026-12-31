//! The concurrency slot cases of `delegation-manager.test.ts` ("concurrency slot accounting"),
//! run through `delegate`: `delegateAsync` is not ported.
#![allow(clippy::unwrap_used)]

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::agents::multi::delegation::delegation_types::{
    DelegationMode, DelegationRequest, DelegationTypeConfig, ModelTier,
};
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_net::net::Thrown;
use sb_rt::{AbortController, Task, start, yield_now};

use super::DelegationManager;
use super::chain_scope_tests::{Given, Harness, harness, quiet_logger};
use super::delegation_run::ActiveDelegation;

const PARENT: &str = "parent-001";

/// A network that never answers.
struct Hang;

impl sb_net::net::Fetch for Hang {
    fn fetch(
        &self,
        _: &str,
        _: sb_net::net::RequestInit,
    ) -> Task<Result<sb_net::net::Response, Thrown>> {
        Task::pending()
    }
}

fn types() -> Vec<DelegationTypeConfig> {
    vec![DelegationTypeConfig {
        name: "code_review".to_owned(),
        tier: ModelTier::Cheap,
        timeout_ms: 60_000.0,
        max_iterations: 3.0,
        system_prompt: None,
    }]
}

/// With no credential, the setup of a run throws after its slot is taken.
fn failing_setup() -> Harness {
    harness(Given {
        types: types(),
        credentials: Vec::new(),
        ..Given::default()
    })
}

fn request() -> DelegationRequest {
    DelegationRequest {
        r#type: "code_review".to_owned(),
        task: "x".into(),
        context: None,
        parent_agent_id: PARENT.to_owned(),
        depth: 0.0,
        mode: DelegationMode::Sync,
        tool_context: ToolContext::default(),
        budget_slice: None,
    }
}

fn slots(manager: &DelegationManager) -> Option<f64> {
    manager.parent_concurrency.borrow().get(PARENT).copied()
}

const SIBLING: &str = "sibling-1";

/// A live sibling holds one slot.
fn add_sibling(manager: &DelegationManager) {
    manager.active.borrow_mut().insert(
        SIBLING.to_owned(),
        Rc::new(ActiveDelegation {
            abort: AbortController::new(),
            log_id: 0.0,
            parent_agent_id: PARENT.to_owned(),
            r#type: "code_review".to_owned(),
            started_at: sb_rt::date_now(),
            cancelled: Cell::new(false),
            settled: Task::pending(),
        }),
    );
    manager
        .parent_concurrency
        .borrow_mut()
        .insert(PARENT.to_owned(), 1.0);
}

fn run(test: impl AsyncFnOnce() + 'static) {
    quiet_logger();
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        test().await;
    })
    .unwrap();
}

#[test]
fn releases_the_slot_when_delegate_setup_throws_h13() {
    run(async || {
        let h = failing_setup();
        assert!(h.manager.delegate(request()).await.is_err());
        assert_eq!(slots(&h.manager).unwrap_or(0.0), 0.0);
    });
}

#[test]
fn releases_only_its_own_slot_when_a_setup_throwing_delegate_has_a_live_sibling_h14() {
    run(async || {
        let h = failing_setup();
        add_sibling(&h.manager);
        assert!(h.manager.delegate(request()).await.is_err());
        assert_eq!(slots(&h.manager), Some(1.0));
        assert!(h.manager.active.borrow().contains_key(SIBLING));
    });
}

#[test]
fn releases_a_cancelled_delegations_slot_exactly_once_even_with_a_sibling_m17() {
    run(async || {
        let h = harness(Given {
            types: types(),
            tier_spec: "openai:gpt-x",
            http: Some(Rc::new(Hang)),
            ..Given::default()
        });
        add_sibling(&h.manager);
        let running = start(h.manager.delegate(request()));
        let sub_id = loop {
            let own = |id: &&String| *id != SIBLING;
            if let Some(id) = h.manager.active.borrow().keys().find(own).cloned() {
                break id;
            }
            yield_now().await;
        };
        assert_eq!(slots(&h.manager), Some(2.0));

        h.manager.cancel_delegation(&sub_id).unwrap();
        assert!(running.await.is_err());

        assert_eq!(slots(&h.manager), Some(1.0));
        assert!(h.manager.active.borrow().keys().eq([SIBLING]));
    });
}
