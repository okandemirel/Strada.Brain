//! `src/tasks/abort-classification.test.ts`: what a task says when it is stopped without the
//! user asking.

#![allow(clippy::unwrap_used)]

mod executor_fakes;

use executor_fakes::{Fake, bare, virtual_run, with};
use sb_js::jsre::RegExp;
use sb_rt::{AbortController, AbortReason};

const WATCHDOG: &str = "Task made no progress for 600000ms";

/// Whether a block was emitted, and the blocks.
fn settle(prompt: &str, reason: Option<&str>, user_cancelled: bool) -> (bool, Vec<String>) {
    let fake = Fake::new(Vec::new());
    let executor = bare(fake.clone());
    let external = AbortController::new();
    if user_cancelled {
        external.abort(AbortReason::Aborted);
    }
    let reason = reason.map(|r| AbortReason::Other(r.into()));
    let row = with("t1", |t| t.prompt = prompt.into());
    let emitted = executor
        .settle_watchdog_abort_if_hung_for_tests(&row, Some(external.signal()), reason.as_ref())
        .unwrap();
    let blocked = fake.texts("block");
    (emitted, blocked)
}

fn says(text: &str, pattern: &str) -> bool {
    RegExp::from_str(pattern, "i")
        .unwrap()
        .test(&text.encode_utf16().collect::<Vec<_>>())
}

#[test]
fn says_stalled_only_when_the_inactivity_watchdog_really_fired() {
    virtual_run(async {
        let (emitted, blocked) = settle("build a thing", Some(WATCHDOG), false);
        assert!(emitted);
        assert!(says(&blocked[0], "stalled without making progress"));
    });
}

#[test]
fn does_not_claim_stalling_for_any_other_abort_reason() {
    virtual_run(async {
        let (_, blocked) = settle("build a thing", Some("epoch budget exhausted"), false);
        assert!(!says(&blocked[0], "stalled without making progress"));
        assert!(says(&blocked[0], "stopped before it finished"));
        assert!(blocked[0].contains("epoch budget exhausted"));
    });
}

#[test]
fn tells_the_user_their_changes_were_kept() {
    virtual_run(async {
        let (_, blocked) = settle("build a thing", Some("something else"), false);
        assert!(says(&blocked[0], "changes it made have been kept"));
    });
}

#[test]
fn stays_silent_on_a_genuine_user_cancel() {
    virtual_run(async {
        let (emitted, blocked) = settle("build a thing", Some("aborted"), true);
        assert!(!emitted);
        assert!(blocked.is_empty());
    });
}

#[test]
fn answers_in_the_language_the_task_was_asked_in() {
    virtual_run(async {
        let prompt = "Bir modül oluştur ve testlerini yaz";
        let (_, blocked) = settle(prompt, Some(WATCHDOG), false);
        assert!(says(&blocked[0], "ilerleme kaydetmeden"));
    });
}

#[test]
fn copes_with_an_abort_that_carries_no_reason() {
    virtual_run(async {
        let (_, blocked) = settle("build a thing", None, false);
        assert!(says(&blocked[0], "stopped before it finished"));
        // No empty parenthetical when there is nothing to report.
        assert!(!blocked[0].contains("()"));
    });
}
