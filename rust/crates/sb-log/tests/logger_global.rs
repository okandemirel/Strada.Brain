//! `logger.test.ts`, the cases of the process's one logger. Every test asks for the same one, at
//! `info`, so their order does not matter.

#![allow(clippy::unwrap_used)]

mod common;

use std::process::Command;

use common::TempDir;
use sb_log::{Logger, create_logger, get_logger, get_logger_safe};

fn made() -> &'static Logger {
    let file = std::env::temp_dir().join(format!("sb-log-global-{}.log", std::process::id()));
    create_logger("info", &file.to_string_lossy()).unwrap()
}

#[test]
fn create_logger_returns_a_logger() {
    assert_eq!(made().info("made", None), Ok(()));
}

#[test]
fn get_logger_returns_logger_after_create_logger() {
    let created = made();
    assert!(std::ptr::eq(get_logger().unwrap(), created));
}

#[test]
fn get_logger_safe_returns_the_initialized_logger_after_create_logger() {
    let created = made();
    assert!(std::ptr::eq(get_logger_safe().get().unwrap(), created));
}

#[test]
fn create_logger_returns_same_instance_on_second_call() {
    let first = made();
    let second = create_logger("debug", "/nowhere/test-strada-2.log").unwrap();
    assert!(std::ptr::eq(first, second));
}

#[test]
fn does_not_walk_or_redact_meta_for_a_level_that_is_filtered_out() {
    made();
    let mut reads = 0;
    let mut detail = || {
        reads += 1;
        "token=abcdefghijklmnopqrstuvwxyz"
    };
    sb_log::log!(Debug, "suppressed", "detail" => detail());
    sb_log::log!(Info, "kept", "detail" => detail());
    assert_eq!(reads, 1, "a filtered-out line was still built");
    let ring = sb_log::get_log_ring_buffer();
    assert!(ring.iter().any(|e| e.message == "kept"));
    assert!(ring.iter().all(|e| e.message != "suppressed"));
}

/// The child half of the next test: it runs only where the parent sets the variable.
#[test]
fn child_logs_to_a_relative_file() {
    let Ok(name) = std::env::var("SB_LOG_RELATIVE") else {
        return;
    };
    create_logger("info", &name)
        .unwrap()
        .info("where does this land?", None)
        .unwrap();
}

#[test]
fn writes_a_relative_log_file_into_the_config_root_not_wherever_the_process_happens_to_stand() {
    let home = TempDir::new("logroot");
    let elsewhere = TempDir::new("elsewhere");
    let name = "relative-probe.log";
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child_logs_to_a_relative_file"])
        .current_dir(elsewhere.path())
        .env("SB_LOG_RELATIVE", name)
        .env("STRADA_HOME", home.path())
        .env("STRADA_SOURCE_CHECKOUT", "false")
        .output()
        .unwrap()
        .status;
    assert!(status.success());
    let written = std::fs::read_to_string(home.path().join(name)).unwrap();
    assert!(written.contains("where does this land?"));
    assert!(!elsewhere.path().join(name).exists());
}
