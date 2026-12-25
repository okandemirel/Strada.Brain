//! `src/agents/autonomy/self-verification-reset.test.ts`.

mod self_verification_common;

use sb_js::json::Object;
use sb_verify::agents::autonomy::self_verification::SelfVerification;
use self_verification_common::*;

#[test]
fn reset_clears_a_failing_test_run() {
    // `reset()` is not ported (only tests call it). What stays live: the failing run
    // arms the gate and the prompt says so.
    let mut v = SelfVerification::new();
    track(
        &mut v,
        "dotnet_test",
        &Object::new(),
        &res("t", "Failed!  - Failed:     1, Passed:     2", true),
    );
    assert!(v.needs_verification());
    assert!(prompt(&mut v).contains("TESTS FAILING"));
}

#[test]
fn ten_errors_does_not_clear_recorded_console_errors() {
    let mut v = SelfVerification::new();
    ran(
        &mut v,
        "unity_compile_wait",
        "a",
        "Assets/A.cs(1,1): error CS0103: nope",
    );
    assert!(v.has_unresolved_unity_errors());
    ran(
        &mut v,
        "unity_compile_wait",
        "b",
        "Compilation finished with 10 errors",
    );
    assert!(v.has_unresolved_unity_errors());
    // …while a real zero still clears them.
    ran(
        &mut v,
        "unity_compile_wait",
        "c",
        "Compilation finished with 0 errors",
    );
    assert!(!v.has_unresolved_unity_errors());
}
