//! `src/agents/quota-terminal-message.test.ts`: what a run says when the quota runs out.

#![allow(clippy::unwrap_used)]

mod a_common;

use a_common::*;
use sb_turn::agents::orchestrator_runtime_utils::reflection::decision::{
    QuotaHealthView, is_quota_stop,
};
use sb_values::agents::autonomy::terminal_outcome::{
    RunStatus, is_failed_terminal_key, terminal_message_key_of,
};
use sb_values::agents::resilience_messages::{MessageKey, get_resilience_message};

const KIMI: &str = "You've reached your usage limit for this billing cycle.";

fn notice(language: &str) -> String {
    let params = object(&format!(r#"{{"provider":"Kimi","detail":"{KIMI}"}}"#));
    get_resilience_message(MessageKey::ProviderQuota, language, Some(&params))
        .unwrap()
        .to_string_lossy()
}

fn stopped(entries: &[(&str, &str)]) -> bool {
    is_quota_stop(entries.iter().map(|(status, error)| QuotaHealthView {
        status: (*status).to_owned(),
        last_error: Some(js(error)),
    }))
    .unwrap()
}

#[test]
fn names_the_provider_and_repeats_what_it_said() {
    let msg = notice("en");
    assert!(msg.contains("Kimi"));
    assert!(msg.contains("usage limit for this billing cycle"));
}

#[test]
fn says_the_work_was_not_at_fault() {
    let msg = notice("en");
    assert!(msg.contains("not a failure of the work"));
    assert!(msg.contains("PROVIDER_CHAIN"));
}

#[test]
fn exists_in_turkish_too_not_only_english() {
    let msg = notice("tr");
    assert!(msg.contains("kotas\u{131} kalmad\u{131}"));
    assert!(msg.contains("PROVIDER_CHAIN"));
}

#[test]
fn still_counts_as_a_run_that_did_not_finish() {
    assert!(is_failed_terminal_key(Some("provider_quota")));
}

#[test]
fn recognises_a_quota_stop_and_only_a_quota_stop() {
    assert!(stopped(&[("down", KIMI)]));
    assert!(!stopped(&[("down", "connection reset")]));
    assert!(!stopped(&[("healthy", KIMI)]));
    assert!(!stopped(&[]));
}

#[test]
fn is_what_a_failed_terminal_actually_consults() {
    let key =
        |quota: bool| terminal_message_key_of(None, Some(RunStatus::Failed), Some(&mut || quota));
    assert_eq!(key(true), Some(MessageKey::ProviderQuota));
    assert_eq!(key(false), Some(MessageKey::ProviderAbort));
}
