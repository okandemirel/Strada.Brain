//! A review whose cost cannot be recorded is a review that threw: the billed call fails inside the
//! verifier's `try`, as the original's does, and its reply is not judged.

#![allow(clippy::unwrap_used)]

mod sup1_support;

use std::cell::Cell;
use std::rc::Rc;

use sb_budget::agents::providers::billed_call::install_provider_usage_ledger;
use sb_contracts::AppError;
use sb_engine::agent_core::engine::accounting::{
    ProviderUsageLedgerDeps, create_provider_usage_ledger,
};
use sb_goals::supervisor::supervisor_types::Verdict;
use sup1_support::verifier::*;
use sup1_support::*;

#[test]
fn a_review_whose_cost_cannot_be_recorded_is_skipped_with_the_ledgers_words() {
    run(async {
        install_provider_usage_ledger(Some(create_provider_usage_ledger(
            ProviderUsageLedgerDeps::default(),
        )));
        let approve = r#"{"verdict":"approve"}"#;
        let reviewer = Reviewer::new(
            "kimi",
            true,
            Reply {
                chunks: vec![approve],
                result: Ok(response(approve, Some((1200.0, 300.0)))),
            },
        );
        let manager = Manager {
            candidates: Some(vec![
                ("Claude", "model-a"),
                ("Kimi (Moonshot)", "invented-coder"),
            ]),
            available: vec![("Kimi (Moonshot)", "invented-coder")],
            builds: Some(("kimi", reviewer.clone())),
            any_name: false,
        };
        let asked = Rc::new(Cell::new(0));
        let mut context = chat_context();
        let count = asked.clone();
        context.envelope.on_usage = Some(Rc::new(move |_| {
            count.set(count.get() + 1);
            Err(AppError::new("database is locked"))
        }));

        let verify = verifier(manager, None);
        let verdict = verify(worker_node(), context).await.unwrap();

        assert_eq!(asked.get(), 1);
        assert_eq!(verdict.verdict, Verdict::Skipped);
        let issues = verdict.issues.unwrap_or_default();
        assert!(
            issues
                .iter()
                .any(|i| i.to_string_lossy().contains("database is locked")),
            "{issues:?}"
        );
    });
}
