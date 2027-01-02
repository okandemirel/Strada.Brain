//! A logger configured with the empty level: every call throws, whatever its own level, and no
//! line is written. An unknown name only logs nothing. Seen of the original's `createLogger`.

#![allow(clippy::unwrap_used)]

use sb_log::logger::{Logger, LoggerConfig};
use sb_replay::TempDir;

#[test]
fn every_call_throws_and_writes_nothing() {
    let dir = TempDir::new().unwrap();
    let file = dir.join("invented.log");
    let logger = Logger::new(LoggerConfig::new("", file.clone().into())).unwrap();
    for result in [
        logger.debug("ring", None),
        logger.info("ring", None),
        logger.warn("ring", None),
        logger.error("ring", None),
    ] {
        assert_eq!(
            result.unwrap_err().message,
            "colors[Colorizer.allColors[lookup]] is not a function"
        );
    }
    assert!(logger.ring_buffer().is_empty());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "");
}

#[test]
fn an_unknown_level_logs_nothing() {
    let dir = TempDir::new().unwrap();
    let logger = Logger::new(LoggerConfig::new("loud", dir.join("invented.log").into())).unwrap();
    assert_eq!(logger.error("ring", None), Ok(()));
    assert!(logger.ring_buffer().is_empty());
}
