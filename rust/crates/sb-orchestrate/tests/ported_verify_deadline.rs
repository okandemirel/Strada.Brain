//! `src/supervisor/verify-deadline.test.ts`.
#![allow(clippy::unwrap_used)]

mod sup1_support;

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::supervisor::supervisor_types::NodeResult;
use sb_goals::supervisor::supervisor_types::{Verdict, VerificationVerdict};
use sb_js::JsString;
use sb_orchestrate::supervisor::supervisor_brain::verification::Verification;
use sb_orchestrate::supervisor::supervisor_brain::with_verify_deadline;
use sb_rt::{AbortController, AbortReason, Task, sleep, start};
use sup1_support::*;

fn never_verify() -> Verification<NodeResult> {
    Rc::new(|_| Task::<Result<VerificationVerdict, AppError>>::pending())
}

fn said(verdict: &VerificationVerdict) -> String {
    let issues = verdict.issues.clone().unwrap_or_default();
    let text: Vec<String> = issues.iter().map(JsString::to_string_lossy).collect();
    text.join(" ")
}

#[test]
fn gives_up_after_the_deadline_and_says_nobody_answered() {
    run(async {
        let bounded = with_verify_deadline(never_verify(), 60_000.0, None);
        let pending = bounded(ok("n1"));
        sleep(61_000.0).await;
        let verdict = pending.await.unwrap();
        assert_eq!(verdict.verdict, Verdict::Skipped);
        assert!(said(&verdict).contains("did not answer"));
    });
}

#[test]
fn answers_at_once_when_the_run_is_aborted() {
    run(async {
        let controller = AbortController::new();
        let bounded = with_verify_deadline(
            never_verify(),
            10.0 * 60_000.0,
            Some(controller.signal().clone()),
        );
        let started = sb_rt::date_now();
        let pending = bounded(ok("n1"));
        controller.abort(AbortReason::Aborted);
        let verdict = pending.await.unwrap();
        assert_eq!(verdict.verdict, Verdict::Skipped);
        assert!(said(&verdict).contains("aborted"));
        assert!(sb_rt::date_now() - started < 1_000.0);
    });
}

#[test]
fn passes_a_real_verdict_straight_through() {
    run(async {
        let calls = Rc::new(Cell::new(0));
        let counted = calls.clone();
        let approve: Verification<NodeResult> = Rc::new(move |_| {
            counted.set(counted.get() + 1);
            start(async {
                Ok(VerificationVerdict {
                    verdict: Verdict::Approve,
                    issues: None,
                    verifier_provider: "deepseek".to_string(),
                    independent: None,
                    unanswered: None,
                })
            })
        });
        let verdict = with_verify_deadline(approve, 60_000.0, None)(ok("n1"))
            .await
            .unwrap();
        assert_eq!(verdict.verdict, Verdict::Approve);
        assert_eq!(calls.get(), 1);
    });
}
