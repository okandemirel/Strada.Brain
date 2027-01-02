//! Setting and deleting `process.env.TZ` changes the zone of the process, as in Node: with
//! `h = () => new Date(0).getHours()`, Node 26.15.0 answers 19 after "America/New_York", 9 after
//! "Asia/Tokyo" and the machine's own hour after the delete. The log lines follow.

#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use sb_js::date::{host_zone, local_fields, system_zone};
use sb_log::logger::{Logger, LoggerConfig};
use sb_log::runtime_paths::{remove_env_var, set_env_var};

#[test]
fn the_zone_follows_the_variable() {
    let dir = sb_replay::TempDir::new().unwrap();
    let file = std::path::PathBuf::from(dir.join("log"));
    let mut config = LoggerConfig::new("info", file.clone());
    config.console = Box::new(std::io::sink());
    config.clock = Box::new(|| 0.0);
    let logger = Logger::new(config).unwrap();
    let hour = || {
        logger.info("line", None).unwrap();
        local_fields(system_zone().1, 0.0).hours
    };
    set_env_var("TZ", "America/New_York");
    assert_eq!(hour(), 19.0);
    set_env_var("TZ", "Asia/Tokyo");
    assert_eq!(hour(), 9.0);
    remove_env_var("TZ");
    assert_eq!(hour(), local_fields(&host_zone(None).zone, 0.0).hours);

    let lines = std::fs::read_to_string(&file).unwrap();
    let mut lines = lines.lines();
    assert!(lines.next().unwrap().contains("1969-12-31 19:00:00"));
    assert!(lines.next().unwrap().contains("1970-01-01 09:00:00"));
}
