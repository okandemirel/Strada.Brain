//! `core/shutdown-exit-code.test.ts` and `tests/unit/daemon-mode.test.ts`.

use sb_instance::core::daemon_mode::should_enable_daemon_mode;
use sb_instance::core::shutdown_exit_code::shutdown_exit_code;

#[test]
fn a_fatal_error_exits_non_zero_even_when_cleanup_succeeded() {
    assert_eq!(shutdown_exit_code("uncaughtException", true), 1);
    assert_eq!(shutdown_exit_code("unhandled-rejection-storm", true), 1);
}

#[test]
fn an_ordinary_signal_shutdown_still_exits_clean_a_failed_cleanup_is_1_either_way() {
    assert_eq!(shutdown_exit_code("SIGTERM", true), 0);
    assert_eq!(shutdown_exit_code("SIGINT", true), 0);
    assert_eq!(shutdown_exit_code("SIGHUP", true), 0);
    assert_eq!(shutdown_exit_code("SIGTERM", false), 1);
}

fn enabled(channel: &str, flag: bool, value: Option<&str>) -> bool {
    should_enable_daemon_mode(channel, flag, &|name| {
        value
            .filter(|_| name == "STRADA_DAEMON_ENABLED")
            .map(str::to_owned)
    })
}

#[test]
fn daemon_autonomy_is_default_on_cli_included() {
    assert!(enabled("cli", false, None));
    assert!(enabled("cli", false, Some("true")));
    assert!(enabled("web", false, None));
}

#[test]
fn strada_daemon_enabled_false_is_the_explicit_opt_out() {
    assert!(!enabled("cli", false, Some("false")));
    assert!(!enabled("web", false, Some("false")));
}

#[test]
fn explicit_daemon_flag_overrides_even_the_opt_out() {
    assert!(enabled("cli", true, Some("false")));
}
