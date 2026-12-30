//! `src/dashboard/server-settings-routes.budget-body.test.ts`.

#![allow(clippy::unwrap_used)]

mod common;
mod w10_web3_routes_support;

use std::rc::Rc;

use sb_web::dashboard::server_settings_routes::handle_settings_routes;
use serde_json::{Value, json};
use w10_web3_routes_support::budget::{Ledger, budget_manager};
use w10_web3_routes_support::*;

async fn post(body: Value) -> (Answer, Rc<Ledger>) {
    let ledger = Rc::new(Ledger::default());
    let mut ctx = context();
    ctx.unified_budget_manager = Some(budget_manager(&ledger));
    let answer = Routes::new(handle_settings_routes, ctx)
        .post("/api/budget/config", &body)
        .await;
    (answer, ledger)
}

#[test]
fn stores_nothing_when_any_field_is_invalid() {
    run(async {
        let (answer, ledger) = post(json!({"dailyLimitUsd": 5, "monthlyLimitUsd": "abc"})).await;
        assert_eq!(answer.status, 400);
        assert!(answer.text.contains("monthlyLimitUsd"));
        assert!(ledger.rows.borrow().is_empty());
    });
}

#[test]
fn refuses_a_non_numeric_warn_pct() {
    run(async {
        let (answer, ledger) = post(json!({"warnPct": "abc"})).await;
        assert_eq!(answer.status, 400);
        assert!(ledger.rows.borrow().is_empty());
    });
}

#[test]
fn stores_a_fully_valid_body() {
    run(async {
        let body = json!({
            "dailyLimitUsd": 5,
            "monthlyLimitUsd": -1,
            "subLimits": {"verificationPct": 0.2},
        });
        let (answer, ledger) = post(body).await;
        assert_eq!(answer.status, 200);
        assert_eq!(ledger.stored("dailyLimitUsd").as_deref(), Some("5"));
        assert_eq!(ledger.stored("monthlyLimitUsd").as_deref(), Some("-1"));
        assert_eq!(
            ledger.stored("subLimits.verificationPct").as_deref(),
            Some("0.2")
        );
    });
}
