//! `AuthConfig`, its defaults and the configured defaults of the singleton.

use std::cell::RefCell;

#[derive(Clone, Debug, PartialEq)]
pub struct AuthConfig {
    pub jwt_secret: String,
    /// Seconds.
    pub jwt_expires_in: f64,
    /// Seconds.
    pub jwt_refresh_expires_in: f64,
    /// Milliseconds.
    pub session_timeout: f64,
    pub max_login_attempts: f64,
    /// Milliseconds.
    pub lockout_duration: f64,
    pub issuer: String,
    pub audience: String,
    pub require_mfa: bool,
    pub password_min_length: f64,
    pub bcrypt_rounds: Option<f64>,
}

/// `Partial<AuthConfig>`: a field that is `None` is not there.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AuthConfigPatch {
    pub jwt_secret: Option<String>,
    pub jwt_expires_in: Option<f64>,
    pub jwt_refresh_expires_in: Option<f64>,
    pub session_timeout: Option<f64>,
    pub max_login_attempts: Option<f64>,
    pub lockout_duration: Option<f64>,
    pub issuer: Option<String>,
    pub audience: Option<String>,
    pub require_mfa: Option<bool>,
    pub password_min_length: Option<f64>,
    pub bcrypt_rounds: Option<f64>,
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            jwt_secret: String::new(),
            jwt_expires_in: 15.0 * 60.0,
            jwt_refresh_expires_in: 7.0 * 24.0 * 60.0 * 60.0,
            session_timeout: 30.0 * 60.0 * 1000.0,
            max_login_attempts: 5.0,
            lockout_duration: 30.0 * 60.0 * 1000.0,
            issuer: "strada-brain".to_owned(),
            audience: "strada-brain-api".to_owned(),
            require_mfa: false,
            password_min_length: 12.0,
            bcrypt_rounds: None,
        }
    }
}

thread_local! {
    static CONFIGURED_AUTH_DEFAULTS: RefCell<AuthConfigPatch> =
        RefCell::new(AuthConfigPatch::default());
}

pub(super) fn set_configured_defaults(config: AuthConfigPatch) {
    CONFIGURED_AUTH_DEFAULTS.set(config);
}

fn spread(into: &mut AuthConfig, from: &AuthConfigPatch) {
    let from = from.clone();
    macro_rules! take {
        ($($field:ident),+) => {$(
            if let Some(value) = from.$field {
                into.$field = value;
            }
        )+};
    }
    take!(
        jwt_secret,
        jwt_expires_in,
        jwt_refresh_expires_in,
        session_timeout,
        max_login_attempts,
        lockout_duration,
        issuer,
        audience,
        require_mfa,
        password_min_length
    );
    if from.bcrypt_rounds.is_some() {
        into.bcrypt_rounds = from.bcrypt_rounds;
    }
}

/// `{ ...DEFAULT_CONFIG, ...configuredAuthDefaults, ...config }`.
pub(super) fn resolve_auth_config(config: &AuthConfigPatch) -> AuthConfig {
    let mut resolved = AuthConfig::default();
    CONFIGURED_AUTH_DEFAULTS.with_borrow(|configured| spread(&mut resolved, configured));
    spread(&mut resolved, config);
    resolved
}

impl From<AuthConfig> for AuthConfigPatch {
    fn from(c: AuthConfig) -> Self {
        Self {
            jwt_secret: Some(c.jwt_secret),
            jwt_expires_in: Some(c.jwt_expires_in),
            jwt_refresh_expires_in: Some(c.jwt_refresh_expires_in),
            session_timeout: Some(c.session_timeout),
            max_login_attempts: Some(c.max_login_attempts),
            lockout_duration: Some(c.lockout_duration),
            issuer: Some(c.issuer),
            audience: Some(c.audience),
            require_mfa: Some(c.require_mfa),
            password_min_length: Some(c.password_min_length),
            bcrypt_rounds: c.bcrypt_rounds,
        }
    }
}
