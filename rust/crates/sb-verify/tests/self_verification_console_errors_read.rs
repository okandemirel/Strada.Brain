//! `src/agents/autonomy/console-errors-read.test.ts`.

mod self_verification_common;

use sb_verify::agents::autonomy::self_verification::SelfVerification;
use self_verification_common::*;

const CS_ERROR: &str = "Assets/Scripts/Player.cs(10,5): error CS0103: The name 'speed' does not exist in the current context";

fn records_the_errors_read_by(tool: &str) {
    let mut v = SelfVerification::new();
    ran(&mut v, tool, "c", CS_ERROR);
    assert!(v.has_unresolved_unity_errors());
    // `getUnityConsoleErrors()` is not ported: the state carries the same list.
    assert!(first_error(&v).to_string_lossy().contains("CS0103"));
}

#[test]
fn unity_console_read() {
    records_the_errors_read_by("unity_console_read");
}

#[test]
fn unity_console_analyze() {
    records_the_errors_read_by("unity_console_analyze");
}

#[test]
fn an_inconclusive_compile_status_still_records_the_errors_it_shows() {
    let mut v = SelfVerification::new();
    let content = format!("{{\"status\":\"unknown\"}}\n{CS_ERROR}");
    ran(&mut v, "unity_compile_status", "c", &content);
    assert!(v.has_unresolved_unity_errors());
}
