//! `agents/autonomy/terminal-outcome.test.ts`, "a terminal failure report, read with the system's
//! stamps".
#![allow(clippy::unwrap_used)]

use sb_js::JsString;
use sb_js::json::Object;
use sb_values::agents::resilience_messages::{MessageKey, get_resilience_message, renderings_of};
use sb_verify::agents::autonomy::verifier_pipeline::is_terminal_failure_report;

fn report(text: &str, system_stamps: bool) -> bool {
    is_terminal_failure_report(Some(&JsString::from(text)), system_stamps).unwrap()
}

#[test]
fn is_not_read_off_the_stamp_by_default() {
    for text in renderings_of(MessageKey::TaskStuck) {
        assert!(!report(text, false), "{text}");
    }
}

#[test]
fn is_a_failure_report_in_every_locale_when_the_caller_asks_for_the_stamps() {
    for text in renderings_of(MessageKey::TaskStuck) {
        assert!(report(text, true), "{text}");
    }
    let mut params = Object::new();
    params.insert("provider", "Kimi");
    params.insert("detail", "limit");
    let quota = get_resilience_message(MessageKey::ProviderQuota, "en", Some(&params)).unwrap();
    assert!(is_terminal_failure_report(Some(&quota), true).unwrap());
}

#[test]
fn still_reads_a_workers_description_of_the_game_as_no_failure() {
    assert!(!report(
        "I'll add the double jump; enemies can't pass walls.",
        true
    ));
}
