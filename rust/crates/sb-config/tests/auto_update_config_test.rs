//! `src/tests/unit/auto-update-config.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use sb_config::config::config_types::{AutoUpdateConfig, UpdateChannel};
use support::Project;

fn loaded(pairs: &[(&str, &str)]) -> AutoUpdateConfig {
    Project::new().load(pairs).auto_update.clone()
}

#[test]
fn should_parse_auto_update_enabled_as_boolean() {
    assert!(!loaded(&[("AUTO_UPDATE_ENABLED", "false")]).enabled);
}

#[test]
fn should_default_auto_update_enabled_to_true() {
    assert!(loaded(&[]).enabled);
}

#[test]
fn should_parse_auto_update_interval_hours_as_number() {
    assert_eq!(
        loaded(&[("AUTO_UPDATE_INTERVAL_HOURS", "12")]).interval_hours,
        12.0
    );
}

#[test]
fn should_default_auto_update_interval_hours_to_6() {
    assert_eq!(loaded(&[]).interval_hours, 6.0);
}

#[test]
fn should_parse_auto_update_idle_timeout_min_as_number() {
    assert_eq!(
        loaded(&[("AUTO_UPDATE_IDLE_TIMEOUT_MIN", "10")]).idle_timeout_min,
        10.0
    );
}

#[test]
fn should_default_auto_update_idle_timeout_min_to_5() {
    assert_eq!(loaded(&[]).idle_timeout_min, 5.0);
}

#[test]
fn should_parse_auto_update_channel_as_enum() {
    let read = loaded(&[("AUTO_UPDATE_CHANNEL", "latest")]);
    assert_eq!(read.channel, UpdateChannel::Latest);
}

#[test]
fn should_default_auto_update_channel_to_latest() {
    assert_eq!(loaded(&[]).channel, UpdateChannel::Latest);
}

#[test]
fn should_reject_invalid_auto_update_channel() {
    let p = Project::new();
    let env = p.env(&[("AUTO_UPDATE_CHANNEL", "nightly")]);
    assert!(p.load_env(&env).is_err());
}

#[test]
fn should_parse_auto_update_notify_as_boolean() {
    assert!(!loaded(&[("AUTO_UPDATE_NOTIFY", "false")]).notify);
}

#[test]
fn should_parse_auto_update_auto_restart_as_boolean() {
    assert!(!loaded(&[("AUTO_UPDATE_AUTO_RESTART", "false")]).auto_restart);
}

#[test]
fn should_default_auto_update_notify_to_true() {
    assert!(loaded(&[]).notify);
}

#[test]
fn should_default_auto_update_auto_restart_to_true() {
    assert!(loaded(&[]).auto_restart);
}

#[test]
fn should_parse_auto_update_build_timeout_min_as_number() {
    let read = loaded(&[("AUTO_UPDATE_BUILD_TIMEOUT_MIN", "40")]);
    assert_eq!(read.build_timeout_min, Some(40.0));
}

#[test]
fn should_default_auto_update_build_timeout_min_to_15() {
    assert_eq!(loaded(&[]).build_timeout_min, Some(15.0));
}
