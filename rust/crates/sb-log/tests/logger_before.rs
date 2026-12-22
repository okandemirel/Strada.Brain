//! `logger.test.ts`, the cases of a process that has made no logger. Nothing in this binary
//! may make one.

#![allow(clippy::unwrap_used)]

use sb_log::{get_logger, get_logger_safe};

#[test]
fn get_logger_throws_before_create_logger_is_called() {
    let error = get_logger().err().map(|e| e.to_string());
    assert_eq!(
        error.as_deref(),
        Some("Logger not initialized. Call createLogger() first.")
    );
}

#[test]
fn get_logger_safe_returns_a_no_op_logger_before_create_logger() {
    let logger = get_logger_safe();
    assert!(logger.get().is_none());
    for result in [
        logger.debug("debug", None),
        logger.info("info", None),
        logger.warn("warn", None),
        logger.error("error", None),
    ] {
        assert_eq!(result, Ok(()));
    }
}
