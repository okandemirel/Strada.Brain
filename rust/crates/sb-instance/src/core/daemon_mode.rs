//! `core/daemon-mode.ts`: whether an interactive startup command runs with daemon autonomy.

/// The environment as `env[name]` reads it.
pub type EnvLookup<'a> = dyn Fn(&str) -> Option<String> + 'a;

/// `process.env`, what the original reads when no environment is passed.
pub fn process_env(name: &str) -> Option<String> {
    std::env::var_os(name).map(|value| value.to_string_lossy().into_owned())
}

pub fn should_enable_daemon_mode(
    _channel_type: &str,
    daemon_flag: bool,
    env: &EnvLookup<'_>,
) -> bool {
    daemon_flag || env("STRADA_DAEMON_ENABLED").as_deref() != Some("false")
}
