//! The thresholds and cooldowns.

use sb_js::number::parse_int;
use sb_log::runtime_paths::Env;

pub(super) const MAX_ADAPTIVE_COOLDOWN_MS: f64 = 10.0 * 60.0 * 1000.0;
pub(super) const OVERLOAD_COOLDOWN_MS: f64 = 5.0 * 60.0 * 1000.0;
pub(super) const QUOTA_COOLDOWN_MS: f64 = 8.0 * 60.0 * 60.0 * 1000.0;
/// A rejected credential does not heal on its own.
pub(super) const CREDENTIAL_COOLDOWN_MS: f64 = QUOTA_COOLDOWN_MS;
pub(super) const SINGLE_PROVIDER_QUOTA_COOLDOWN_MS: f64 = 15.0 * 60.0 * 1000.0;
/// A free-tier usage cap: neither congestion nor a paid quota block.
pub(super) const FREE_TIER_COOLDOWN_MS: f64 = 45.0 * 60.0 * 1000.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProviderHealthConfig {
    pub degraded_threshold: f64,
    pub down_threshold: f64,
    pub degraded_cooldown_ms: f64,
    pub down_cooldown_ms: f64,
}

/// `Partial<ProviderHealthConfig>`.
#[derive(Clone, Copy, Debug, Default)]
pub struct PartialHealthConfig {
    pub degraded_threshold: Option<f64>,
    pub down_threshold: Option<f64>,
    pub degraded_cooldown_ms: Option<f64>,
    pub down_cooldown_ms: Option<f64>,
}

fn parse_env_int_ms(env: &Env, key: &str, fallback: f64, min: f64) -> f64 {
    let parsed = match env.get(key) {
        Some(raw) if !raw.is_empty() => parse_int(raw, 10),
        _ => f64::NAN,
    };
    if parsed.is_finite() && parsed >= min {
        parsed
    } else {
        fallback
    }
}

pub(super) fn resolve(partial: PartialHealthConfig, env: &Env) -> ProviderHealthConfig {
    let knob = |key, fallback| parse_env_int_ms(env, key, fallback, 0.0);
    let degraded_threshold = knob("PROVIDER_HEALTH_DEGRADED_THRESHOLD", 2.0);
    let down_threshold = knob("PROVIDER_HEALTH_DOWN_THRESHOLD", 5.0);
    let degraded_cooldown_ms = knob("PROVIDER_HEALTH_DEGRADED_COOLDOWN_MS", 30_000.0);
    let down_cooldown_ms = knob("PROVIDER_HEALTH_DOWN_COOLDOWN_MS", 120_000.0);
    ProviderHealthConfig {
        degraded_threshold: partial.degraded_threshold.unwrap_or(degraded_threshold),
        down_threshold: partial.down_threshold.unwrap_or(down_threshold),
        degraded_cooldown_ms: partial.degraded_cooldown_ms.unwrap_or(degraded_cooldown_ms),
        down_cooldown_ms: partial.down_cooldown_ms.unwrap_or(down_cooldown_ms),
    }
}

/// The ceiling of a cooldown sized from a provider's Retry-After; 7 days unless set.
pub(super) fn max_quota_cooldown_ms(env: &Env) -> f64 {
    parse_env_int_ms(
        env,
        "PROVIDER_HEALTH_MAX_QUOTA_COOLDOWN_MS",
        7.0 * 24.0 * 60.0 * 60.0 * 1000.0,
        1.0,
    )
}

/// The longest a caller may block for the soonest cooled provider.
pub(super) fn recovery_wait_ms(env: &Env) -> f64 {
    parse_env_int_ms(env, "PROVIDER_HEALTH_RECOVERY_WAIT_MS", 60_000.0, 0.0)
}
