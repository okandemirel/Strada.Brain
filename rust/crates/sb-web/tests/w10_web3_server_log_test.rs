//! The cases of `dashboard/server.test.ts` and `server.operator-token.test.ts` that read the
//! logger. The process has one, so they have this program to themselves and run one at a time.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;
mod w10_web3_server_support;

use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use sb_log::{Logger, create_logger};

use common::TempDir;
use w10_web3_server_support::operator::{operator, start};
use w10_web3_server_support::*;

/// The process's logger, at `debug`, with its file and the turn of the case that holds it.
fn logger() -> (&'static Logger, &'static str, MutexGuard<'static, ()>) {
    static TURN: Mutex<()> = Mutex::new(());
    static FILE: OnceLock<(TempDir, String)> = OnceLock::new();
    let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let (_, file) = FILE.get_or_init(|| {
        let dir = TempDir::new("web3-log-");
        let file = dir.join("strada.log");
        (dir, file)
    });
    let logger = create_logger("debug", file).unwrap();
    (logger, file, turn)
}

/// Whether starting a server with `token` warns that it has none.
fn warns_without_a_token(token: Option<&str>) -> bool {
    let (logger, _, _turn) = logger();
    let token = token.map(str::to_owned);
    let before = logger.ring_buffer().len();
    sb_rt::run(async move {
        no_identities();
        let s = Setup {
            dashboard_token: token,
            ..Default::default()
        }
        .build();
        s.listen().await;
        s.stop().await;
    })
    .unwrap();
    let ring = logger.ring_buffer();
    assert!(ring.len() > before, "nothing was logged");
    ring[before..].iter().any(|entry| {
        entry.level == sb_log::Level::Warn
            && entry
                .message
                .to_string_lossy()
                .contains("WITHOUT an auth token")
    })
}

#[test]
fn warns_at_startup_when_no_dashboard_token_is_configured() {
    assert!(warns_without_a_token(None));
}

#[test]
fn does_not_warn_about_a_missing_auth_token_when_a_dashboard_token_is_configured() {
    assert!(!warns_without_a_token(Some("test-token")));
}

#[test]
fn the_operator_token_is_never_written_into_a_log() {
    let (logger, file, _turn) = logger();
    let token = sb_rt::run(async {
        shared_instance();
        let started = start(None).await;
        let token = started.token.clone();
        for (path, presented) in [
            ("/api/daemon/budget/reset", token.clone()),
            ("/api/daemon/stop", token.clone()),
            ("/api/daemon/budget/reset", format!("{token}x")),
        ] {
            started.post(path, &operator(&presented), "{}").await;
        }
        started.s.stop().await;
        token
    })
    .unwrap();
    let written = std::fs::read_to_string(file).unwrap();
    // The server did log to it.
    assert!(!written.is_empty());
    assert!(!written.contains(&token));
    assert!(!format!("{:?}", logger.ring_buffer()).contains(&token));
}
