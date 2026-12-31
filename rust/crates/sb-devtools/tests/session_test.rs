//! When a smoke child's `exit` is told: once, to the wait that is there for it.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

// Every session here is `/bin/sh`.
#[cfg(unix)]
use sb_devtools::scripts::release::cli_release_smoke::{CliSession, Pattern};
#[cfg(unix)]
use sb_log::runtime_paths::Env;

// runs `/bin/sh` and `/bin/sleep`.
#[cfg(unix)]
fn shell(script: &str) -> CliSession {
    CliSession::start("/bin/sh", &["-c", script], "/", &Env::default()).unwrap()
}

// runs `/bin/sh` and `/bin/sleep`.
#[cfg(unix)]
#[test]
fn an_exit_right_after_the_awaited_text_is_told_to_the_next_wait() {
    for _ in 0..5 {
        let mut session = shell("/bin/sleep 0.2; echo hello; exit 3");
        session.wait_for(Pattern::Text("hello"), 10_000, 0).unwrap();
        let error = session
            .wait_for(Pattern::Text("more"), 1_000, 0)
            .unwrap_err();
        assert_eq!(
            error,
            "Process exited before pattern more appeared (code=3, signal=null).\n\nOutput:\nhello\n"
        );
    }
}

// runs `/bin/sh` and `/bin/sleep`.
#[cfg(unix)]
#[test]
fn an_exit_during_a_pause_is_told_to_nobody() {
    let mut session = shell("echo hello");
    session.wait_for(Pattern::Text("hello"), 10_000, 0).unwrap();
    session.pause(500);
    let error = session.wait_for(Pattern::Text("more"), 200, 0).unwrap_err();
    assert_eq!(error, "Timed out waiting for more.\n\nOutput:\nhello\n");
    session.close().unwrap();
}
