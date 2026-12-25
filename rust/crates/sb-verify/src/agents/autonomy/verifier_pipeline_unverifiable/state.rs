//! Per-run state: the one ask, and the notice the final answer carries.

use std::cell::RefCell;

use sb_js::{JsError, JsString};
use sb_security::security::prompt_injection::sanitize_prompt_injection;

use super::decision::UnverifiableDecision;
use crate::agents::autonomy::completion::evidence::last;
use crate::agents::autonomy::completion_review::CompletionReviewEvidence;
use crate::agents::autonomy::review_text::{join, js, trim_end};
use crate::agents::autonomy::verifier_pipeline::run_ledger::{RunMap, count_ask, run_key};
use crate::agents::autonomy::verifier_pipeline::{
    VerifierCheck, VerifierCheckStatus, VerifierName,
};

thread_local! {
    /// Run key → asks made for a claimed check.
    static CLAIM_ASKS: RefCell<RunMap<u32>> = const { RefCell::new(RunMap::new()) };
    /// Run key → the notice of the run's latest approve with the exit open.
    static PENDING_NOTICES: RefCell<RunMap<JsString>> = const { RefCell::new(RunMap::new()) };
}

pub(super) fn claim_asked_before(key: &str) -> bool {
    CLAIM_ASKS.with_borrow(|asks| asks.get(key).is_some_and(|&n| n > 0))
}

pub fn unverifiable_run_key(chat_id: &str, task_started_at_ms: f64) -> String {
    run_key(chat_id, task_started_at_ms)
}

/// Each verifier verdict replaces the run's notice: an approve with the exit open sets it, any
/// other clears it.
pub fn record_unverified_notice(key: &str, notice: Option<&JsString>) {
    PENDING_NOTICES.with_borrow_mut(|pending| match notice {
        Some(notice) => pending.set(key, notice.clone()),
        None => {
            pending.remove(key);
        }
    });
}

/// The notice the run's final answer must carry, once.
pub fn take_unverified_notice(chat_id: &str, task_started_at_ms: f64) -> Option<JsString> {
    let key = unverifiable_run_key(chat_id, task_started_at_ms);
    PENDING_NOTICES.with_borrow_mut(|pending| pending.remove(&key))
}

/// The answer, then the notice: once, after a blank line.
pub fn with_unverified_notice(
    text: Option<&JsString>,
    notice: Option<&JsString>,
) -> Option<JsString> {
    let Some(notice) = notice.filter(|n| !n.is_empty()) else {
        return text.cloned();
    };
    let body = text.map(trim_end).unwrap_or_default();
    if body.index_of(notice, 0).is_some() {
        return text.cloned();
    }
    Some(if body.is_empty() {
        notice.clone()
    } else {
        js!(body, "\n\n", notice)
    })
}

/// The check that stands in for targeted-repro and unverified-failure once the exit opens.
pub fn unverifiable_failure_check(
    decision: &UnverifiableDecision,
    evidence: &CompletionReviewEvidence,
    key: &str,
) -> Result<VerifierCheck, JsError> {
    let check = |summary: JsString, gate| VerifierCheck {
        name: VerifierName::UnverifiableFailure,
        escalate: None,
        status: VerifierCheckStatus::Issues,
        summary,
        gate,
    };
    if !decision.ask {
        return Ok(check(
            js!(
                decision.notice.clone().unwrap_or_default(),
                " (every input of the decision allowed the exit: evidence.unverifiableDecision)"
            ),
            None,
        ));
    }
    count_ask(&CLAIM_ASKS, key);
    let mut lines: Vec<JsString> = vec![
        "[NO VERIFICATION TOOL] Your report says a check passed, but no check ran in this run. Steps failed, and later calls answered them:".into(),
    ];
    for failure in last(&evidence.recent_failures, 3) {
        lines.push(js!("- ", sanitize_prompt_injection(failure.clone())?));
    }
    lines.push(JsString::new());
    lines.push(js!(
        "Nothing here can verify that: ",
        decision.nothing_can_check,
        "."
    ));
    lines.push("Rewrite the report without claiming a check: say what you did and what failed. The user is told the result is not verified.".into());
    Ok(check(
        "The draft says a check passed, but no check ran in this run and nothing here can run one."
            .into(),
        Some(join(&lines, "\n")),
    ))
}

#[cfg(any(test, feature = "test-hooks"))]
pub fn reset_unverifiable_state() {
    CLAIM_ASKS.with_borrow_mut(RunMap::clear);
    PENDING_NOTICES.with_borrow_mut(RunMap::clear);
}
