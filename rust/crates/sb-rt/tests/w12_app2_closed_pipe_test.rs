//! W12-APP2: the notice of `resolveStradaHomeEntry` without a logger does not end a process whose
//! stderr has no reader.

// Test code may unwrap, and starts itself.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use std::io::{BufRead as _, Write as _};
use std::process::{Command, Stdio};

use sb_log::runtime_paths::Env;
use sb_rt::common::strada_home_entry::resolve_strada_home_entry_in;

const HOME: &str = "SB_W12_APP2_HOME";

#[test]
fn the_notice_child() {
    let Ok(home) = std::env::var(HOME) else {
        return;
    };
    // The parent has closed the other end of stderr once it says so.
    std::io::stdin()
        .lock()
        .read_line(&mut String::new())
        .unwrap();
    let env: Env = [("STRADA_HOME".to_owned(), format!("{home}/app"))].into();
    let entry = resolve_strada_home_entry_in(&env, &home, &["entry"]);
    // The legacy entry is the one used, so the notice was due.
    assert_eq!(entry, format!("{home}/.strada/entry"));
}

#[test]
fn the_legacy_notice_into_a_closed_pipe_ends_nothing() {
    let home = sb_replay::TempDir::new().unwrap();
    let home = home.path();
    std::fs::create_dir_all(format!("{home}/.strada/entry")).unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "the_notice_child", "--nocapture"])
        .env(HOME, &home)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stderr.take());
    child.stdin.take().unwrap().write_all(b"closed\n").unwrap();
    assert!(child.wait().unwrap().success());
}
